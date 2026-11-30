//! HTTP tests of the API against real databases (own Postgres and MariaDB database per test).
//! Needs MIDGARD_TEST_PG, MIDGARD_TEST_MARIADB_ROOT and RATHENA_DIR (see crates/midgard-delivery/tests/chain.rs);
//! with MIDGARD_REQUIRE_DB=1 missing variables fail the test.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use midgard_core::Config;
use rand::Rng;
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, MySqlPool, PgPool};
use tower::ServiceExt;

use crate::app::{AppState, router};

fn var(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(v) => Some(v),
        Err(_) if std::env::var("MIDGARD_REQUIRE_DB").is_ok_and(|v| v == "1") => {
            panic!("{name} is not set")
        }
        Err(_) => None,
    }
}

struct Env {
    app: Router,
    state: AppState,
    mails: Arc<std::sync::Mutex<Vec<(String, String, String)>>>,
    pg: PgPool,
    pg_admin: PgPool,
    my: MySqlPool,
    my_admin: MySqlPool,
    name: String,
}

impl Env {
    async fn new() -> Option<Self> {
        Self::with_realm("").await
    }

    /// `realm_extra`: more TOML lines for the realm `hr`.
    async fn with_realm(realm_extra: &str) -> Option<Self> {
        Self::with_toml("", realm_extra).await
    }

    /// `server_extra`: more TOML lines for `[server]`.
    async fn with_toml(server_extra: &str, realm_extra: &str) -> Option<Self> {
        let _ = tracing_subscriber::fmt()
            .with_test_writer()
            .with_env_filter("warn")
            .try_init();
        let pg_url = var("MIDGARD_TEST_PG")?;
        let my_url = var("MIDGARD_TEST_MARIADB_ROOT")?;
        let rathena = var("RATHENA_DIR")?;
        let name = format!("mcp_test_{:08x}", rand::rng().random::<u32>());
        let pg_admin = PgPool::connect(&pg_url).await.unwrap();
        sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}")))
            .execute(&pg_admin)
            .await
            .unwrap();
        let pg_db = format!("{}/{name}", pg_url.rsplit_once('/').unwrap().0);
        let pg = PgPool::connect(&pg_db).await.unwrap();
        midgard_store::migrate(&pg).await.unwrap();

        let my_admin = MySqlPool::connect(&my_url).await.unwrap();
        sqlx::query(AssertSqlSafe(format!("CREATE DATABASE `{name}`")))
            .execute(&my_admin)
            .await
            .unwrap();
        let my = MySqlPool::connect(&format!("{my_url}/{name}"))
            .await
            .unwrap();
        let main = std::fs::read_to_string(format!("{rathena}/sql-files/main.sql")).unwrap();
        sqlx::raw_sql(AssertSqlSafe(main))
            .execute(&my)
            .await
            .unwrap();

        // Tests may bring their own address (passkeys need https).
        let public_url = if server_extra.contains("public_url") {
            ""
        } else {
            "public_url = \"http://cp.test\""
        };
        let toml = format!(
            r#"
            [server]
            {public_url}
            {server_extra}
            [database]
            url = "{pg_db}"
            [security]
            secret_key = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE="
            [[realm]]
            id = "hr"
            name = "HR"
            password_scheme = "md5"
            db = {{ url = "{my_url}/{name}", write_url = "{my_url}/{name}" }}
            {realm_extra}
            "#
        );
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), toml).unwrap();
        let config = Config::load(Some(file.path())).unwrap();
        let mails = Arc::new(std::sync::Mutex::new(Vec::new()));
        let realms: Vec<_> = config
            .realms
            .iter()
            .map(|r| midgard_rathena::RealmPools::connect_lazy(r).unwrap())
            .collect();
        let api = crate::api::ApiShared::new(
            config.clone(),
            config.security.secret_key().unwrap(),
            crate::mail::Mailer::Memory(mails.clone()),
            &realms,
        );
        let state = AppState {
            pg: pg.clone(),
            realms: Arc::new(realms),
            api: Arc::new(api),
        };
        let app = router(state.clone());
        Some(Self {
            app,
            state,
            mails,
            pg,
            pg_admin,
            my,
            my_admin,
            name,
        })
    }

    fn client(&self) -> Client {
        Client {
            app: self.app.clone(),
            cookie: None,
            csrf: None,
            origin: self.state.api.public_url().to_string(),
            cookie_name: self.state.api.cookie_name().to_string(),
            ip: {
                static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
                let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                format!("10.{}.{}.{}", (n >> 16) & 255, (n >> 8) & 255, n & 255)
            },
        }
    }

    /// Registers, confirms the address (if `verified`) and signs in: a browser with a session.
    async fn signup(&self, email: &str, name: &str, password: &str, verified: bool) -> Client {
        let mut c = self.client();
        let (s, b) = c
            .post(
                "/auth/register",
                json!({ "email": email, "username": username_for(name), "password": password, "game_password": game_password_for(password) }),
            )
            .await;
        assert_eq!(s, StatusCode::ACCEPTED, "{b}");
        if verified {
            let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = $1")
                .bind(email.to_ascii_lowercase())
                .fetch_one(&self.pg)
                .await
                .unwrap();
            midgard_store::accounts::mark_email_verified(&self.pg, id)
                .await
                .unwrap();
        }
        let (s, b) = c
            .post(
                "/auth/login",
                json!({ "email": email, "password": password }),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        c
    }

    async fn drop(self) {
        self.pg.close().await;
        let _ = sqlx::query(AssertSqlSafe(format!(
            "DROP DATABASE {} WITH (FORCE)",
            self.name
        )))
        .execute(&self.pg_admin)
        .await;
        self.my.close().await;
        let _ = sqlx::query(AssertSqlSafe(format!("DROP DATABASE `{}`", self.name)))
            .execute(&self.my_admin)
            .await;
    }
}

/// A user name that passes the master account rules (4–23 letters, digits, `_`) made from a test's display name.
fn username_for(name: &str) -> String {
    let mut u: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    while u.len() < 4 {
        u.push('x');
    }
    u
}

/// Passwords with spaces are fine for the master account but not for the game: they come with a game password.
fn game_password_for(password: &str) -> Option<&'static str> {
    password.contains(' ').then_some("ingame88")
}

/// A browser: keeps the session cookie and the CSRF token.
struct Client {
    app: Router,
    cookie: Option<String>,
    csrf: Option<String>,
    ip: String,
    /// The site's origin, as a browser sends it.
    origin: String,
    /// `midgard_session`, or `__Host-midgard_session` on https.
    cookie_name: String,
}

impl Client {
    async fn send(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api/v1{path}"));
        if let Some(c) = &self.cookie {
            req = req.header(header::COOKIE, format!("{}={c}", self.cookie_name));
        }
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        let mut req = match body {
            Some(b) => req
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(b.to_string()))
                .unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            self.ip.parse().unwrap(),
            40000,
        )));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        for v in res.headers().get_all(header::SET_COOKIE) {
            let v = v.to_str().unwrap();
            if let Some(rest) = v
                .strip_prefix(self.cookie_name.as_str())
                .and_then(|r| r.strip_prefix('='))
            {
                let val = rest.split(';').next().unwrap();
                self.cookie = (!val.is_empty()).then(|| val.to_string());
            }
        }
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if let Some(t) = json.get("csrf_token").and_then(Value::as_str) {
            self.csrf = Some(t.to_string());
        }
        (status, json)
    }

    /// A state-changing request as the frontend sends it.
    async fn post(&mut self, path: &str, body: Value) -> (StatusCode, Value) {
        let csrf = self.csrf.clone();
        match csrf {
            Some(t) => {
                self.send(
                    Method::POST,
                    path,
                    Some(body),
                    &[("x-csrf-token", &t), ("origin", &self.origin.clone())],
                )
                .await
            }
            None => {
                self.send(
                    Method::POST,
                    path,
                    Some(body),
                    &[("x-midgardcp", "1"), ("origin", &self.origin.clone())],
                )
                .await
            }
        }
    }

    async fn get(&mut self, path: &str) -> (StatusCode, Value) {
        self.send(Method::GET, path, None, &[]).await
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[tokio::test]
async fn setup_creates_exactly_one_admin() {
    let Some(env) = Env::new().await else { return };
    let mut c = env.client();
    assert_eq!(c.get("/setup/status").await.1["setup_required"], true);
    let token = midgard_store::setup::ensure_token(&env.pg, false)
        .await
        .unwrap()
        .unwrap();
    let body = json!({ "token": token, "email": "admin@cp.test", "display_name": "Admin", "password": "a long admin password" });

    // Without the custom header (a cross-site form could send this): refused.
    let (s, b) = c
        .send(Method::POST, "/setup", Some(body.clone()), &[])
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("csrf"))
    );
    let (s, _) = c.post("/setup", json!({ "token": "wrong", "email": "admin@cp.test", "display_name": "Admin", "password": "a long admin password" })).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let (s, b) = c.post("/setup", body.clone()).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["authenticated"], true);
    assert_eq!(b["account"]["is_admin"], true);
    assert_eq!(b["must_enroll_2fa"], true);
    assert_eq!(c.get("/setup/status").await.1["setup_required"], false);

    let mut other = env.client();
    let (s, _) = other.post("/setup", body).await;
    assert_eq!(
        s,
        StatusCode::NOT_FOUND,
        "after the first administrator /setup is gone"
    );
    env.drop().await;
}

#[tokio::test]
async fn register_verify_and_create_a_game_account_that_rathena_accepts() {
    let Some(env) = Env::new().await else { return };
    let mut c = env.client();
    let (s, b) = c.post("/auth/register", json!({ "email": "player@cp.test", "username": "Player", "password": "player-password-1", "sex": "F", "locale": "de" })).await;
    assert_eq!(
        (s, b["status"].as_str()),
        (StatusCode::ACCEPTED, Some("check_mail")),
        "{b}"
    );
    assert!(c.cookie.is_none(), "registration does not sign in");
    let (s, b) = c.post("/auth/register", json!({ "email": "PLAYER@cp.test", "username": "Twin_user", "password": "other-password-1" })).await;
    assert_eq!(
        (s, b["status"].as_str()),
        (StatusCode::ACCEPTED, Some("check_mail")),
        "a taken address gets the same answer (no account probing)"
    );
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE lower(email) = 'player@cp.test'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(n, 1, "e-mail addresses are case-insensitive");

    // The rules for the master account: free name, a real address, a password the game accepts.
    for (body, code) in [
        (
            json!({ "email": "other@cp.test", "username": "player", "password": "player-password-1" }),
            "username_taken",
        ),
        (
            json!({ "email": "other@cp.test", "username": "Admin", "password": "player-password-1" }),
            "username_reserved",
        ),
        (
            json!({ "email": "other@cp.test", "username": "ab", "password": "player-password-1" }),
            "username_invalid",
        ),
        (
            json!({ "email": "other@cp.test", "username": "Bad!Name", "password": "player-password-1" }),
            "username_invalid",
        ),
        (
            json!({ "email": "other@cp.test", "username": "Bad Name", "password": "player-password-1" }),
            "game_username_required",
        ),
        (
            json!({ "email": "other@cp.test", "username": "Bad Name", "password": "player-password-1", "game_username": "no spaces" }),
            "game_username_invalid",
        ),
        (
            json!({ "email": "other@cp.test", "username": "Other_one", "password": "with spaces in it" }),
            "game_password_required",
        ),
        (
            json!({ "email": "other@mail.tm", "username": "Other_one", "password": "player-password-1" }),
            "email_disposable",
        ),
        (
            json!({ "email": "other@EmailOnDeck.com", "username": "Other_one", "password": "player-password-1" }),
            "email_disposable",
        ),
        (
            json!({ "email": "other@cp.test", "username": "Other_one", "password": "player-password-1", "sex": "X" }),
            "sex_invalid",
        ),
        (
            json!({ "email": "other@cp.test", "username": "Other_one", "password": "a master password that is far too long for the game" }),
            "game_password_required",
        ),
    ] {
        let (s, b) = c.post("/auth/register", body.clone()).await;
        assert!(s.is_client_error(), "{body}: {s}");
        assert_eq!(b["code"].as_str(), Some(code), "{body}: {b}");
    }
    let (s, b) = c.post("/auth/register", json!({ "email": "long@cp.test", "username": "Long_pass", "password": "a master password that is far too long for the game", "game_password": "ingame88" })).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    // A display name with a space is fine for the master account when the game gets its own name.
    let (s, b) = c.post("/auth/register", json!({ "email": "spaced@cp.test", "username": "Ana Maria", "password": "spaced-password-1", "game_username": "Ana_Maria" })).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");

    let (s, b) = c
        .post(
            "/auth/login",
            json!({ "email": "player@cp.test", "password": "player-password-1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["account"]["email_verified"], false);
    assert_eq!(b["account"]["username"], "Player");
    let (s, b) = env
        .client()
        .post(
            "/auth/login",
            json!({ "email": "PLAYER", "password": "player-password-1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "sign in with the user name: {b}");

    let create = json!({ "userid": "Player01", "password": "ingame77", "sex": "F" });
    let (s, b) = c.post("/me/realms/hr/game-accounts", create.clone()).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("email_not_verified"))
    );
    let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM login WHERE userid = 'Player'")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(before, 0, "no game account before the address is confirmed");

    let id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM account WHERE email = 'player@cp.test'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    let token = midgard_store::accounts::email_token(&env.pg, id, "verify", 1)
        .await
        .unwrap();
    assert_eq!(
        c.post("/auth/verify-email", json!({ "token": token }))
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        c.post("/auth/verify-email", json!({ "token": token }))
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY,
        "tokens work once"
    );

    // The confirmed address made the game account: same name, the master password, the chosen gender.
    let (pass, sex, group): (String, String, i32) = sqlx::query_as(
        "SELECT user_pass, CAST(sex AS CHAR), group_id FROM login WHERE userid = 'Player'",
    )
    .fetch_one(&env.my)
    .await
    .unwrap();
    assert_eq!(
        pass,
        midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "player-password-1")
    );
    assert_eq!((sex.as_str(), group), ("F", 0));
    let (s, list) = c.get("/me/realms/hr/game-accounts").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list[0]["userid"], "Player");
    // The game account has an id of the master account's block of three: the same in every realm, next to the others.
    let master_no: i64 =
        sqlx::query_scalar("SELECT master_no FROM account WHERE username = 'Player'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    let base = 2_000_000 + 3 * (master_no as u32 - 1);
    assert_eq!(list[0]["account_id"], base, "slot 0 of the block: {list}");
    // a second one made in the control panel takes the next id of the block
    let (s, b) = c
        .post(
            "/me/realms/hr/game-accounts",
            json!({ "userid": "Player_two", "password": "ingame77", "sex": "M" }),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    assert_eq!(b["account_id"], base + 1, "{b}");
    assert_eq!(list[0]["created_by_cp"], true);
    let waiting: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT signup_secret FROM account WHERE id = $1")
            .bind(id)
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert!(waiting.is_none(), "the sealed password is gone");

    // A separate game password is used as given.
    let lid: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = 'long@cp.test'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    let t = midgard_store::accounts::email_token(&env.pg, lid, "verify", 1)
        .await
        .unwrap();
    assert_eq!(
        env.client()
            .post("/auth/verify-email", json!({ "token": t }))
            .await
            .0,
        StatusCode::OK
    );
    let pass: String = sqlx::query_scalar("SELECT user_pass FROM login WHERE userid = 'Long_pass'")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(
        pass,
        midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "ingame88")
    );

    // A master name with a space: the game account carries the separate game name.
    let sid: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM account WHERE email = 'spaced@cp.test'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    let t = midgard_store::accounts::email_token(&env.pg, sid, "verify", 1)
        .await
        .unwrap();
    assert_eq!(
        env.client()
            .post("/auth/verify-email", json!({ "token": t }))
            .await
            .0,
        StatusCode::OK
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM login WHERE userid = 'Ana_Maria'")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(n, 1, "game account named as asked");
    let (s, b) = env
        .client()
        .post(
            "/auth/login",
            json!({ "email": "ana maria", "password": "spaced-password-1" }),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::OK,
        "sign in with a user name that has a space: {b}"
    );

    // More game accounts by hand still work; the name is taken for good.
    let (s, b) = c.post("/me/realms/hr/game-accounts", create.clone()).await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    assert_eq!(b["account_id"], base + 2, "the third id of the block: {b}");
    let (s, b) = c
        .post(
            "/me/realms/hr/game-accounts",
            json!({ "userid": "Player_four", "password": "ingame77", "sex": "M" }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("game_account_limit")),
        "three per master account: {b}"
    );
    assert_eq!(
        c.get("/me/realms/hr/game-accounts")
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let (_, b) = env
        .client()
        .post("/auth/register", json!({ "email": "late@cp.test", "username": "player", "password": "player-password-1" }))
        .await;
    assert_eq!(
        b["code"], "username_taken",
        "a game account holds the name too"
    );
    assert_eq!(
        c.get("/me/realms/nope/game-accounts").await.0,
        StatusCode::NOT_FOUND
    );
    env.drop().await;
}

#[tokio::test]
async fn csrf_origin_and_login_rate_limit() {
    let Some(env) = Env::new().await else { return };
    let mut c = env
        .signup("a@cp.test", "Alice", "alice password", false)
        .await;
    let csrf = c.csrf.clone().unwrap();
    let (s, b) = c
        .send(Method::POST, "/auth/resend-verification", None, &[])
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("csrf"))
    );
    let (s, _) = c
        .send(
            Method::POST,
            "/auth/resend-verification",
            None,
            &[("x-csrf-token", "wrong")],
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, b) = c
        .send(
            Method::POST,
            "/auth/resend-verification",
            None,
            &[("x-csrf-token", &csrf), ("origin", "https://evil.example")],
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("bad_origin"))
    );
    let (s, _) = c
        .send(
            Method::POST,
            "/auth/resend-verification",
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);

    let mut attacker = env.client();
    let mut codes = Vec::new();
    for _ in 0..7 {
        codes.push(
            attacker
                .post(
                    "/auth/login",
                    json!({ "email": "a@cp.test", "password": "guess" }),
                )
                .await
                .0,
        );
    }
    assert_eq!(&codes[..5], &[StatusCode::UNAUTHORIZED; 5]);
    assert_eq!(codes[5], StatusCode::TOO_MANY_REQUESTS, "{codes:?}");
    // Only failures from the attacker's network count: the owner still signs in from elsewhere.
    let mut owner = env.client();
    let (s, b) = owner
        .post(
            "/auth/login",
            json!({ "email": "a@cp.test", "password": "alice password" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    // The audit log is written in the background.
    let mut failed = 0i64;
    for _ in 0..40 {
        failed =
            sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action = 'auth.login_failed'")
                .fetch_one(&env.pg)
                .await
                .unwrap();
        if failed >= 5 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(failed >= 5, "{failed}");
    env.drop().await;
}

#[tokio::test]
async fn totp_enrolment_login_replay_and_recovery() {
    let Some(env) = Env::new().await else { return };
    let mut c = env
        .signup("t@cp.test", "Tess", "tess password 1", true)
        .await;
    let (s, b) = c.post("/me/totp/setup", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let secret = midgard_core::totp::secret_from_base32(b["secret"].as_str().unwrap()).unwrap();
    assert!(
        b["otpauth_url"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/")
    );
    let code = midgard_core::totp::code_at(&secret, now()).unwrap();
    let (s, b) = c.post("/me/totp/confirm", json!({ "code": code })).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let recovery: Vec<String> = serde_json::from_value(b["recovery_codes"].clone()).unwrap();
    assert_eq!(recovery.len(), 10);
    assert_eq!(
        b["authenticated"], true,
        "this browser stays signed in with a new session"
    );
    assert!(recovery.iter().all(|r| r.len() == 19));
    let sessions: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM session s JOIN account a ON a.id = s.account_id WHERE a.email = 't@cp.test'",
    )
    .fetch_one(&env.pg)
    .await
    .unwrap();
    assert_eq!(
        sessions, 1,
        "sessions from before 2FA are gone, not only invalid"
    );
    assert_eq!(c.get("/me/realms/hr/game-accounts").await.0, StatusCode::OK);

    let mut d = env.client();
    let (s, b) = d
        .post(
            "/auth/login",
            json!({ "email": "t@cp.test", "password": "tess password 1" }),
        )
        .await;
    assert_eq!(
        (s, b["mfa_required"].as_bool()),
        (StatusCode::OK, Some(true))
    );
    let pending_cookie = d.cookie.clone();
    assert_eq!(
        d.get("/me/realms/hr/game-accounts").await.1["code"],
        "mfa_required"
    );
    // The code used for enrolment cannot be used again (same time step).
    assert_eq!(
        d.post("/auth/totp", json!({ "code": code })).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (s, b) = d
        .post("/auth/totp", json!({ "code": recovery[0].to_uppercase() }))
        .await;
    assert_eq!(
        (s, b["authenticated"].as_bool()),
        (StatusCode::OK, Some(true)),
        "{b}"
    );
    assert_eq!(d.get("/me/realms/hr/game-accounts").await.0, StatusCode::OK);
    assert_ne!(
        d.cookie, pending_cookie,
        "the second factor rotates the session"
    );
    let mut fixated = env.client();
    fixated.cookie = pending_cookie;
    assert_eq!(fixated.get("/auth/session").await.1["account"], Value::Null);

    let mut e = env.client();
    e.post(
        "/auth/login",
        json!({ "email": "t@cp.test", "password": "tess password 1" }),
    )
    .await;
    assert_eq!(
        e.post("/auth/totp", json!({ "code": recovery[0] })).await.0,
        StatusCode::UNAUTHORIZED,
        "recovery codes work once"
    );
    env.drop().await;
}

#[tokio::test]
async fn password_reset_ends_every_session_also_a_stolen_one() {
    let Some(env) = Env::new().await else { return };
    let owner_c = env
        .signup("r@cp.test", "Rita", "rita password 1", true)
        .await;
    let mut owner = owner_c;
    let mut thief = env.client();
    thief.cookie = owner.cookie.clone();
    assert_eq!(thief.get("/auth/session").await.1["authenticated"], true);

    let mut c = env.client();
    assert_eq!(
        c.post("/auth/password-reset", json!({ "email": "r@cp.test" }))
            .await
            .0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        c.post("/auth/password-reset", json!({ "email": "nobody@cp.test" }))
            .await
            .0,
        StatusCode::ACCEPTED,
        "no account probing"
    );
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = 'r@cp.test'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    let token = midgard_store::accounts::email_token(&env.pg, id, "reset", 1)
        .await
        .unwrap();
    assert_eq!(
        c.post(
            "/auth/password-reset/confirm",
            json!({ "token": token, "password": "a brand new password" })
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );

    assert_eq!(thief.get("/auth/session").await.1["authenticated"], false);
    assert_eq!(owner.get("/auth/session").await.1["authenticated"], false);
    assert_eq!(
        c.post(
            "/auth/login",
            json!({ "email": "r@cp.test", "password": "rita password 1" })
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        c.post(
            "/auth/login",
            json!({ "email": "r@cp.test", "password": "a brand new password" })
        )
        .await
        .0,
        StatusCode::OK
    );
    env.drop().await;
}

#[tokio::test]
async fn linking_needs_the_game_password_and_works_once() {
    let Some(env) = Env::new().await else { return };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "oldpass1");
    sqlx::query(
        "INSERT INTO login (userid, user_pass, sex, email) VALUES ('Veteran', ?, 'M', 'v@x.y')",
    )
    .bind(&md5)
    .execute(&env.my)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO login (userid, user_pass, sex, email) VALUES ('Server', ?, 'S', 'v@x.y')",
    )
    .bind(&md5)
    .execute(&env.my)
    .await
    .unwrap();

    let mut a = env
        .signup("a@cp.test", "Anna", "anna password 1", true)
        .await;
    let (s, b) = a
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "Veteran", "password": "wrong" }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("invalid_game_credentials"))
    );
    assert_eq!(
        a.post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "Server", "password": "oldpass1" })
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED,
        "inter-server accounts never"
    );
    let (s, b) = a
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "Veteran", "password": "oldpass1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");

    let mut bob = env
        .signup("b@cp.test", "Bob", "bob password 12", true)
        .await;
    let (s, b) = bob
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "Veteran", "password": "oldpass1" }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("already_linked"))
    );
    assert_eq!(
        bob.get("/me/realms/hr/game-accounts").await.1,
        json!([]),
        "Bob does not see Anna's account"
    );
    assert_eq!(
        a.get("/me/realms/hr/game-accounts").await.1[0]["userid"],
        "Veteran"
    );
    env.drop().await;
}

#[tokio::test]
async fn public_status_online_rankings_and_castles() {
    let login = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let map = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ports = format!(
        "status = {{ login = \"{}\", map = \"{}\" }}",
        login.local_addr().unwrap(),
        map.local_addr().unwrap()
    );
    let Some(env) = Env::with_realm(&ports).await else {
        return;
    };
    sqlx::raw_sql(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES
           (2000001, 'p1', 'x', 'M', 'a@b.c', 0), (2000002, 'gm', 'x', 'M', 'a@b.c', 99);
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`, `class`, `base_level`, `zeny`, `online`, `guild_id`) VALUES
           (150001, 2000001, 0, 'Knighty', 7, 99, 10, 1, 1), (150002, 2000001, 1, 'Vendor', 5, 50, 900, 1, 0),
           (150003, 2000002, 0, 'GM', 0, 255, 99999, 1, 0);
         INSERT INTO `vendings` (`id`, `account_id`, `char_id`, `sex`, `map`, `x`, `y`, `title`, `autotrade`)
           VALUES (1, 2000001, 150002, 'M', 'prontera', 1, 1, 't', 1);
         INSERT INTO `guild` (`guild_id`, `name`, `char_id`, `master`, `guild_lv`) VALUES (1, 'Burning', 150001, 'Knighty', 5);
         INSERT INTO `guild_castle` (`castle_id`, `guild_id`) VALUES (0, 1), (1, 0);",
    )
    .execute(&env.my)
    .await
    .unwrap();
    let mut c = env.client();

    let (_, before) = c.get("/status").await;
    assert_eq!(before[0]["state"], "unknown", "nothing checked yet");
    let mut monitor = crate::status::Monitor::default();
    monitor.tick(&env.state).await;
    let (s, b) = c.get("/status").await;
    assert_eq!(s, StatusCode::OK);
    let hr = &b[0];
    assert_eq!(
        (
            hr["state"].as_str(),
            hr["players"].as_u64(),
            hr["autotraders"].as_u64()
        ),
        (Some("online"), Some(1), Some(1)),
        "{hr}"
    );
    assert_eq!(hr["peak"], 1);
    assert!(hr["online_since"].is_string());

    drop(map);
    monitor.tick(&env.state).await;
    let hr = c.get("/status").await.1[0].clone();
    assert_eq!(
        (hr["state"].as_str(), hr["players"].as_u64()),
        (Some("degraded"), Some(0)),
        "map down: stale online rows do not count"
    );
    assert_eq!(hr["peak"], 1, "the peak stays");
    assert!(hr["online_since"].is_null());
    let samples: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM realm_status_sample")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert_eq!(samples, 2, "one per state change");
    let (s, h) = c.get("/status/hr/history?range=24h").await;
    assert_eq!(
        (s, h.as_array().map(Vec::len)),
        (StatusCode::OK, Some(1)),
        "both samples in one 5-minute point: {h}"
    );
    assert_eq!(
        c.get("/status/hr/history?range=1y").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    drop(login);

    let (s, b) = c.get("/realms/hr/online").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        (
            b["total"].as_u64(),
            b["players"].as_u64(),
            b["autotraders"].as_u64()
        ),
        (Some(1), Some(1), Some(1))
    );
    assert_eq!(b["entries"][0]["name"], "Knighty");
    assert_eq!(b["entries"][0]["class_name"], "Knight");
    assert_eq!(b["entries"][0]["guild"], "Burning");
    let (_, b) = c.get("/realms/hr/online?show=autotraders").await;
    assert_eq!(b["entries"][0]["name"], "Vendor");
    assert_eq!(
        c.get("/realms/hr/online?show=gms").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    let (s, b) = c.get("/realms/hr/rankings/zeny").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let names: Vec<&str> = b["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Vendor", "Knighty"], "GM hidden");
    // Cached: a new rich character does not appear before the next refresh.
    sqlx::query("UPDATE `char` SET `zeny` = 5000 WHERE `char_id` = 150001")
        .execute(&env.my)
        .await
        .unwrap();
    assert_eq!(
        c.get("/realms/hr/rankings/zeny").await.1["entries"][0]["name"],
        "Vendor"
    );
    let (_, b) = c.get("/realms/hr/rankings/base?class=13").await;
    assert_eq!(
        b["entries"][0]["name"], "Knighty",
        "mounted Knight id finds Knights"
    );
    assert_eq!(
        c.get("/realms/hr/rankings/base?class=9999").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        c.get("/realms/hr/rankings/fame").await.0,
        StatusCode::NOT_FOUND
    );
    let (s, b) = c.get("/realms/hr/rankings/mvp").await;
    assert_eq!(
        (s, b["available"].as_bool()),
        (StatusCode::OK, Some(false)),
        "no mvplog table: {b}"
    );
    let (_, b) = c.get("/realms/hr/rankings/base?offset=1&limit=1").await;
    assert_eq!(
        (b["total"].as_u64(), b["entries"][0]["rank"].as_u64()),
        (Some(2), Some(2))
    );

    let (_, b) = c.get("/realms/hr/guilds/ranking").await;
    assert_eq!(
        (
            b["entries"][0]["name"].as_str(),
            b["entries"][0]["castles"].as_u64()
        ),
        (Some("Burning"), Some(1))
    );
    let (_, b) = c.get("/realms/hr/castles").await;
    assert_eq!(b["entries"][0]["guild_name"], "Burning");
    assert_eq!(
        b["entries"][0]["name"], "Castle 0",
        "no realm data: id only"
    );
    assert_eq!(b["entries"][1]["guild_id"], 0);
    assert_eq!(c.get("/realms/nope/castles").await.0, StatusCode::NOT_FOUND);

    // WoE history: the first check saw the owners (no exact time, no change); a capture shows up after the next one.
    assert!(b["entries"][0]["since"].is_string());
    assert_eq!(b["entries"][0]["since_exact"], false);
    assert_eq!(c.get("/realms/hr/castles/history").await.1, json!([]));
    sqlx::query("UPDATE `guild_castle` SET `guild_id` = 1 WHERE `castle_id` = 1")
        .execute(&env.my)
        .await
        .unwrap();
    monitor.tick(&env.state).await;
    monitor.tick(&env.state).await;
    for key in ["castles:hr", "castle-since:hr"] {
        env.state.api.cache.forget(key);
    }
    let (_, h) = c.get("/realms/hr/castles/history").await;
    assert_eq!(
        h.as_array().unwrap().len(),
        1,
        "one change, recorded once: {h}"
    );
    assert_eq!(
        (h[0]["castle_id"].clone(), h[0]["guild_name"].clone()),
        (json!(1), json!("Burning"))
    );
    let (_, b) = c.get("/realms/hr/castles").await;
    assert_eq!(
        (
            b["entries"][1]["guild_id"].clone(),
            b["entries"][1]["since_exact"].clone()
        ),
        (json!(1), json!(true))
    );
    let (_, only0) = c.get("/realms/hr/castles/history?castle=0").await;
    assert_eq!(only0, json!([]));
    let (_, b) = c.get("/classes").await;
    assert!(
        b.as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "Rune Knight")
    );
    env.drop().await;
}

#[tokio::test]
async fn characters_self_help_and_no_access_to_other_accounts() {
    let Some(env) = Env::new().await else { return };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES (2000001, 'annagame', '{md5}', 'F', 'a@b.c');
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`, `class`, `base_level`, `last_map`, `save_map`, `save_x`, `save_y`, `online`) VALUES
           (150001, 2000001, 0, 'Anna', 4054, 175, 'broken', 'prontera', 150, 180, 0),
           (150002, 2000001, 1, 'AnnaAlt', 7, 99, 'prontera', 'prontera', 150, 180, 1);
         INSERT INTO `inventory` (`char_id`, `nameid`, `amount`, `equip`, `refine`, `card0`) VALUES (150001, 1201, 1, 34, 4, 4001);"
    )))
    .execute(&env.my)
    .await
    .unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let (s, b) = anna
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "annagame", "password": "gamepass1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;

    let (s, list) = anna.get("/me/realms/hr/characters").await;
    assert_eq!(s, StatusCode::OK, "{list}");
    assert_eq!(list.as_array().map(Vec::len), Some(2));
    assert_eq!(
        (list[0]["userid"].as_str(), list[0]["class_name"].as_str()),
        (Some("annagame"), Some("Rune Knight"))
    );
    assert_eq!(bob.get("/me/realms/hr/characters").await.1, json!([]));

    let (_, d) = anna.get("/me/realms/hr/characters/150001").await;
    assert_eq!(d["equipment"][0]["positions"], json!(["weapon", "shield"]));
    assert_eq!(d["equipment"][0]["cards"][0]["item_id"], 4001);
    assert_eq!(
        d["equipment"][0]["name"], "Item 1201",
        "no realm data: ids only"
    );

    // Every route with a character id, taken from the API description: Bob gets 404 for Anna's character.
    let doc = crate::api::openapi_json();
    let doc: Value = serde_json::from_str(&doc).unwrap();
    let mut checked = 0;
    for (path, ops) in doc["paths"].as_object().unwrap() {
        if !path.contains("{char_id}") {
            continue;
        }
        let url = path.replace("{realm}", "hr").replace("{char_id}", "150001");
        for method in ops.as_object().unwrap().keys() {
            let m = Method::from_bytes(method.to_uppercase().as_bytes()).unwrap();
            let body = (m != Method::GET).then(|| json!({ "action": "reset_position" }));
            let csrf = bob.csrf.clone().unwrap();
            let (s, b) = bob
                .send(m.clone(), &url, body, &[("x-csrf-token", &csrf)])
                .await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{m} {url}: {b}");
            checked += 1;
        }
    }
    assert!(checked >= 2, "detail and fix are covered");
    let (s, _) = bob
        .post(
            "/me/realms/hr/characters/swap-slots",
            json!({ "a": 150001, "b": 150002 }),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let map: String = sqlx::query_scalar("SELECT `last_map` FROM `char` WHERE `char_id` = 150001")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(map, "broken", "Bob changed nothing");

    let (s, b) = anna
        .post(
            "/me/realms/hr/characters/150002/fix",
            json!({ "action": "reset_position" }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("character_online"))
    );
    let (s, _) = anna
        .post(
            "/me/realms/hr/characters/150001/fix",
            json!({ "action": "delete" }),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, b) = anna
        .post(
            "/me/realms/hr/characters/150001/fix",
            json!({ "action": "reset_position" }),
        )
        .await;
    assert_eq!(
        (s, b["status"].as_str()),
        (StatusCode::OK, Some("done")),
        "{b}"
    );
    let map: String = sqlx::query_scalar("SELECT `last_map` FROM `char` WHERE `char_id` = 150001")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(map, "prontera");
    let (s, _) = anna
        .post(
            "/me/realms/hr/characters/swap-slots",
            json!({ "a": 150001, "b": 150002 }),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "AnnaAlt is online");
    env.drop().await;
}

impl Env {
    /// Body of the last mail to `to`.
    fn last_mail(&self, to: &str) -> String {
        self.mails
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|m| m.0 == to)
            .map(|m| m.2.clone())
            .unwrap_or_default()
    }
}

fn code_in(mail: &str) -> String {
    let digits: String = mail
        .split("code: ")
        .nth(1)
        .unwrap_or("")
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ' ')
        .filter(char::is_ascii_digit)
        .collect();
    assert_eq!(digits.len(), 6, "{mail}");
    digits
}

#[tokio::test]
async fn sign_in_with_an_e_mail_code_keeps_the_second_factor() {
    let Some(env) = Env::new().await else { return };
    let mut owner = env
        .signup("c@cp.test", "Cleo", "cleo password 1", true)
        .await;
    let mut c = env.client();
    assert_eq!(
        c.post(
            "/auth/login-code/request",
            json!({ "email": "nobody@cp.test" })
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    assert_eq!(env.last_mail("nobody@cp.test"), "", "no mail, same answer");

    assert_eq!(
        c.post("/auth/login-code/request", json!({ "email": "C@cp.test" }))
            .await
            .0,
        StatusCode::ACCEPTED
    );
    let first = code_in(&env.last_mail("c@cp.test"));
    assert_eq!(
        c.post("/auth/login-code/request", json!({ "email": "c@cp.test" }))
            .await
            .0,
        StatusCode::ACCEPTED
    );
    let code = code_in(&env.last_mail("c@cp.test"));
    if first != code {
        let (s, _) = c
            .post(
                "/auth/login-code",
                json!({ "email": "c@cp.test", "code": first }),
            )
            .await;
        assert_eq!(
            s,
            StatusCode::UNAUTHORIZED,
            "a new code replaces the old one"
        );
    }
    let wrong = if code == "000000" { "111111" } else { "000000" };
    assert_eq!(
        c.post(
            "/auth/login-code",
            json!({ "email": "c@cp.test", "code": wrong })
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let (s, b) = c
        .post(
            "/auth/login-code",
            json!({ "email": "c@cp.test", "code": format!("{} {}", &code[..3], &code[3..]) }),
        )
        .await;
    assert_eq!(
        (s, b["authenticated"].as_bool()),
        (StatusCode::OK, Some(true)),
        "{b}"
    );
    let (s, _) = env
        .client()
        .post(
            "/auth/login-code",
            json!({ "email": "c@cp.test", "code": code }),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "a code works once");

    // With 2FA the code replaces only the password.
    let (_, b) = owner.post("/me/totp/setup", json!({})).await;
    let secret = midgard_core::totp::secret_from_base32(b["secret"].as_str().unwrap()).unwrap();
    let totp = midgard_core::totp::code_at(&secret, now()).unwrap();
    assert_eq!(
        owner
            .post("/me/totp/confirm", json!({ "code": totp }))
            .await
            .0,
        StatusCode::OK
    );
    let mut d = env.client();
    d.post("/auth/login-code/request", json!({ "email": "c@cp.test" }))
        .await;
    let code = code_in(&env.last_mail("c@cp.test"));
    let (_, b) = d
        .post(
            "/auth/login-code",
            json!({ "email": "c@cp.test", "code": code }),
        )
        .await;
    assert_eq!(
        (b["authenticated"].as_bool(), b["mfa_required"].as_bool()),
        (Some(false), Some(true)),
        "{b}"
    );
    assert_eq!(
        d.get("/me/realms/hr/game-accounts").await.1["code"],
        "mfa_required"
    );

    // Five tries per code, then the code is gone even for the right digits.
    let mut e = env.client();
    e.post("/auth/login-code/request", json!({ "email": "c@cp.test" }))
        .await;
    let code = code_in(&env.last_mail("c@cp.test"));
    let wrong = if code == "000000" { "111111" } else { "000000" };
    for _ in 0..5 {
        let mut x = env.client();
        assert_eq!(
            x.post(
                "/auth/login-code",
                json!({ "email": "c@cp.test", "code": wrong })
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        e.post(
            "/auth/login-code",
            json!({ "email": "c@cp.test", "code": code })
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    env.drop().await;
}

impl Client {
    /// Turns on 2FA for this signed-in browser (the server gives it a new session).
    async fn enroll_totp(&mut self) {
        let (s, b) = self.post("/me/totp/setup", json!({})).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let secret = midgard_core::totp::secret_from_base32(b["secret"].as_str().unwrap()).unwrap();
        let code = midgard_core::totp::code_at(&secret, now()).unwrap();
        let (s, b) = self.post("/me/totp/confirm", json!({ "code": code })).await;
        assert_eq!(s, StatusCode::OK, "{b}");
    }
}

async fn admin_client(env: &Env) -> Client {
    let token = midgard_store::setup::ensure_token(&env.pg, false)
        .await
        .unwrap()
        .unwrap();
    let mut c = env.client();
    let (s, b) = c
        .post("/setup", json!({ "token": token, "email": "root@cp.test", "display_name": "Root", "password": "a long admin password" }))
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    c
}

async fn account_id(env: &Env, email: &str) -> String {
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = $1")
        .bind(email)
        .fetch_one(&env.pg)
        .await
        .unwrap();
    id.to_string()
}

#[tokio::test]
async fn staff_permissions_ranks_locks_and_bans() {
    let Some(env) = Env::new().await else { return };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES
           (2000001, 'pgame', '{md5}', 'M', 'a@b.c', 0), (2000002, 'gmgame', '{md5}', 'M', 'a@b.c', 99);"
    )))
    .execute(&env.my)
    .await
    .unwrap();

    let mut root = admin_client(&env).await;
    let mut player = env
        .signup("p@cp.test", "Pia", "pia password 12", true)
        .await;
    let (s, _) = player
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "pgame", "password": "gamepass1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let mut gina = env
        .signup("g@cp.test", "Gina", "gina password 1", true)
        .await;
    let pia = account_id(&env, "p@cp.test").await;
    let gina_id = account_id(&env, "g@cp.test").await;
    let root_id = account_id(&env, "root@cp.test").await;

    // Every staff route from the API description: players get 403, and so does the admin until 2FA is on.
    let doc: Value = serde_json::from_str(&crate::api::openapi_json()).unwrap();
    let mut routes = Vec::new();
    for (path, ops) in doc["paths"].as_object().unwrap() {
        if !path.starts_with("/admin") {
            continue;
        }
        let url = path
            .replace("{id}", &pia)
            .replace("{realm}", "hr")
            .replace("{account_id}", "2000001");
        for method in ops.as_object().unwrap().keys() {
            routes.push((
                Method::from_bytes(method.to_uppercase().as_bytes()).unwrap(),
                url.clone(),
            ));
        }
    }
    assert!(routes.len() >= 8, "{routes:?}");
    for (who, client, code) in [
        ("player", &mut player, "not_staff"),
        ("admin without 2FA", &mut root, "staff_needs_2fa"),
    ] {
        for (m, url) in &routes {
            let body = (*m != Method::GET)
                .then(|| json!({ "reason": "test", "locked": true, "roles": ["admin"] }));
            let csrf = client.csrf.clone().unwrap();
            let (s, b) = client
                .send(m.clone(), url, body, &[("x-csrf-token", &csrf)])
                .await;
            assert_eq!(
                (s, b["code"].as_str()),
                (StatusCode::FORBIDDEN, Some(code)),
                "{who}: {m} {url}"
            );
        }
    }
    let state: i64 = sqlx::query_scalar(
        "SELECT CAST(`state` AS SIGNED) FROM `login` WHERE `account_id` = 2000001",
    )
    .fetch_one(&env.my)
    .await
    .unwrap();
    assert_eq!(state, 0, "nothing was banned on the way");

    root.enroll_totp().await;
    let (s, b) = root.get("/admin/overview").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["accounts"], 3);
    let (_, found) = root.get("/admin/accounts?q=pgam").await;
    assert_eq!(found[0]["email"], "p@cp.test", "found by the game user id");
    let (_, d) = root.get(&format!("/admin/accounts/{pia}")).await;
    assert_eq!(
        (
            d["game"][0]["userid"].as_str(),
            d["game"][0]["standing"].as_str()
        ),
        (Some("pgame"), Some("ok")),
        "{d}"
    );

    // Roles: Gina becomes GM.
    let (s, _) = root
        .send(
            Method::PUT,
            &format!("/admin/accounts/{gina_id}/roles"),
            Some(json!({ "roles": ["gm"], "reason": "new GM" })),
            &[("x-csrf-token", &root.csrf.clone().unwrap())],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, sess) = gina.get("/auth/session").await;
    assert_eq!(
        (
            sess["account"]["is_staff"].as_bool(),
            sess["must_enroll_2fa"].as_bool()
        ),
        (Some(true), Some(true))
    );
    gina.enroll_totp().await;
    let (_, me) = gina.get("/me/permissions").await;
    assert_eq!(me["roles"], json!(["gm"]));

    // Rank: Gina cannot touch the admin, cannot hand out roles, cannot ban a GM game account.
    let (s, b) = gina
        .post(
            &format!("/admin/accounts/{root_id}/lock"),
            json!({ "locked": true, "reason": "coup" }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("rank_too_low"))
    );
    let (s, b) = gina
        .send(
            Method::PUT,
            &format!("/admin/accounts/{pia}/roles"),
            Some(json!({ "roles": ["gm"], "reason": "friend" })),
            &[("x-csrf-token", &gina.csrf.clone().unwrap())],
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("missing_permission"))
    );
    let (s, b) = gina
        .post(
            "/admin/realms/hr/game-accounts/2000002/ban",
            json!({ "reason": "gm account" }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("rank_too_low"))
    );
    let (s, b) = root
        .post(
            &format!("/admin/accounts/{root_id}/lock"),
            json!({ "locked": true, "reason": "oops" }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("not_on_yourself"))
    );

    // Bans on the game account; a reason is required.
    let (s, _) = gina
        .post(
            "/admin/realms/hr/game-accounts/2000001/ban",
            json!({ "reason": "" }),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, b) = gina
        .post(
            "/admin/realms/hr/game-accounts/2000001/ban",
            json!({ "reason": "botting", "days": 3, "kick": true }),
        )
        .await;
    assert_eq!(
        (s, b["kicked"].as_bool()),
        (StatusCode::OK, Some(false)),
        "no og_command table here: {b}"
    );
    let (_, d) = gina.get(&format!("/admin/accounts/{pia}")).await;
    assert_eq!(d["game"][0]["standing"], "banned_until");
    let (s, _) = gina
        .post(
            "/admin/realms/hr/game-accounts/2000001/ban",
            json!({ "reason": "again" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (st, until): (i64, i64) = sqlx::query_as("SELECT CAST(`state` AS SIGNED), CAST(`unban_time` AS SIGNED) FROM `login` WHERE `account_id` = 2000001").fetch_one(&env.my).await.unwrap();
    assert!(st == 5 && until > 0);
    let (s, _) = gina
        .post(
            "/admin/realms/hr/game-accounts/2000001/unban",
            json!({ "reason": "appeal accepted" }),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (st, until): (i64, i64) = sqlx::query_as("SELECT CAST(`state` AS SIGNED), CAST(`unban_time` AS SIGNED) FROM `login` WHERE `account_id` = 2000001").fetch_one(&env.my).await.unwrap();
    assert_eq!((st, until), (0, 0));

    // Locking signs the player out everywhere.
    let (s, _) = gina
        .post(
            &format!("/admin/accounts/{pia}/lock"),
            json!({ "locked": true, "reason": "chargeback" }),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(player.get("/auth/session").await.1["authenticated"], false);
    let (s, b) = env
        .client()
        .post(
            "/auth/login",
            json!({ "email": "p@cp.test", "password": "pia password 12" }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("account_locked"))
    );
    let (_, ov) = root.get("/admin/overview").await;
    let actions: Vec<&str> = ov["recent_staff_actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["action"].as_str().unwrap())
        .collect();
    assert!(
        actions.contains(&"admin.account_locked")
            && actions.contains(&"admin.game_banned")
            && actions.contains(&"admin.roles_changed"),
        "{actions:?}"
    );
    env.drop().await;
}

/// What a fake S3 endpoint received: method, path, headers, body.
type S3Seen = Arc<std::sync::Mutex<Vec<(String, String, axum::http::HeaderMap, Vec<u8>)>>>;

/// A fake S3 endpoint that stores nothing; PUTs to a path containing `fail` (the shared string) answer 500.
async fn fake_s3() -> (u16, S3Seen, Arc<std::sync::Mutex<String>>) {
    let seen: S3Seen = Arc::default();
    let fail: Arc<std::sync::Mutex<String>> = Arc::default();
    let (s, f) = (seen.clone(), fail.clone());
    let app = axum::Router::new().fallback(
        move |method: Method,
              uri: axum::http::Uri,
              headers: axum::http::HeaderMap,
              body: axum::body::Bytes| {
            let (s, f) = (s.clone(), f.clone());
            async move {
                let path = uri.path().to_string();
                let failing = {
                    let f = f.lock().unwrap();
                    !f.is_empty() && path.contains(f.as_str())
                };
                s.lock()
                    .unwrap()
                    .push((method.to_string(), path, headers, body.to_vec()));
                if failing {
                    StatusCode::INTERNAL_SERVER_ERROR
                } else if method == Method::DELETE {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::OK
                }
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, seen, fail)
}

#[tokio::test]
async fn pictures_are_mirrored_to_a_bucket_and_served_from_there_once_complete() {
    use sha2::Digest;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    let key_file = dir.path().join("s3-secret");
    std::fs::write(&key_file, "s3cr3t\n").unwrap();
    let (port, seen, fail) = fake_s3().await;
    let Some(env) = Env::with_toml(
        &format!(
            "data_dir = \"{data}\"\n[assets.s3]\nendpoint = \"http://127.0.0.1:{port}\"\nregion = \"auto\"\n\
             bucket = \"ro-assets\"\nprefix = \"cp\"\naccess_key_id = \"AKTEST\"\nsecret_access_key_file = \"{}\"\n\
             public_url = \"https://cdn.example.org/cp\"",
            key_file.display().to_string().replace('\\', "/")
        ),
        "",
    )
    .await
    else {
        return;
    };
    let assets = dir.path().join("assets");
    let put = |p: &str, body: &str| {
        std::fs::create_dir_all(assets.join(p).parent().unwrap()).unwrap();
        std::fs::write(assets.join(p), body).unwrap();
    };
    let version = |v: u64| {
        std::fs::write(
            assets.join("manifest.json"),
            format!(r#"{{"version":{v},"item_icons":1,"item_pictures":1}}"#),
        )
        .unwrap();
    };
    put("item/501.webp", "imported icon");
    put("custom/item/501.webp", "uploaded icon");
    put("collection/501.webp", "picture");
    put("mob/1002.webp", "poring");
    put("map/prt_fild08.webp", "map");
    put("site/hero-1.jpg", "stays here");
    version(42);
    let cfg = env.state.api.config.assets.s3.clone().unwrap();
    let bucket = crate::s3::Bucket::new(
        &cfg,
        cfg.secret_access_key().unwrap().unwrap(),
        reqwest::Client::new(),
    );
    let status = env.state.api.mirror.clone().unwrap();
    let mut c = env.client();
    let base = |b: Value| b["media_base"].as_str().unwrap().to_string();
    assert_eq!(base(c.get("/assets").await.1), "/media");

    // A failed upload: the rest is kept, but browsers stay on /media.
    *fail.lock().unwrap() = "mob/".into();
    let err = crate::asset_mirror::sync_once(&env.state, &bucket, &status)
        .await
        .unwrap_err();
    assert!(err.contains("mob/1002.webp"), "{err}");
    assert_eq!(base(c.get("/assets").await.1), "/media");
    fail.lock().unwrap().clear();
    let r = crate::asset_mirror::sync_once(&env.state, &bucket, &status)
        .await
        .unwrap();
    assert_eq!(
        (r.uploaded, r.deleted, r.failed),
        (1, 0, 0),
        "only the mob again"
    );
    assert_eq!(base(c.get("/assets").await.1), "https://cdn.example.org/cp");
    {
        let seen = seen.lock().unwrap();
        let mut keys: Vec<&str> = seen.iter().map(|(_, p, ..)| p.as_str()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(
            keys,
            [
                "/ro-assets/cp/collection/501.webp",
                "/ro-assets/cp/item/501.webp",
                "/ro-assets/cp/map/prt_fild08.webp",
                "/ro-assets/cp/mob/1002.webp"
            ]
        );
        let (m, _, h, body) = seen
            .iter()
            .find(|(_, p, ..)| p == "/ro-assets/cp/item/501.webp")
            .unwrap();
        assert_eq!(
            (m.as_str(), body.as_slice()),
            ("PUT", &b"uploaded icon"[..]),
            "the picture browsers see"
        );
        assert_eq!(h["content-type"], "image/webp");
        assert_eq!(h["cache-control"], "public, max-age=31536000, immutable");
        assert_eq!(
            h["x-amz-content-sha256"],
            hex::encode(sha2::Sha256::digest(body)).as_str()
        );
        assert!(
            h["authorization"]
                .to_str()
                .unwrap()
                .starts_with("AWS4-HMAC-SHA256 Credential=AKTEST/"),
            "{:?}",
            h["authorization"]
        );
    }
    let res = env
        .app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert!(
        res.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("img-src 'self' https://cdn.example.org data: blob:")
    );

    // Nothing changed: nothing is sent.
    let before = seen.lock().unwrap().len();
    let r = crate::asset_mirror::sync_once(&env.state, &bucket, &status)
        .await
        .unwrap();
    assert_eq!((r.uploaded, r.deleted), (0, 0));
    assert_eq!(seen.lock().unwrap().len(), before);

    // The upload is removed and a map is gone: the imported icon goes up, the map is deleted. Until then: /media.
    std::fs::remove_file(assets.join("custom/item/501.webp")).unwrap();
    std::fs::remove_file(assets.join("map/prt_fild08.webp")).unwrap();
    version(43);
    assert_eq!(base(c.get("/assets").await.1), "/media");
    let r = crate::asset_mirror::sync_once(&env.state, &bucket, &status)
        .await
        .unwrap();
    assert_eq!((r.uploaded, r.deleted), (1, 1));
    {
        let seen = seen.lock().unwrap();
        let new: Vec<(&str, &str, &[u8])> = seen[before..]
            .iter()
            .map(|(m, p, _, b)| (m.as_str(), p.as_str(), b.as_slice()))
            .collect();
        assert!(
            new.contains(&("PUT", "/ro-assets/cp/item/501.webp", &b"imported icon"[..])),
            "{new:?}"
        );
        assert!(
            new.contains(&("DELETE", "/ro-assets/cp/map/prt_fild08.webp", &b""[..])),
            "{new:?}"
        );
    }
    assert_eq!(base(c.get("/assets").await.1), "https://cdn.example.org/cp");

    // After a restart the state file says the bucket is complete: no uploads, CDN at once.
    let fresh = crate::asset_mirror::Status::new("https://cdn.example.org/cp");
    let before = seen.lock().unwrap().len();
    let r = crate::asset_mirror::sync_once(&env.state, &bucket, &fresh)
        .await
        .unwrap();
    assert_eq!(
        (r.uploaded, r.deleted, seen.lock().unwrap().len()),
        (0, 0, before)
    );
    assert_eq!(fresh.media_base(43), "https://cdn.example.org/cp");
    env.drop().await;
}

#[tokio::test]
async fn assets_are_served_by_id_with_cache_headers() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    let Some(env) = Env::with_toml(&format!("data_dir = \"{data}\""), "").await else {
        return;
    };
    let mut c = env.client();
    assert_eq!(
        c.get("/assets").await.1["version"],
        0,
        "nothing imported yet"
    );

    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("item")).unwrap();
    std::fs::write(assets.join("item/501.webp"), b"RIFF-test").unwrap();
    std::fs::write(assets.join("secret.txt"), b"no").unwrap();
    std::fs::write(
        assets.join("manifest.json"),
        r#"{"version":42,"item_icons":1,"item_pictures":0}"#,
    )
    .unwrap();
    assert_eq!(c.get("/assets").await.1["item_icons"], 1);

    let fetch = |uri: &str, etag: Option<&str>| {
        let mut req = Request::builder().uri(uri);
        if let Some(e) = etag {
            req = req.header(header::IF_NONE_MATCH, e);
        }
        env.app.clone().oneshot(req.body(Body::empty()).unwrap())
    };
    let res = fetch("/media/item/501.webp?v=42", None).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/webp");
    assert!(
        res.headers()[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let etag = res.headers()[header::ETAG].to_str().unwrap().to_string();
    let res = fetch("/media/item/501.webp", Some(&etag)).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        res.headers()[header::CACHE_CONTROL],
        "public, no-cache",
        "an old ?v is not immutable"
    );

    std::fs::create_dir_all(assets.join("mob")).unwrap();
    std::fs::write(assets.join("mob/1002.webp"), b"RIFF-mob").unwrap();
    std::fs::create_dir_all(assets.join("map")).unwrap();
    std::fs::write(assets.join("map/prt_fild08.webp"), b"RIFF-map").unwrap();
    for ok in ["/media/mob/1002.webp", "/media/map/prt_fild08.webp"] {
        assert_eq!(
            fetch(ok, None).await.unwrap().status(),
            StatusCode::OK,
            "{ok}"
        );
    }
    for bad in [
        "/media/item/502.webp",
        "/media/item/..%2Fsecret.txt",
        "/media/manifest/1.webp",
        "/media/item/1e3.webp",
        "/media/item/501.png",
        "/media/mob/poring.webp",
        "/media/map/PRT_FILD08.webp",
        "/media/map/..%2F..%2Fmanifest.webp",
    ] {
        assert_eq!(
            fetch(bad, None).await.unwrap().status(),
            StatusCode::NOT_FOUND,
            "{bad}"
        );
    }
    env.drop().await;
}

#[tokio::test]
async fn news_drafts_realms_permissions_and_sanitising() {
    let Some(env) = Env::new().await else { return };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let mut sue = env
        .signup("s@cp.test", "Sue", "sue password 12", true)
        .await;
    let sue_id = account_id(&env, "s@cp.test").await;
    let csrf = root.csrf.clone().unwrap();
    let (s, _) = root
        .send(
            Method::PUT,
            &format!("/admin/accounts/{sue_id}/roles"),
            Some(json!({ "roles": ["support"], "reason": "helps players" })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    sue.enroll_totp().await;

    let article = |title: &str, realm: Option<&str>, published: bool| json!({ "title": title, "markdown": "**Hi** <script>alert(1)</script>", "realm": realm, "pinned": false, "published": published });
    let (s, b) = sue
        .post("/admin/news", article("Support may not", None, true))
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("missing_permission"))
    );

    let (s, b) = root
        .post("/admin/news", article("Everyone", None, true))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let everyone = b["id"].as_i64().unwrap();
    let (_, b) = root
        .post("/admin/news", article("HR only", Some("hr"), true))
        .await;
    let hr_only = b["id"].as_i64().unwrap();
    let (_, b) = root
        .post("/admin/news", article("Draft", None, false))
        .await;
    let draft = b["id"].as_i64().unwrap();
    let (s, b) = root
        .post("/admin/news", article("Nowhere", Some("nope"), true))
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("unknown_realm"))
    );

    let mut guest = env.client();
    let titles = |b: &Value| -> Vec<String> {
        b["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_string())
            .collect()
    };
    let (_, all) = guest.get("/news").await;
    assert_eq!(all["total"], 2, "everything published, no drafts");
    let (_, mlr) = guest.get("/news?realm=mlr").await;
    assert_eq!(
        titles(&mlr),
        ["Everyone"],
        "another realm does not see HR news"
    );
    let (_, hr) = guest.get("/news?realm=hr").await;
    assert_eq!(hr["total"], 2);
    let html = all["items"][0]["html"].as_str().unwrap();
    assert!(
        html.contains("<strong>Hi</strong>") && !html.contains("<script"),
        "{html}"
    );
    assert_eq!(
        guest.get(&format!("/news/{draft}")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        guest.get(&format!("/news/{everyone}")).await.0,
        StatusCode::OK
    );

    // Publishing a draft makes it public; unpublishing hides it again; delete removes it.
    let put = |id: i64, published: bool| {
        (
            format!("/admin/news/{id}"),
            json!({ "title": "Draft", "markdown": "x", "realm": null, "pinned": true, "published": published }),
        )
    };
    let (url, body) = put(draft, true);
    assert_eq!(
        root.send(Method::PUT, &url, Some(body), &[("x-csrf-token", &csrf)])
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (_, all) = guest.get("/news?realm=mlr").await;
    assert_eq!(titles(&all), ["Draft", "Everyone"], "pinned first");
    let (url, body) = put(draft, false);
    root.send(Method::PUT, &url, Some(body), &[("x-csrf-token", &csrf)])
        .await;
    assert_eq!(titles(&guest.get("/news?realm=mlr").await.1), ["Everyone"]);
    let (s, _) = root
        .send(
            Method::DELETE,
            &format!("/admin/news/{hr_only}"),
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        guest.get(&format!("/news/{hr_only}")).await.0,
        StatusCode::NOT_FOUND
    );

    let (_, staff_list) = root.get("/admin/news").await;
    assert_eq!(
        staff_list.as_array().unwrap().len(),
        2,
        "drafts are listed for staff"
    );
    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'news.%' ORDER BY id")
            .fetch_all(&env.pg)
            .await
            .unwrap();
    assert_eq!(
        actions,
        [
            "news.created",
            "news.created",
            "news.created",
            "news.updated",
            "news.updated",
            "news.deleted"
        ]
    );
    env.drop().await;
}

#[tokio::test]
async fn ip_bans_in_rathenas_format_and_not_on_yourself() {
    let Some(env) = Env::new().await else { return };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let mut sue = env
        .signup("s@cp.test", "Sue", "sue password 12", true)
        .await;
    let sue_id = account_id(&env, "s@cp.test").await;
    let csrf = root.csrf.clone().unwrap();
    root.send(
        Method::PUT,
        &format!("/admin/accounts/{sue_id}/roles"),
        Some(json!({ "roles": ["support"], "reason": "helps players" })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    sue.enroll_totp().await;
    let ban = |pattern: &str, days: Option<u32>| json!({ "pattern": pattern, "days": days, "reason": "bot farm" });

    let (s, b) = sue
        .post("/admin/realms/hr/ip-bans", ban("203.0.113.7", Some(7)))
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("missing_permission"))
    );
    // Test clients connect from 10.x.y.z.
    let (s, b) = root
        .post("/admin/realms/hr/ip-bans", ban("10.*", None))
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("ip_is_yours"))
    );
    for bad in ["*.*.*.*", "1.2.3", "203.0.113.7/20"] {
        let (s, b) = root.post("/admin/realms/hr/ip-bans", ban(bad, None)).await;
        assert_eq!(
            (s, b["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("ip_pattern_invalid")),
            "{bad}"
        );
    }

    let (s, b) = root
        .post("/admin/realms/hr/ip-bans", ban("203.0.113.7/24", Some(7)))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    assert_eq!(
        (b["pattern"].as_str(), b["addresses"].as_u64()),
        (Some("203.0.113.*"), Some(256))
    );
    let (_, b) = root
        .post("/admin/realms/hr/ip-bans", ban("198.51.100.1", None))
        .await;
    assert_eq!(b["pattern"], "198.51.100.1");

    // The login server's own check (ipban.cpp, ipban_check) for 203.0.113.9.
    let rathena_check = |ip: [u8; 4]| {
        let [a, b, c, d] = ip;
        format!(
            "SELECT count(*) FROM `ipbanlist` WHERE `rtime` > NOW() AND (`list` = '{a}.*.*.*' OR `list` = '{a}.{b}.*.*' \
             OR `list` = '{a}.{b}.{c}.*' OR `list` = '{a}.{b}.{c}.{d}')"
        )
    };
    let hits: i64 = sqlx::query_scalar(AssertSqlSafe(rathena_check([203, 0, 113, 9])))
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(hits, 1);
    let other: i64 = sqlx::query_scalar(AssertSqlSafe(rathena_check([203, 0, 114, 9])))
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(other, 0);

    let (_, list) = root.get("/admin/realms/hr/ip-bans").await;
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 2);
    let range = list.iter().find(|b| b["pattern"] == "203.0.113.*").unwrap();
    assert!(
        range["until"].is_string() && range["reason"].as_str().unwrap().contains("Root: bot farm"),
        "{range}"
    );
    let single = list
        .iter()
        .find(|b| b["pattern"] == "198.51.100.1")
        .unwrap();
    assert!(single["until"].is_null(), "permanent: {single}");

    let (s, _) = root
        .post(
            "/admin/realms/hr/ip-bans/unban",
            json!({ "pattern": "203.0.113.0/24", "reason": "false positive" }),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let hits: i64 = sqlx::query_scalar(AssertSqlSafe(rathena_check([203, 0, 113, 9])))
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(hits, 0);
    let (s, _) = root
        .post(
            "/admin/realms/hr/ip-bans/unban",
            json!({ "pattern": "203.0.113.*", "reason": "again" }),
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action LIKE 'admin.ip_%' ORDER BY id",
    )
    .fetch_all(&env.pg)
    .await
    .unwrap();
    assert_eq!(
        actions,
        ["admin.ip_banned", "admin.ip_banned", "admin.ip_unbanned"]
    );
    env.drop().await;
}

#[tokio::test]
async fn role_editor_rules_and_immediate_effect() {
    let Some(env) = Env::new().await else { return };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut gina = env
        .signup("g@cp.test", "Gina", "gina password 1", true)
        .await;
    let mut sue = env
        .signup("s@cp.test", "Sue", "sue password 12", true)
        .await;
    let (gina_id, sue_id) = (
        account_id(&env, "g@cp.test").await,
        account_id(&env, "s@cp.test").await,
    );
    let role = |id: &str, rank: i32, perms: &[&str]| json!({ "id": id, "name": format!("Role {id}"), "rank": rank, "permissions": perms, "reason": "team change" });
    async fn give(c: &mut Client, csrf: &str, who: &str, roles: &[&str]) -> StatusCode {
        c.send(
            Method::PUT,
            &format!("/admin/accounts/{who}/roles"),
            Some(json!({ "roles": roles, "reason": "team change" })),
            &[("x-csrf-token", csrf)],
        )
        .await
        .0
    }

    assert_eq!(
        root.post("/admin/roles", role("event", 200, &["news.manage"]))
            .await
            .0,
        StatusCode::CREATED
    );
    for (body, code) in [
        (role("event", 200, &[]), "role_exists"),
        (role("Bad Id", 200, &[]), "role_id_invalid"),
        (role("star", 200, &["*"]), "permission_invalid"),
        (role("top", 1000, &[]), "rank_invalid"),
    ] {
        let (_, b) = root.post("/admin/roles", body).await;
        assert_eq!(b["code"], code);
    }

    // A lead without `*` stays below her own rank and her own permissions.
    root.post(
        "/admin/roles",
        role(
            "lead",
            600,
            &["roles.manage", "accounts.view", "admin.dashboard"],
        ),
    )
    .await;
    assert_eq!(
        give(&mut root, &csrf, &gina_id, &["lead"]).await,
        StatusCode::NO_CONTENT
    );
    gina.enroll_totp().await;
    for (body, code) in [
        (role("boss", 700, &[]), "rank_too_low"),
        (role("bans", 100, &["ip.ban"]), "permission_not_yours"),
    ] {
        let (s, b) = gina.post("/admin/roles", body).await;
        assert_eq!((s, b["code"].as_str()), (StatusCode::FORBIDDEN, Some(code)));
    }
    assert_eq!(
        gina.post("/admin/roles", role("helper", 300, &["accounts.view"]))
            .await
            .0,
        StatusCode::CREATED
    );
    let g = gina.csrf.clone().unwrap();
    let (s, b) = gina
        .send(
            Method::PUT,
            "/admin/roles/admin",
            Some(json!({ "name": "x", "rank": 1, "permissions": [], "reason": "try" })),
            &[("x-csrf-token", &g)],
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("admin_role_fixed"))
    );

    // Permissions apply on the next request.
    give(&mut root, &csrf, &sue_id, &["event"]).await;
    sue.enroll_totp().await;
    let news = json!({ "title": "Hi", "markdown": "x", "realm": null, "pinned": false, "published": false });
    assert_eq!(
        sue.post("/admin/news", news.clone()).await.0,
        StatusCode::CREATED
    );
    let (s, _) = root
        .send(Method::PUT, "/admin/roles/event", Some(json!({ "name": "Event team", "rank": 200, "permissions": [], "reason": "season over" })), &[("x-csrf-token", &csrf)])
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        sue.post("/admin/news", news).await.1["code"],
        "missing_permission"
    );

    let del = |id: &str| {
        (
            format!("/admin/roles/{id}"),
            Some(json!({ "reason": "cleanup" })),
        )
    };
    let (url, body) = del("event");
    assert_eq!(
        root.send(Method::DELETE, &url, body, &[("x-csrf-token", &csrf)])
            .await
            .1["code"],
        "role_in_use"
    );
    let (url, body) = del("gm");
    assert_eq!(
        root.send(Method::DELETE, &url, body, &[("x-csrf-token", &csrf)])
            .await
            .1["code"],
        "role_builtin"
    );
    give(&mut root, &csrf, &sue_id, &[]).await;
    let (url, body) = del("event");
    assert_eq!(
        root.send(Method::DELETE, &url, body, &[("x-csrf-token", &csrf)])
            .await
            .0,
        StatusCode::NO_CONTENT
    );

    let (_, list) = root.get("/admin/roles").await;
    let ids: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["admin", "lead", "gm", "helper", "support"], "by rank");
    let lead = &list.as_array().unwrap()[1];
    assert_eq!(
        (lead["members"].as_i64(), lead["builtin"].as_bool()),
        (Some(1), Some(false))
    );
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action LIKE 'admin.role\\_%' ORDER BY id",
    )
    .fetch_all(&env.pg)
    .await
    .unwrap();
    assert_eq!(
        actions,
        [
            "admin.role_created",
            "admin.role_created",
            "admin.role_created",
            "admin.role_changed",
            "admin.role_deleted"
        ]
    );
    env.drop().await;
}

#[tokio::test]
async fn pages_and_downloads() {
    let Some(env) = Env::new().await else { return };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut sue = env
        .signup("s@cp.test", "Sue", "sue password 12", true)
        .await;
    let sue_id = account_id(&env, "s@cp.test").await;
    root.send(
        Method::PUT,
        &format!("/admin/accounts/{sue_id}/roles"),
        Some(json!({ "roles": ["support"], "reason": "helps players" })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    sue.enroll_totp().await;
    let page = |title: &str, published: bool| json!({ "title": title, "markdown": "## Rule 1\n\nNo botting. <script>x</script>", "published": published, "in_nav": true, "sort": 1 });
    let put = |c: &mut Client, url: String, body: Value| {
        let t = c.csrf.clone().unwrap();
        let mut c2 = Client {
            app: c.app.clone(),
            cookie: c.cookie.clone(),
            csrf: c.csrf.clone(),
            ip: c.ip.clone(),
            origin: c.origin.clone(),
            cookie_name: c.cookie_name.clone(),
        };
        async move {
            c2.send(Method::PUT, &url, Some(body), &[("x-csrf-token", &t)])
                .await
        }
    };

    let (s, b) = put(&mut sue, "/admin/pages/rules".into(), page("Rules", true)).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("missing_permission"))
    );
    assert_eq!(
        put(&mut root, "/admin/pages/rules".into(), page("Rules", true))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        put(
            &mut root,
            "/admin/pages/staff-notes".into(),
            page("Notes", false)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        put(&mut root, "/admin/pages/Rules!".into(), page("x", true))
            .await
            .1["code"],
        "slug_invalid"
    );

    let mut guest = env.client();
    let (_, list) = guest.get("/pages").await;
    assert_eq!(
        list,
        json!([{ "slug": "rules", "title": "Rules", "in_nav": true }])
    );
    let (_, p) = guest.get("/pages/rules").await;
    let html = p["html"].as_str().unwrap();
    assert!(
        html.contains("<h2>Rule 1</h2>") && !html.contains("<script"),
        "{html}"
    );
    assert_eq!(
        guest.get("/pages/staff-notes").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        root.get("/admin/pages").await.1.as_array().unwrap().len(),
        2
    );

    let dl = |url: &str, sha: Option<&str>| json!({ "title": "Full client", "url": url, "version": "2026-11", "size_bytes": 3_221_225_472_i64, "sha256": sha, "note": "" });
    for (body, code) in [
        (dl("javascript:alert(1)", None), "url_invalid"),
        (dl("//evil.test/x.zip", None), "url_invalid"),
        (dl("https://cdn.test/a b.zip", None), "url_invalid"),
        (
            dl("https://cdn.test/client.zip", Some("abc")),
            "sha256_invalid",
        ),
    ] {
        assert_eq!(root.post("/admin/downloads", body).await.1["code"], code);
    }
    let sha = "AB".repeat(32);
    let (s, b) = root
        .post(
            "/admin/downloads",
            dl("https://cdn.test/client.zip", Some(&sha)),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let id = b["id"].as_i64().unwrap();
    let (_, list) = guest.get("/downloads").await;
    assert_eq!(list[0]["sha256"], "ab".repeat(32), "stored lower-case");
    assert_eq!(list[0]["size_bytes"], 3_221_225_472_i64);
    assert_eq!(
        put(
            &mut root,
            format!("/admin/downloads/{id}"),
            dl("/files/patcher.exe", None)
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        guest.get("/downloads").await.1[0]["url"],
        "/files/patcher.exe"
    );
    let (s, _) = root
        .send(
            Method::DELETE,
            &format!("/admin/downloads/{id}"),
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(guest.get("/downloads").await.1, json!([]));
    let (s, _) = root
        .send(
            Method::DELETE,
            "/admin/pages/staff-notes",
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action LIKE 'content.%' ORDER BY id",
    )
    .fetch_all(&env.pg)
    .await
    .unwrap();
    assert_eq!(
        actions,
        [
            "content.page_created",
            "content.page_created",
            "content.download_created",
            "content.download_saved",
            "content.download_deleted",
            "content.page_deleted"
        ]
    );
    env.drop().await;
}

#[tokio::test]
async fn landing_page_settings_rates_and_banner() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        &format!("data_dir = \"{data}\""),
        &format!("data = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut guest = env.client();

    // Rates come from the realm's own conf files (xAthena HR: conf/import/rates_conf.txt).
    let (_, site) = guest.get("/site").await;
    assert_eq!(site["name"], "");
    let hr = &site["realms"][0];
    let conf = midgard_yaml::RealmSettings::read(std::path::Path::new(&rathena)).rates;
    assert_eq!(hr["rates"]["base_exp"], conf.base_exp);
    assert_eq!(hr["rates"]["drop_card"], conf.drop_card);

    let body = |url: &str| {
        json!({ "name": "Example RO", "tagline": "High rate, no pay to win", "about": "**Since 2026** <script>x</script>",
                "links": [{ "label": "Discord", "url": url }], "highlights": [{ "title": "Custom WoE", "text": "Every Saturday." }] })
    };
    let (_, b) = root
        .send(
            Method::PUT,
            "/admin/site",
            Some(body("javascript:alert(1)")),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(b["code"], "site_link_invalid");
    let (s, _) = root
        .send(
            Method::PUT,
            "/admin/site",
            Some(body("https://discord.gg/example")),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, site) = guest.get("/site").await;
    assert_eq!(
        (site["name"].as_str(), site["links"][0]["url"].as_str()),
        (Some("Example RO"), Some("https://discord.gg/example"))
    );
    let about = site["about_html"].as_str().unwrap();
    assert!(
        about.contains("<strong>Since 2026</strong>") && !about.contains("<script"),
        "{about}"
    );

    let upload = |bytes: Vec<u8>, ctype: &str| {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/admin/site/hero")
            .header(
                header::COOKIE,
                format!("midgard_session={}", root.cookie.clone().unwrap()),
            )
            .header("x-csrf-token", &csrf)
            .header("origin", "http://cp.test")
            .header(header::CONTENT_TYPE, ctype)
            .body(Body::from(bytes))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            root.ip.parse().unwrap(),
            40000,
        )));
        env.app.clone().oneshot(req)
    };
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        1600,
        600,
        image::Rgb([180, 40, 20]),
    ))
    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
    .unwrap();
    assert_eq!(
        upload(vec![0; 9 * 1024 * 1024], "image/png")
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        upload(b"<svg onload=alert(1)/>".to_vec(), "image/svg+xml")
            .await
            .unwrap()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let res = upload(png.clone(), "image/png").await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let b: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let url = b["hero_url"].as_str().unwrap().to_string();
    let get = |u: &str| {
        env.app
            .clone()
            .oneshot(Request::builder().uri(u).body(Body::empty()).unwrap())
    };
    let res = get(&url).await.unwrap();
    assert_eq!(
        (
            res.status(),
            res.headers()[header::CONTENT_TYPE].to_str().unwrap()
        ),
        (StatusCode::OK, "image/jpeg")
    );
    assert_eq!(
        get("/media/site/..%2F..%2Fsecret").await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    // An animated banner put into the folder by hand is served as WebP; other names stay unknown.
    let site_dir = dir.path().join("assets").join("site");
    std::fs::write(site_dir.join("hero-9.webp"), b"RIFF0000WEBP").unwrap();
    let res = get("/media/site/hero-9.webp").await.unwrap();
    assert_eq!(
        (
            res.status(),
            res.headers()[header::CONTENT_TYPE].to_str().unwrap()
        ),
        (StatusCode::OK, "image/webp")
    );
    assert_eq!(
        get("/media/site/hero-x.webp").await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    std::fs::remove_file(site_dir.join("hero-9.webp")).unwrap();
    assert_eq!(guest.get("/site").await.1["hero_url"], url.as_str());

    // A new upload replaces the old file.
    let res = upload(png, "image/png").await.unwrap();
    let b: Value =
        serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_ne!(b["hero_url"], url.as_str());
    assert_eq!(get(&url).await.unwrap().status(), StatusCode::NOT_FOUND);
    let (s, _) = root
        .send(
            Method::DELETE,
            "/admin/site/hero",
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(guest.get("/site").await.1["hero_url"].is_null());
    assert_eq!(
        std::fs::read_dir(dir.path().join("assets/site"))
            .unwrap()
            .count(),
        0
    );
    env.drop().await;
}

#[tokio::test]
async fn guild_emblems_from_the_realm_database() {
    use std::io::Write;
    let Some(env) = Env::new().await else { return };
    let mut bmp = Vec::new();
    let mut img = image::RgbImage::from_pixel(24, 24, image::Rgb([255, 0, 255]));
    img.put_pixel(12, 12, image::Rgb([10, 200, 30]));
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
        .unwrap();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&bmp).unwrap();
    let data = z.finish().unwrap();
    // As int_guild.cpp writes it: hex text in `emblem_data`, the byte count in `emblem_len`.
    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO `guild` (`guild_id`, `name`, `char_id`, `master`, `emblem_len`, `emblem_id`, `emblem_data`) VALUES \
         (7, 'Emblem', 1, 'M', {}, 3, '{hex}'), (8, 'Plain', 1, 'M', 0, 0, NULL)",
        data.len()
    )))
    .execute(&env.my)
    .await
    .unwrap();
    let get = |u: &str| {
        env.app
            .clone()
            .oneshot(Request::builder().uri(u).body(Body::empty()).unwrap())
    };

    let res = get("/media/emblem/hr/7.webp?v=3").await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let png = image::load_from_memory(&bytes).unwrap().to_rgba8();
    assert_eq!((png.get_pixel(0, 0)[3], png.get_pixel(12, 12)[1]), (0, 200));
    assert_eq!(
        get("/media/emblem/hr/7.webp?v=2").await.unwrap().headers()[header::CACHE_CONTROL],
        "public, max-age=300",
        "old version"
    );
    for (url, why) in [
        ("/media/emblem/hr/8.webp", "no emblem"),
        ("/media/emblem/hr/9.webp", "no guild"),
        ("/media/emblem/xx/7.webp", "no realm"),
        ("/media/emblem/hr/7.png", "not webp"),
    ] {
        assert_eq!(
            get(url).await.unwrap().status(),
            StatusCode::NOT_FOUND,
            "{why}"
        );
    }
    env.drop().await;
}

#[tokio::test]
async fn public_profiles_are_opt_in_and_end_with_the_link() {
    let Some(env) = Env::new().await else { return };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES (2000001, 'annagame', '{md5}', 'F', 'a@b.c');
         INSERT INTO `guild` (`guild_id`, `name`, `char_id`, `master`, `emblem_len`, `emblem_id`) VALUES (5, 'Valkyries', 150001, 'Anna', 0, 0);
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`, `class`, `base_level`, `job_level`, `guild_id`) VALUES
           (150001, 2000001, 0, 'Anna', 4054, 175, 50, 5),
           (150002, 2000001, 1, 'AnnaAlt', 7, 99, 50, 0);
         INSERT INTO `inventory` (`char_id`, `nameid`, `amount`, `equip`, `refine`, `card0`) VALUES (150001, 1201, 1, 34, 7, 4001);"
    )))
    .execute(&env.my)
    .await
    .unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let (s, b) = anna
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "annagame", "password": "gamepass1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    let mut guest = env.client();
    let put = |c: &mut Client, body: Value| {
        let t = c.csrf.clone().unwrap();
        let mut c2 = Client {
            app: c.app.clone(),
            cookie: c.cookie.clone(),
            csrf: c.csrf.clone(),
            ip: c.ip.clone(),
            origin: c.origin.clone(),
            cookie_name: c.cookie_name.clone(),
        };
        async move {
            c2.send(
                Method::PUT,
                "/me/realms/hr/characters/150001/privacy",
                Some(body),
                &[("x-csrf-token", &t)],
            )
            .await
        }
    };

    // Private by default; a private profile and a missing name answer the same.
    assert_eq!(
        anna.get("/me/realms/hr/characters/150001/privacy").await.1,
        json!({ "public": false, "show_equipment": false })
    );
    let (s1, b1) = guest.get("/realms/hr/profiles/Anna").await;
    let (s2, b2) = guest.get("/realms/hr/profiles/Nobody").await;
    assert_eq!((s1, &b1["code"]), (s2, &b2["code"]));
    assert_eq!(s1, StatusCode::NOT_FOUND);
    assert_eq!(
        put(&mut bob, json!({ "public": true, "show_equipment": true }))
            .await
            .0,
        StatusCode::NOT_FOUND,
        "not his"
    );

    assert_eq!(
        put(
            &mut anna,
            json!({ "public": true, "show_equipment": false })
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (s, p) = guest.get("/realms/hr/profiles/Anna").await;
    assert_eq!(s, StatusCode::OK, "{p}");
    assert_eq!(
        (
            p["class_name"].as_str(),
            p["guild"]["name"].as_str(),
            p["guild"]["id"].as_u64()
        ),
        (Some("Rune Knight"), Some("Valkyries"), Some(5))
    );
    assert!(p["equipment"].is_null(), "equipment hidden");
    put(&mut anna, json!({ "public": true, "show_equipment": true })).await;
    let p = guest.get("/realms/hr/profiles/Anna").await.1;
    assert_eq!(
        (
            p["equipment"][0]["item_id"].as_u64(),
            p["equipment"][0]["refine"].as_u64()
        ),
        (Some(1201), Some(7))
    );

    let (_, r) = guest.get("/realms/hr/rankings/base").await;
    let flag = |name: &str| {
        r["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == name)
            .unwrap()["profile"]
            .as_bool()
    };
    assert_eq!((flag("Anna"), flag("AnnaAlt")), (Some(true), Some(false)));

    // Unlinking the game account ends the profile (a new owner would start private).
    sqlx::query("DELETE FROM game_account_link WHERE game_account_id = 2000001")
        .execute(&env.pg)
        .await
        .unwrap();
    assert_eq!(
        guest.get("/realms/hr/profiles/Anna").await.0,
        StatusCode::NOT_FOUND
    );
    env.drop().await;
}

#[tokio::test]
async fn item_and_monster_database_with_server_rates() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    // A client description, as `midgardcp assets import` writes it.
    std::fs::create_dir_all(dir.path().join("assets")).unwrap();
    std::fs::write(
        dir.path().join("assets/item-text.json"),
        r#"{"909":{"name":"Jellopy","description":["A small ^0000FFcrystal^000000."],"slots":0}}"#,
    )
    .unwrap();
    let Some(env) = Env::with_toml(
        &format!("data_dir = \"{data}\""),
        &format!("data = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    let realm = "hr";
    let mut c = env.client();
    let root = std::path::Path::new(&rathena);
    let mode = midgard_yaml::detect_mode(root).unwrap_or(midgard_core::GameMode::Renewal);
    let truth = midgard_yaml::catalog::GameData::load(root, mode).unwrap();

    let (s, page) = c.get(&format!("/realms/{realm}/items?q=jellopy")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(page["entries"][0]["id"], 909, "exact name first");
    let (_, all) = c
        .get(&format!("/realms/{realm}/items?limit=100&offset=0"))
        .await;
    assert_eq!(all["total"], truth.items.items.len());
    assert_eq!(all["entries"].as_array().unwrap().len(), 100);
    let (_, cards) = c
        .get(&format!("/realms/{realm}/items?type=card&limit=5"))
        .await;
    assert!(
        cards["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["type"] == "Card")
    );

    let (_, jellopy) = c.get(&format!("/realms/{realm}/items/909")).await;
    assert_eq!(jellopy["description"][0], "A small ^0000FFcrystal^000000.");
    let by = jellopy["dropped_by"].as_array().unwrap();
    assert_eq!(by.len(), truth.dropped_by(909).len());
    // The same rate the map server uses (the drop oracle checks the engine against it), shown at most 100 %.
    let poring = by.iter().find(|m| m["mob_id"] == 1002).unwrap();
    let want = truth
        .mob_drops(1002)
        .unwrap()
        .drops
        .iter()
        .find(|x| x.item_id == 909)
        .unwrap()
        .rate
        .min(10_000);
    assert_eq!(poring["rate"], want);

    // Spawns from the NPC scripts: Baphomet (MVP) in the Prontera maze, Porings on prt_fild08.
    let (_, baph) = c.get(&format!("/realms/{realm}/monsters/1039")).await;
    let spawn = baph["spawns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["map"] == "prt_maze03")
        .unwrap()
        .clone();
    assert_eq!(spawn["amount"], 1);
    assert!(
        spawn["delay_ms"].as_u64().unwrap() >= 60 * 60 * 1000,
        "{spawn}"
    );
    let (_, maze) = c.get(&format!("/realms/{realm}/maps/prt_maze03")).await;
    assert_eq!(
        (
            maze["spawns"][0]["mob_id"].clone(),
            maze["spawns"][0]["mvp"].clone()
        ),
        (json!(1039), json!(true)),
        "MVP first"
    );
    let (_, maps) = c
        .get(&format!(
            "/realms/{realm}/maps?q=prt_fild&monsters=true&limit=100"
        ))
        .await;
    assert!(
        maps["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"] == "prt_fild08" && m["monsters"].as_u64().unwrap() > 0)
    );
    for bad in ["../etc", "PRT_FILD08", "no_such_map"] {
        assert_eq!(
            c.get(&format!("/realms/{realm}/maps/{bad}")).await.0,
            StatusCode::NOT_FOUND,
            "{bad}"
        );
    }

    // Old Blue Box: one random potion etc. from IG_BLUEBOX; Red Potion lists the boxes it can come from.
    let (_, bluebox) = c.get(&format!("/realms/{realm}/items/603")).await;
    let group = &bluebox["contents"][0];
    assert_eq!(group["group"], "BLUEBOX");
    let entries = group["subgroups"][0]["entries"].as_array().unwrap();
    let sum: f64 = entries.iter().map(|e| e["chance"].as_f64().unwrap()).sum();
    assert!(
        (sum - 1.0).abs() < 1e-5,
        "chances of one sub group add up to 100 % ({sum})"
    );
    let (_, potion) = c.get(&format!("/realms/{realm}/items/501")).await;
    assert!(
        potion["found_in"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["item_id"] == 603),
        "{}",
        potion["found_in"]
    );

    let (_, mvps) = c
        .get(&format!("/realms/{realm}/monsters?mvp=true&limit=100"))
        .await;
    assert!(mvps["total"].as_u64().unwrap() > 0);
    assert!(
        mvps["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["mvp"] == true)
    );
    let (_, poring) = c.get(&format!("/realms/{realm}/monsters/1002")).await;
    assert_eq!(poring["name"], "Poring");
    assert_eq!(
        poring["base_exp"],
        truth.mob_exp(truth.mobs.get(1002).unwrap())[0]
    );
    assert!(
        poring["drops"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["item_id"] == 909)
    );

    for (path, want) in [
        (
            format!("/realms/{realm}/items?type=Sword"),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            format!("/realms/{realm}/monsters?element=Lava"),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            format!("/realms/{realm}/items?q={}", "x".repeat(101)),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            format!("/realms/{realm}/items/4294967295"),
            StatusCode::NOT_FOUND,
        ),
        ("/realms/nope/items".to_string(), StatusCode::NOT_FOUND),
    ] {
        assert_eq!(c.get(&path).await.0, want, "{path}");
    }
    env.drop().await;
}

#[tokio::test]
async fn mcp_tools_answer_like_the_api_and_guard_writes() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        &format!("data_dir = \"{data}\""),
        &format!("data = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    let st = env.state.clone();
    let rpc = |method: &str, params: Value| json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    let call =
        |name: &str, args: Value| rpc("tools/call", json!({ "name": name, "arguments": args }));

    let init = crate::mcp::handle(
        &st,
        &rpc("initialize", json!({ "protocolVersion": "2025-06-18" })),
        false,
    )
    .await
    .unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert!(
        crate::mcp::handle(
            &st,
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            false
        )
        .await
        .is_none()
    );
    let names = |r: Value| -> Vec<String> {
        r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    };
    let read_only = names(
        crate::mcp::handle(&st, &rpc("tools/list", json!({})), false)
            .await
            .unwrap(),
    );
    assert!(
        read_only.contains(&"cp_item".to_string())
            && !read_only.contains(&"cp_game_ban".to_string())
    );
    let all = names(
        crate::mcp::handle(&st, &rpc("tools/list", json!({})), true)
            .await
            .unwrap(),
    );
    assert!(all.contains(&"cp_game_ban".to_string()));

    // Same answer as the web API.
    let tool = |r: Value| r["result"].clone();
    let item = tool(
        crate::mcp::handle(
            &st,
            &call("cp_item", json!({ "realm": "hr", "id": 909 })),
            false,
        )
        .await
        .unwrap(),
    );
    assert_eq!(item["isError"], false);
    let (_, api_item) = env.client().get("/realms/hr/items/909").await;
    assert_eq!(item["structuredContent"], api_item);
    let bad = tool(
        crate::mcp::handle(
            &st,
            &call("cp_items", json!({ "realm": "hr", "type": "Sword" })),
            false,
        )
        .await
        .unwrap(),
    );
    assert_eq!(
        (bad["isError"].clone(), bad["content"][0]["text"].clone()),
        (json!(true), json!("type_invalid"))
    );
    let missing = tool(
        crate::mcp::handle(&st, &call("cp_monster", json!({ "realm": "hr" })), false)
            .await
            .unwrap(),
    );
    assert_eq!(missing["content"][0]["text"], "missing argument id");
    let online = tool(
        crate::mcp::handle(&st, &call("cp_online", json!({ "realm": "hr" })), false)
            .await
            .unwrap(),
    );
    assert_eq!(online["structuredContent"]["total"], 0);

    // Writes: hidden without --allow-write, need confirm, refuse GMs, are audited.
    sqlx::query("INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES (2000100, 'mcpuser', 'x', 'M', 'a@b.c', 0), (2000101, 'mcpgm', 'x', 'M', 'a@b.c', 99)")
        .execute(&env.my)
        .await
        .unwrap();
    let ban = |id: u32, confirm: bool| {
        call(
            "cp_game_ban",
            json!({ "realm": "hr", "account_id": id, "reason": "botting", "days": 3, "confirm": confirm }),
        )
    };
    let hidden = crate::mcp::handle(&st, &ban(2000100, true), false)
        .await
        .unwrap();
    assert_eq!(hidden["error"]["code"], -32602);
    let unconfirmed = tool(
        crate::mcp::handle(&st, &ban(2000100, false), true)
            .await
            .unwrap(),
    );
    assert_eq!(unconfirmed["content"][0]["text"], "confirm must be true");
    let gm = tool(
        crate::mcp::handle(&st, &ban(2000101, true), true)
            .await
            .unwrap(),
    );
    assert_eq!(gm["isError"], true);
    let done = tool(
        crate::mcp::handle(&st, &ban(2000100, true), true)
            .await
            .unwrap(),
    );
    assert_eq!(done["structuredContent"]["banned"], true, "{done}");
    let until: u32 =
        sqlx::query_scalar("SELECT `unban_time` FROM `login` WHERE `account_id` = 2000100")
            .fetch_one(&env.my)
            .await
            .unwrap();
    assert!(i64::from(until) > time::OffsetDateTime::now_utc().unix_timestamp() + 2 * 86_400);
    let audit = tool(
        crate::mcp::handle(&st, &call("cp_audit", json!({ "limit": 5 })), false)
            .await
            .unwrap(),
    );
    let entry = &audit["structuredContent"][0];
    assert_eq!(
        (
            entry["action"].clone(),
            entry["target"].clone(),
            entry["details"]["via"].clone()
        ),
        (json!("admin.game_banned"), json!("2000100"), json!("mcp"))
    );
    let unban = call(
        "cp_game_unban",
        json!({ "realm": "hr", "account_id": 2000100, "reason": "appeal accepted", "confirm": true }),
    );
    assert_eq!(
        tool(crate::mcp::handle(&st, &unban, true).await.unwrap())["isError"],
        false
    );
    let until: u32 =
        sqlx::query_scalar("SELECT `unban_time` FROM `login` WHERE `account_id` = 2000100")
            .fetch_one(&env.my)
            .await
            .unwrap();
    assert_eq!(until, 0);
    env.drop().await;
}

#[tokio::test]
async fn market_lists_open_shops_with_item_names() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        &format!("data_dir = \"{data}\""),
        &format!("data = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    // Shop 1 sells Jellopy (cheap, many), a Knife forged by someone (card0 = 0xFF: no cards) and a sold-out Red
    // Potion; shop 2 sells a Knife with a Poring Card; store 3 buys Jellopy.
    sqlx::raw_sql(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES (2000001, 'v', 'x', 'F', 'a@b.c');
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`, `class`) VALUES (150001, 2000001, 0, 'Seller', 5), (150002, 2000001, 1, 'Buyer', 5);
         INSERT INTO `cart_inventory` (`id`, `char_id`, `nameid`, `amount`, `identify`, `refine`, `card0`, `card1`) VALUES
           (1, 150001, 909, 500, 1, 0, 0, 0), (2, 150001, 1201, 1, 1, 0, 255, 150001), (3, 150001, 501, 0, 1, 0, 0, 0),
           (4, 150002, 1201, 1, 1, 7, 4001, 0);
         INSERT INTO `vendings` (`id`, `account_id`, `char_id`, `sex`, `map`, `x`, `y`, `title`, `autotrade`) VALUES
           (1, 2000001, 150001, 'F', 'prontera', 150, 180, 'Cheap loot', 1), (2, 2000001, 150002, 'F', 'payon', 10, 20, 'Weapons', 0);
         INSERT INTO `vending_items` (`vending_id`, `index`, `cartinventory_id`, `amount`, `price`) VALUES
           (1, 0, 1, 500, 12), (1, 1, 2, 1, 5000), (1, 2, 3, 0, 1), (2, 0, 4, 1, 900000);
         INSERT INTO `buyingstores` (`id`, `account_id`, `char_id`, `sex`, `map`, `x`, `y`, `title`, `limit`, `autotrade`) VALUES
           (3, 2000001, 150002, 'F', 'prontera', 151, 180, 'Buying jellopy', 100000, 1);
         INSERT INTO `buyingstore_items` (`buyingstore_id`, `index`, `item_id`, `amount`, `price`) VALUES (3, 0, 909, 1000, 8);",
    )
    .execute(&env.my)
    .await
    .unwrap();
    let mut c = env.client();

    let (s, sell) = c.get("/realms/hr/market").await;
    assert_eq!(s, StatusCode::OK, "{sell}");
    assert_eq!(
        (sell["total"].clone(), sell["shops"].clone()),
        (json!(3), json!(2)),
        "sold out left out"
    );
    let prices: Vec<u64> = sell["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["price"].as_u64().unwrap())
        .collect();
    assert_eq!(prices, [12, 5000, 900000], "cheapest first");
    assert_eq!(sell["entries"][0]["name"], "Jellopy");
    assert_eq!(
        sell["entries"][1]["cards"],
        json!([]),
        "a forged item has no cards"
    );
    assert_eq!(sell["entries"][2]["cards"][0]["name"], "Poring Card");
    assert_eq!(sell["entries"][2]["refine"], 7);

    let (_, knives) = c.get("/realms/hr/market?q=knife").await;
    assert_eq!(knives["total"], 2, "search by item name");
    let (_, buy) = c.get("/realms/hr/market?side=buy").await;
    assert_eq!(
        (
            buy["total"].clone(),
            buy["entries"][0]["owner"].clone(),
            buy["entries"][0]["price"].clone()
        ),
        (json!(1), json!("Buyer"), json!(8))
    );
    assert_eq!(
        c.get("/realms/hr/market?side=steal").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    env.drop().await;
}

#[tokio::test]
async fn staff_log_viewer_pages_filters_and_guards_the_chat_log() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::new().await else {
        return;
    };
    // rAthena's real log schema in the realm database (no log_url: the main pool is used).
    let logs_sql = std::fs::read_to_string(format!("{rathena}/sql-files/logs.sql")).unwrap();
    sqlx::raw_sql(AssertSqlSafe(logs_sql))
        .execute(&env.my)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES (2000001, 'p1', 'x', 'M', 'a@b.c');
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`) VALUES (150001, 2000001, 0, 'Looter');
         INSERT INTO `picklog` (`time`, `char_id`, `type`, `nameid`, `amount`, `refine`, `card0`, `map`) VALUES
           ('2026-11-26 10:00:00', 150001, 'M', 909, 1, 0, 0, 'prt_fild08'),
           ('2026-11-26 10:01:00', 150002, 'P', 501, -3, 0, 0, 'prontera'),
           ('2026-11-26 10:02:00', 150001, 'T', 1201, -1, 7, 4001, 'prontera');
         INSERT INTO `chatlog` (`time`, `type`, `src_charid`, `src_accountid`, `src_map`, `dst_charname`, `message`) VALUES
           ('2026-11-26 10:03:00', 'W', 150001, 2000001, 'prontera', 'Friend', 'secret');
         INSERT INTO `loginlog` (`time`, `ip`, `user`, `rcode`, `log`) VALUES
           ('2026-11-26 09:00:00', '203.0.113.7', 'p1', 100, 'login ok'), ('2026-11-26 09:05:00', '198.51.100.1', 'other', 1, 'bad pass');",
    )
    .execute(&env.my)
    .await
    .unwrap();
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;

    let (s, p) = root.get("/admin/realms/hr/logs/pick?limit=2").await;
    assert_eq!(s, StatusCode::OK, "{p}");
    let e = p["entries"].as_array().unwrap();
    assert_eq!(
        (e.len(), e[0]["item_id"].clone(), e[0]["refine"].clone()),
        (2, json!(1201), json!(7)),
        "newest first"
    );
    assert_eq!(
        (
            e[0]["char_name"].clone(),
            e[0]["cards"].clone(),
            e[0]["time"].clone()
        ),
        (
            json!("Looter"),
            json!([{ "item_id": 4001, "name": null }]),
            json!("2026-11-26T10:02:00")
        )
    );
    let next = p["next"].as_str().unwrap().to_string();
    let (_, older) = root
        .get(&format!("/admin/realms/hr/logs/pick?limit=2&cursor={next}"))
        .await;
    assert_eq!(
        (
            older["entries"][0]["item_id"].clone(),
            older["next"].clone()
        ),
        (json!(909), Value::Null),
        "last page"
    );
    let (_, mine) = root.get("/admin/realms/hr/logs/pick?char_id=150001").await;
    assert_eq!(mine["entries"].as_array().unwrap().len(), 2);
    let (_, login) = root.get("/admin/realms/hr/logs/login?user=p1").await;
    assert_eq!(
        (
            login["entries"][0]["ip"].clone(),
            login["entries"][0]["result"].clone()
        ),
        (json!("203.0.113.7"), json!(100))
    );

    // Chat: readable by the administrator, and each look is in the audit log.
    let (_, chat) = root.get("/admin/realms/hr/logs/chat?char_id=150001").await;
    assert_eq!(chat["entries"][0]["text"], "Friend\tsecret");
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'admin.chat_log_viewed' AND target = '150001'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert_eq!(seen, 1);

    // A game master reads the logs but not the chat log.
    let mut gm = env
        .signup("g@cp.test", "Gina", "gina password 1", true)
        .await;
    let gm_id = account_id(&env, "g@cp.test").await;
    let csrf = root.csrf.clone().unwrap();
    let (s, _) = root
        .send(
            Method::PUT,
            &format!("/admin/accounts/{gm_id}/roles"),
            Some(json!({ "roles": ["gm"], "reason": "new GM" })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    gm.enroll_totp().await;
    assert_eq!(gm.get("/admin/realms/hr/logs/zeny").await.0, StatusCode::OK);
    assert_eq!(
        gm.get("/admin/realms/hr/logs/chat").await.0,
        StatusCode::FORBIDDEN
    );

    sqlx::query("DROP TABLE `feedinglog`")
        .execute(&env.my)
        .await
        .unwrap();
    assert_eq!(
        root.get("/admin/realms/hr/logs/feeding").await.0,
        StatusCode::CONFLICT,
        "table missing"
    );
    assert_eq!(
        root.get("/admin/realms/hr/logs/storage").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        root.get(&format!(
            "/admin/realms/hr/logs/pick?map={}",
            "x".repeat(12)
        ))
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    env.drop().await;
}

/// `rathena` as a server that loads Euphy's WoE controller (`npc/custom/woe_controller.txt`, shipped with rAthena but
/// not loaded by default): links to everything, only `npc/scripts_custom.conf` is a copy with the controller added.
#[cfg(unix)]
fn with_woe_controller(rathena: &std::path::Path) -> tempfile::TempDir {
    use std::os::unix::fs::symlink;
    let tree = tempfile::tempdir().unwrap();
    for e in std::fs::read_dir(rathena).unwrap().flatten() {
        if e.file_name() != "npc" {
            symlink(e.path(), tree.path().join(e.file_name())).unwrap();
        }
    }
    let npc = tree.path().join("npc");
    std::fs::create_dir(&npc).unwrap();
    for e in std::fs::read_dir(rathena.join("npc")).unwrap().flatten() {
        if e.file_name() != "scripts_custom.conf" {
            symlink(e.path(), npc.join(e.file_name())).unwrap();
        }
    }
    let custom =
        std::fs::read_to_string(rathena.join("npc/scripts_custom.conf")).unwrap_or_default();
    let line = "npc: npc/custom/woe_controller.txt";
    let custom = if custom.lines().any(|l| l.trim() == line) {
        custom
    } else {
        format!("{custom}\n{line}\n")
    };
    std::fs::write(npc.join("scripts_custom.conf"), custom).unwrap();
    tree
}

#[cfg(unix)]
#[tokio::test]
async fn woe_schedule_from_the_controller_in_real_time() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let tree = with_woe_controller(std::path::Path::new(&rathena));
    let game = tree.path().display().to_string().replace('\\', "/");
    let Some(env) = Env::with_toml(
        &format!("data_dir = \"{data}\""),
        &format!("timezone = \"Europe/Berlin\"\ndata = {{ source = \"dir\", path = \"{game}\" }}"),
    )
    .await
    else {
        return;
    };
    // Bits 0 and 1 are the controller's first two castles (Prontera: Kriemhild, Swanhild).
    // Index 0 (Sunday = 0) is missing like on a real server: rAthena does not store integers that are 0.
    sqlx::raw_sql(
        "INSERT INTO `mapreg` (`varname`, `index`, `value`) VALUES
           ('$WOE_CONTROL', 1, '19'), ('$WOE_CONTROL', 2, '20'), ('$WOE_CONTROL', 3, '3'),
           ('$WOE_CONTROL', 4, '6'), ('$WOE_CONTROL', 5, '21'), ('$WOE_CONTROL', 6, '23'), ('$WOE_CONTROL', 7, '1');",
    )
    .execute(&env.my)
    .await
    .unwrap();
    let (s, page) = env.client().get("/realms/hr/castles").await;
    assert_eq!(s, StatusCode::OK, "{page}");
    let woe = &page["woe"];
    assert_eq!(woe["timezone"], "Europe/Berlin");
    let sessions = woe["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2);
    let sunday = sessions.iter().find(|s| s["day"] == 0).unwrap();
    let root = tree.path();
    let castles =
        midgard_yaml::load_castles(root, midgard_yaml::detect_mode(root).unwrap()).unwrap();
    let id = |map: &str| castles.iter().find(|c| c.map == map).unwrap().id;
    assert_eq!(
        sunday["castle_ids"],
        json!([id("prtg_cas01"), id("prtg_cas02")])
    );
    // 19:00 Berlin is 18:00 or 17:00 UTC depending on daylight saving.
    let start = sunday["next_start"].as_str().unwrap();
    assert!(
        start.ends_with("T18:00:00Z") || start.ends_with("T17:00:00Z"),
        "{start}"
    );
    assert!(
        sessions[0]["next_start"].as_str() <= sessions[1]["next_start"].as_str(),
        "next first"
    );
    env.drop().await;
}

#[tokio::test]
async fn client_asset_zip_upload_imports_in_the_background() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    let Some(env) =
        Env::with_toml(&format!("data_dir = \"{data}\"\nasset_upload_mb = 1"), "").await
    else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut player = env
        .signup("p@cp.test", "Pia", "pia password 12", true)
        .await;

    let mut zip = std::io::Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut zip);
        let opts = zip::write::SimpleFileOptions::default();
        let mut bmp = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            24,
            24,
            image::Rgb([10, 120, 200]),
        ))
        .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
        .unwrap();
        // A Windows ZIP tool: a folder on top and backslashes.
        w.start_file(
            "client-assets\\data\\texture\\유저인터페이스\\item\\빨간포션.bmp",
            opts,
        )
        .unwrap();
        w.write_all(&bmp).unwrap();
        w.start_file("client-assets/iteminfo/01-iteminfo.lua", opts)
            .unwrap();
        w.write_all(b"tbl = { [501] = { identifiedResourceName = \"\xbb\xa1\xb0\xa3\xc6\xf7\xbc\xc7\", identifiedDisplayName = \"Red Potion\" } }").unwrap();
        w.start_file("client-assets/../../escape.lua", opts)
            .unwrap();
        w.write_all(b"no").unwrap();
        w.finish().unwrap();
    }
    let zip = zip.into_inner();

    let ip: std::net::IpAddr = root.ip.parse().unwrap();
    let upload = |cookie: String, bytes: Vec<u8>| {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/admin/assets/import")
            .header(header::COOKIE, format!("midgard_session={cookie}"))
            .header("x-csrf-token", &csrf)
            .header("origin", "http://cp.test")
            .header(header::CONTENT_TYPE, "application/zip")
            .body(Body::from(bytes))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(ip, 40000)));
        env.app.clone().oneshot(req)
    };
    let root_cookie = root.cookie.clone().unwrap();
    assert_eq!(
        upload(player.cookie.clone().unwrap(), zip.clone())
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        upload(root_cookie.clone(), vec![0; 1024 * 1024 + 1])
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(root.get("/admin/assets/import").await.1["state"], "failed");

    // A picture uploaded one by one (custom item) wins over the client's and survives the import.
    let picture = |method: Method, cookie: &str, url: &str, bytes: Vec<u8>| {
        let mut req = Request::builder()
            .method(method)
            .uri(format!("/api/v1/admin/assets/custom/{url}"))
            .header(header::COOKIE, format!("midgard_session={cookie}"))
            .header("x-csrf-token", &csrf)
            .header("origin", "http://cp.test")
            .header(header::CONTENT_TYPE, "image/png")
            .body(Body::from(bytes))
            .unwrap();
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(ip, 40000)));
        env.app.clone().oneshot(req)
    };
    let png = |w: u32, h: u32| {
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([200, 30, 30, 255]),
        ))
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
        out
    };
    let media = |url: &'static str| {
        let app = env.app.clone();
        async move {
            let res = app
                .oneshot(Request::builder().uri(url).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = res.status();
            (status, res.into_body().collect().await.unwrap().to_bytes())
        }
    };
    let player_cookie = player.cookie.clone().unwrap();
    let status =
        |r: Result<axum::response::Response, std::convert::Infallible>| r.unwrap().status();
    assert_eq!(
        status(picture(Method::PUT, &player_cookie, "item/501", png(24, 24)).await),
        StatusCode::FORBIDDEN
    );
    for (url, body, code) in [
        ("item/501", png(65, 24), StatusCode::UNPROCESSABLE_ENTITY),
        (
            "item/501",
            b"<svg onload=alert(1)/>".to_vec(),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        ("map/501", png(24, 24), StatusCode::NOT_FOUND),
        ("item/..", png(24, 24), StatusCode::NOT_FOUND),
        (
            "mob/1",
            vec![0; 3 * 1024 * 1024],
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        assert_eq!(
            status(picture(Method::PUT, &root_cookie, url, body).await),
            code,
            "{url}"
        );
    }
    let before = player.get("/assets").await.1["version"].as_u64().unwrap();
    assert_eq!(
        status(picture(Method::PUT, &root_cookie, "item/501", png(24, 24)).await),
        StatusCode::OK
    );
    let manifest = player.get("/assets").await.1;
    assert!(manifest["version"].as_u64().unwrap() > before, "{manifest}");
    assert_eq!(manifest["custom"], 1);
    assert_eq!(manifest["imported_at"], 0, "an upload is not an import");
    let (_, custom) = media("/media/item/501.webp").await;
    assert_eq!(
        image::load_from_memory(&custom)
            .unwrap()
            .to_rgba8()
            .get_pixel(3, 3),
        &image::Rgba([200, 30, 30, 255])
    );
    let (_, list) = root.get("/admin/assets/custom").await;
    assert_eq!(
        (&list[0]["kind"], &list[0]["id"]),
        (&json!("item"), &json!(501))
    );

    let res = upload(root_cookie.clone(), zip).await.unwrap();
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let mut job = Value::Null;
    for _ in 0..100 {
        job = root.get("/admin/assets/import").await.1;
        if job["state"] != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(
        (&job["unzip"]["extracted"], &job["unzip"]["skipped"]),
        (&json!(2), &json!(1))
    );
    assert_eq!(job["summary"]["icons"], 1);
    assert_eq!(job["by"], "Root");
    let manifest = player.get("/assets").await.1;
    assert_eq!(manifest["item_icons"], 1, "{manifest}");
    let res = env
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/media/item/501.webp")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        media("/media/item/501.webp").await.1,
        custom,
        "the custom picture survived"
    );
    let manifest = player.get("/assets").await.1;
    assert_eq!(manifest["custom"], 1);
    assert!(manifest["imported_at"].as_u64().unwrap() > 0, "{manifest}");
    assert_eq!(
        status(picture(Method::DELETE, &root_cookie, "item/501", vec![]).await),
        StatusCode::NO_CONTENT
    );
    let (code, imported) = media("/media/item/501.webp").await;
    assert_eq!(code, StatusCode::OK);
    assert_ne!(imported, custom, "the client's icon shows again");
    assert_eq!(
        status(picture(Method::DELETE, &root_cookie, "item/501", vec![]).await),
        StatusCode::NOT_FOUND
    );
    assert!(!dir.path().join("escape.lua").exists());
    assert_eq!(
        std::fs::read_dir(dir.path().join("tmp")).unwrap().count(),
        0,
        "the upload and its unpacked files are gone"
    );
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action = 'admin.assets_import'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(n, 1);
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE action IN ('admin.picture_uploaded', 'admin.picture_removed')",
    )
    .fetch_one(&env.pg)
    .await
    .unwrap();
    assert_eq!(n, 2);
    env.drop().await;
}

#[tokio::test]
async fn import_from_the_client_folder_on_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data-dir");
    let client = dir.path().join("client");
    let ui = client.join("data/texture/유저인터페이스/item");
    std::fs::create_dir_all(&ui).unwrap();
    std::fs::create_dir_all(client.join("System")).unwrap();
    // The archive is listed but missing (skipped); the icon is a loose file.
    std::fs::write(client.join("DATA.INI"), b"[Data]\r\n0=data.grf\r\n").unwrap();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        24,
        24,
        image::Rgb([10, 120, 200]),
    ))
    .save_with_format(ui.join("빨간포션.bmp"), image::ImageFormat::Bmp)
    .unwrap();
    let info = client.join("System/iteminfo.lua");
    std::fs::write(&info, b"tbl = { [501] = { identifiedResourceName = \"\xbb\xa1\xb0\xa3\xc6\xf7\xbc\xc7\", identifiedDisplayName = \"Red Potion\" } }").unwrap();
    let path = |p: &std::path::Path| p.display().to_string().replace('\\', "/");
    let Some(env) = Env::with_toml(
        &format!(
            "data_dir = \"{}\"\n[assets]\nclient_dir = \"{}\"",
            path(&data),
            path(&client)
        ),
        "",
    )
    .await
    else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();

    let (_, src) = root.get("/admin/assets/client").await;
    assert_eq!(
        (&src["configured"], &src["archives"], &src["changed"]),
        (&json!(true), &json!(["data.grf"]), &json!(true)),
        "{src}"
    );
    let (s, _) = root
        .send(
            Method::POST,
            "/admin/assets/client/import",
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let mut job = Value::Null;
    for _ in 0..100 {
        job = root.get("/admin/assets/import").await.1;
        if job["state"] != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(job["state"], "done", "{job}");
    assert_eq!(
        (&job["source"], &job["summary"]["icons"]),
        (&json!("client"), &json!(1))
    );
    assert_eq!(
        (
            &job["client"]["archives"],
            &job["client"]["missing_archives"]
        ),
        (&json!([]), &json!(["data.grf"]))
    );
    assert!(data.join("assets/item/501.webp").exists());
    assert!(
        std::fs::read_dir(data.join("tmp"))
            .unwrap()
            .next()
            .is_none(),
        "the exported files are gone"
    );
    assert_eq!(root.get("/admin/assets/client").await.1["changed"], false);

    // A changed itemInfo (as after a client update) shows up as a change.
    std::fs::write(&info, b"tbl = { }  -- updated").unwrap();
    assert_eq!(root.get("/admin/assets/client").await.1["changed"], true);
    env.drop().await;
}

#[tokio::test]
async fn theme_presets_overrides_logo_and_font() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    // An operator's own preset, and a broken one that is skipped.
    std::fs::create_dir_all(dir.path().join("themes")).unwrap();
    let mut own: Value =
        serde_json::from_str(include_str!("../../../../themes/midgard.json")).unwrap();
    own["id"] = json!("my-server");
    own["name"] = json!("My server");
    std::fs::write(dir.path().join("themes/my.json"), own.to_string()).unwrap();
    std::fs::write(dir.path().join("themes/bad.json"), b"{\"id\": \"bad\"}").unwrap();
    let Some(env) = Env::with_toml(&format!("data_dir = \"{data}\""), "").await else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut guest = env.client();

    let css = |etag: Option<String>| {
        let mut req = Request::builder().uri("/theme.css");
        if let Some(e) = etag {
            req = req.header(header::IF_NONE_MATCH, e);
        }
        let app = env.app.clone();
        async move {
            let res = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            let status = res.status();
            let etag = res
                .headers()
                .get(header::ETAG)
                .map(|v| v.to_str().unwrap().to_string());
            let ctype = res
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap().to_string());
            let body = res.into_body().collect().await.unwrap().to_bytes();
            (
                status,
                etag,
                ctype,
                String::from_utf8(body.to_vec()).unwrap(),
            )
        }
    };
    let (s, etag, ctype, body) = css(None).await;
    assert_eq!(
        (s, ctype.as_deref()),
        (StatusCode::OK, Some("text/css; charset=utf-8"))
    );
    assert!(
        body.contains("--accent-primary: oklch(0.80 0.14 75);"),
        "{body}"
    );
    assert_eq!(css(etag.clone()).await.0, StatusCode::NOT_MODIFIED);

    let (_, admin) = root.get("/admin/theme").await;
    let ids: Vec<&str> = admin["presets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["midgard", "ember", "my-server"]);
    assert_eq!(admin["current"]["preset"], "midgard");

    for (body, code) in [
        (json!({ "preset": "nope" }), "theme_preset_unknown"),
        (
            json!({ "preset": "ember", "dark": { "accent-primary": "red;}" } }),
            "theme_color_invalid",
        ),
        (
            json!({ "preset": "ember", "dark": { "nope": "#ffffff" } }),
            "theme_token_unknown",
        ),
        (
            json!({ "preset": "ember", "radius": "9rem" }),
            "theme_radius_invalid",
        ),
        (
            json!({ "preset": "ember", "font_body": "comic" }),
            "theme_font_unknown",
        ),
    ] {
        assert_eq!(
            root.send(
                Method::PUT,
                "/admin/theme",
                Some(body),
                &[("x-csrf-token", &csrf)]
            )
            .await
            .1["code"],
            code
        );
    }
    let (s, _) = root
        .send(Method::PUT, "/admin/theme", Some(json!({ "preset": "ember", "dark": { "accent-primary": "#ff5500" }, "font_heading": "serif" })), &[("x-csrf-token", &csrf)])
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, etag2, _, body) = css(etag).await;
    assert_ne!(etag2, None);
    assert!(
        body.contains("--accent-primary: #ff5500;") && body.contains("--font-heading: ui-serif"),
        "{body}"
    );
    assert!(
        body.contains("--accent-primary: oklch(0.56 0.2 35);"),
        "Ember light accent: {body}"
    );

    let upload = |path: &str, bytes: Vec<u8>| {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1/admin/theme/{path}"))
            .header(
                header::COOKIE,
                format!("midgard_session={}", root.cookie.clone().unwrap()),
            )
            .header("x-csrf-token", &csrf)
            .header("origin", "http://cp.test")
            .body(Body::from(bytes))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            root.ip.parse().unwrap(),
            40000,
        )));
        env.app.clone().oneshot(req)
    };
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        1000,
        400,
        image::Rgba([200, 60, 20, 255]),
    ))
    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
    .unwrap();
    let res = upload("logo", png).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let url = serde_json::from_slice::<Value>(&res.into_body().collect().await.unwrap().to_bytes())
        .unwrap()["url"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(guest.get("/site").await.1["logo_url"], url.as_str());
    let res = env
        .app
        .clone()
        .oneshot(Request::builder().uri(&url).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.headers()[header::CONTENT_TYPE], "image/png");
    let logo =
        image::load_from_memory(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(
        (logo.width(), logo.height()),
        (512, 205),
        "fits into 512×512"
    );

    assert_eq!(
        upload("font", b"not a font".to_vec())
            .await
            .unwrap()
            .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let mut woff2 = b"wOF2".to_vec();
    woff2.extend_from_slice(&[0; 64]);
    assert_eq!(
        upload("font", woff2).await.unwrap().status(),
        StatusCode::OK
    );
    let (_, _, _, body) = css(None).await;
    assert!(
        body.contains("@font-face")
            && body.contains("--font-heading: \"MidgardHeading\", ui-serif"),
        "{body}"
    );

    let (s, _) = root
        .send(
            Method::DELETE,
            "/admin/theme/logo",
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(guest.get("/site").await.1["logo_url"].is_null());
    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'site.%' ORDER BY id")
            .fetch_all(&env.pg)
            .await
            .unwrap();
    assert_eq!(
        actions,
        [
            "site.theme_saved",
            "site.logo_uploaded",
            "site.font_uploaded",
            "site.logo_removed"
        ]
    );
    env.drop().await;
}

#[tokio::test]
async fn character_pictures_from_the_renderer() {
    // A stand-in for the zrenderer sidecar: checks the token, records the requests, answers a PNG.
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(150, 180))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let fake = {
        let seen = seen.clone();
        let png = png.clone();
        axum::Router::new().route(
            "/render",
            axum::routing::post(
                move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<Value>| {
                    let seen = seen.clone();
                    let png = png.clone();
                    async move {
                        if headers.get("x-accesstoken").and_then(|v| v.to_str().ok())
                            != Some("tok-1")
                        {
                            return (StatusCode::UNAUTHORIZED, Vec::new());
                        }
                        seen.lock().unwrap().push(body);
                        (StatusCode::OK, png)
                    }
                },
            ),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), "tok-1\n").unwrap();
    let path = |p: &std::path::Path| p.display().to_string().replace('\\', "/");
    let Some(env) = Env::with_toml(
        &format!(
            "data_dir = \"{}\"\n[preview]\nzrenderer_url = \"http://127.0.0.1:{port}\"\ntoken_file = \"{}\"",
            path(dir.path()),
            path(&dir.path().join("token"))
        ),
        "",
    )
    .await
    else {
        return;
    };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES (2000001, 'annagame', '{md5}', 'F', 'a@b.c');
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`, `class`, `sex`, `hair`, `hair_color`, `head_top`, `robe`, `weapon`) VALUES
           (150001, 2000001, 0, 'Anna', 4012, 'F', 18, 3, 311, 1, 11);"
    )))
    .execute(&env.my)
    .await
    .unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let (s, b) = anna
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "annagame", "password": "gamepass1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;

    let fetch = |cookie: Option<String>, url: &'static str| {
        let mut req = Request::builder().uri(url);
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, format!("midgard_session={c}"));
        }
        let app = env.app.clone();
        async move {
            let res = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            let status = res.status();
            let ctype = res
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap().to_string());
            (
                status,
                ctype,
                res.into_body().collect().await.unwrap().to_bytes(),
            )
        }
    };
    let own = "/api/v1/me/realms/hr/characters/150001/look";
    let (s, ctype, body) = fetch(anna.cookie.clone(), own).await;
    assert_eq!((s, ctype.as_deref()), (StatusCode::OK, Some("image/png")));
    assert_eq!(body.as_ref(), png.as_slice());
    let req = seen.lock().unwrap()[0].clone();
    assert_eq!(
        (
            &req["job"],
            &req["gender"],
            &req["head"],
            &req["headPalette"],
            &req["headgear"],
            &req["garment"],
            &req["weapon"]
        ),
        (
            &json!(["4012"]),
            &json!(0),
            &json!(18),
            &json!(3),
            &json!([311]),
            &json!(1),
            &json!(11)
        )
    );
    assert_eq!(fetch(anna.cookie.clone(), own).await.0, StatusCode::OK);
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "the second picture comes from the cache"
    );
    let (s, _, _) = fetch(
        anna.cookie.clone(),
        "/api/v1/me/realms/hr/characters/150001/look?dir=6",
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let after = seen.lock().unwrap().clone();
    assert_eq!(
        (after.len(), &after[1]["action"]),
        (2, &json!(6)),
        "another direction is another picture"
    );
    assert_eq!(
        fetch(
            anna.cookie.clone(),
            "/api/v1/me/realms/hr/characters/150001/look?pose=fly"
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        fetch(bob.cookie.clone(), own).await.0,
        StatusCode::NOT_FOUND,
        "not his"
    );

    let public = "/api/v1/realms/hr/profiles/Anna/look";
    assert_eq!(
        fetch(None, public).await.0,
        StatusCode::NOT_FOUND,
        "private profile"
    );
    let t = anna.csrf.clone().unwrap();
    let (s, _) = anna
        .send(
            Method::PUT,
            "/me/realms/hr/characters/150001/privacy",
            Some(json!({ "public": true, "show_equipment": false })),
            &[("x-csrf-token", &t)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(fetch(None, public).await.0, StatusCode::OK);
    env.drop().await;
}

#[tokio::test]
async fn inbox_grant_and_delivery_to_the_courier() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        "",
        &format!("delivery = \"claim\"\ndata = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    sqlx::raw_sql(AssertSqlSafe(
        include_str!("../../../../companion/sql/midgardcp_tables.sql").to_string(),
    ))
    .execute(&env.my)
    .await
    .unwrap();
    let report = midgard_rathena::probe::probe(
        "hr",
        &env.my,
        &env.my,
        midgard_core::DeliveryMode::Claim,
        None,
    )
    .await
    .unwrap();
    assert!(report.capabilities.claim && report.capabilities.receipt);
    sqlx::query(
        "INSERT INTO realm_capability (realm_id, report, probed_at) VALUES ('hr', $1, now())",
    )
    .bind(serde_json::to_value(&report).unwrap())
    .execute(&env.pg)
    .await
    .unwrap();
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES
           (2000001, 'annagame', '{md5}', 'F', 'a@b.c'), (2000002, 'bobgame', '{md5}', 'M', 'b@b.c');"
    )))
    .execute(&env.my)
    .await
    .unwrap();

    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let (s, b) = anna
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "annagame", "password": "gamepass1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    let anna_id = account_id(&env, "anna@cp.test").await;

    // Staff grant, checked against the realm's item database.
    let grant_url = format!("/admin/accounts/{anna_id}/inbox");
    for (body, code) in [
        (
            json!({ "nameid": 501, "amount": 0, "reason": "Event prize" }),
            "amount_invalid",
        ),
        (
            json!({ "nameid": 501, "amount": 5, "reason": "" }),
            "reason_required",
        ),
        (
            json!({ "nameid": 1201, "amount": 2, "reason": "Event prize" }),
            "item_not_stackable",
        ),
        (
            json!({ "nameid": 99_999_999u32, "amount": 1, "reason": "Event prize" }),
            "item_unknown",
        ),
    ] {
        assert_eq!(
            root.send(
                Method::POST,
                &grant_url,
                Some(body),
                &[("x-csrf-token", &csrf)]
            )
            .await
            .1["code"],
            code
        );
    }
    let (s, b) = root
        .send(
            Method::POST,
            &grant_url,
            Some(json!({ "nameid": 501, "amount": 5, "reason": "Event prize" })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    let entry = b["id"].as_str().unwrap().to_string();
    let root_id = account_id(&env, "root@cp.test").await;
    assert_eq!(
        root.send(
            Method::POST,
            &format!("/admin/accounts/{root_id}/inbox"),
            Some(json!({ "nameid": 501, "amount": 1, "reason": "For me" })),
            &[("x-csrf-token", &csrf)]
        )
        .await
        .1["code"],
        "not_on_yourself"
    );

    let (_, inbox) = anna.get("/me/inbox").await;
    assert_eq!(
        (
            &inbox[0]["state"],
            &inbox[0]["nameid"],
            &inbox[0]["amount"],
            &inbox[0]["note"],
            &inbox[0]["name"]
        ),
        (
            &json!("pending"),
            &json!(501),
            &json!(5),
            &json!("Event prize"),
            &json!("Red Potion")
        )
    );
    assert_eq!(bob.get("/me/inbox").await.1, json!([]));

    let url = format!("/me/inbox/{entry}/deliver");
    let to = |ga: u32| json!({ "realm": "hr", "game_account_id": ga });
    assert_eq!(
        bob.post(&url, to(2000001)).await.0,
        StatusCode::NOT_FOUND,
        "not his"
    );
    assert_eq!(
        anna.post(&url, to(2000002)).await.1["code"],
        "game_account_not_linked"
    );
    let (s, b) = anna.post(&url, to(2000001)).await;
    assert_eq!(
        (s, &b["outcome"]),
        (StatusCode::OK, &json!("in_game")),
        "{b}"
    );
    assert_eq!(
        anna.post(&url, to(2000001)).await.0,
        StatusCode::NOT_FOUND,
        "sent once"
    );

    let rows: Vec<(u32, u32, u32, String)> = sqlx::query_as(
        "SELECT `account_id`, `nameid`, `amount`, CAST(`state` AS CHAR) FROM `midgardcp_claim`",
    )
    .fetch_all(&env.my)
    .await
    .unwrap();
    assert_eq!(
        rows,
        [(2000001, 501, 5, "open".to_string())],
        "one courier row"
    );
    let (_, inbox) = anna.get("/me/inbox").await;
    assert_eq!(
        (&inbox[0]["state"], &inbox[0]["target"]),
        (&json!("in_game"), &json!("claim"))
    );
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action = 'inbox.granted'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(n, 1);

    // Revoke: staff sees the inbox; an entry waiting at the courier is recalled first (claim row voided).
    let (s, staff_view) = root.get(&format!("/admin/accounts/{anna_id}/inbox")).await;
    assert_eq!((s, &staff_view[0]["id"]), (StatusCode::OK, &json!(entry)));
    assert_eq!(
        bob.get(&format!("/admin/accounts/{anna_id}/inbox")).await.0,
        StatusCode::FORBIDDEN
    );
    let revoke_url = |e: &str| format!("/admin/accounts/{anna_id}/inbox/{e}/revoke");
    let why = json!({ "reason": "Granted by mistake" });
    assert_eq!(
        root.send(
            Method::POST,
            &revoke_url(&entry),
            Some(json!({ "reason": "" })),
            &[("x-csrf-token", &csrf)]
        )
        .await
        .1["code"],
        "reason_required"
    );
    let (s, b) = root
        .send(
            Method::POST,
            &revoke_url(&entry),
            Some(why.clone()),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    let claim: String = sqlx::query_scalar("SELECT CAST(`state` AS CHAR) FROM `midgardcp_claim`")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(claim, "void");
    let (_, inbox) = anna.get("/me/inbox").await;
    assert_eq!(
        (&inbox[0]["state"], &inbox[0]["note"]),
        (&json!("revoked"), &json!("Granted by mistake"))
    );
    assert_eq!(
        root.send(
            Method::POST,
            &revoke_url(&entry),
            Some(why.clone()),
            &[("x-csrf-token", &csrf)]
        )
        .await
        .1["code"],
        "not_revocable"
    );

    // A waiting entry goes straight away; a collected one stays collected.
    let mut grant = async |nameid: u32| {
        let (s, b) = root
            .send(
                Method::POST,
                &grant_url,
                Some(json!({ "nameid": nameid, "amount": 1, "reason": "Event prize" })),
                &[("x-csrf-token", &csrf)],
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        b["id"].as_str().unwrap().to_string()
    };
    let waiting = grant(501).await;
    let collected = grant(502).await;
    let (s, b) = anna
        .post(&format!("/me/inbox/{collected}/deliver"), to(2000001))
        .await;
    assert_eq!((s, &b["outcome"]), (StatusCode::OK, &json!("in_game")));
    sqlx::query("UPDATE `midgardcp_claim` SET `state` = 'claimed' WHERE `state` = 'open'")
        .execute(&env.my)
        .await
        .unwrap();
    for (e, status) in [
        (&waiting, StatusCode::NO_CONTENT),
        (&collected, StatusCode::CONFLICT),
    ] {
        let (s, b) = root
            .send(
                Method::POST,
                &revoke_url(e),
                Some(why.clone()),
                &[("x-csrf-token", &csrf)],
            )
            .await;
        assert_eq!(s, status, "{b}");
        if status == StatusCode::CONFLICT {
            assert_eq!(b["code"], "already_received");
        }
    }
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action = 'inbox.revoked'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(n, 2);
    env.drop().await;
}

#[tokio::test]
async fn attendance_module_calendar_claim_and_wallet() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        "",
        &format!(
            "timezone = \"Europe/Berlin\"\ndelivery = \"claim\"\ndata = {{ source = \"dir\", path = \"{rathena}\" }}"
        ),
    )
    .await
    else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let mut unverified = env
        .signup("bob@cp.test", "Bob", "bob password 12", false)
        .await;

    // Off by default: no endpoint, and the site says so.
    assert_eq!(anna.get("/me/attendance").await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        anna.post("/me/attendance/claim", json!({})).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(anna.get("/site").await.1["features"]["attendance"], false);
    let anna_csrf = anna.csrf.clone().unwrap();
    assert_eq!(
        anna.send(
            Method::PUT,
            "/admin/features",
            Some(json!({ "attendance": true })),
            &[("x-csrf-token", &anna_csrf)]
        )
        .await
        .1["code"],
        "not_staff"
    );
    let (s, b) = root
        .send(
            Method::PUT,
            "/admin/features",
            Some(json!({ "attendance": true })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(
        (s, &b["current"]["attendance"], &b["config"]["attendance"]),
        (StatusCode::OK, &json!(true), &json!(false)),
        "{b}"
    );
    assert_eq!(anna.get("/site").await.1["features"]["attendance"], true);

    // The calendar editor checks every day.
    let item =
        |nameid: u32, amount: i64| json!({ "kind": "item", "nameid": nameid, "amount": amount });
    let points = |currency: &str, amount: i64| json!({ "kind": "points", "currency": currency, "amount": amount });
    for (calendar, tz, code) in [
        (json!([]), json!(null), "calendar_length"),
        (json!([item(99_999_999, 1)]), json!(null), "item_unknown"),
        (json!([item(1201, 2)]), json!(null), "item_not_stackable"),
        (json!([item(501, 0)]), json!(null), "amount_invalid"),
        (json!([points("gold", 5)]), json!(null), "currency_unknown"),
        (
            json!([item(501, 1)]),
            json!("Mars/Olympus"),
            "timezone_unknown",
        ),
    ] {
        let (s, b) = root
            .send(
                Method::PUT,
                "/admin/attendance",
                Some(json!({ "calendar": calendar, "reset_on_miss": false, "timezone": tz })),
                &[("x-csrf-token", &csrf)],
            )
            .await;
        assert_eq!(
            (s, &b["code"]),
            (StatusCode::UNPROCESSABLE_ENTITY, &json!(code))
        );
    }
    let (s, b) = root
        .send(
            Method::PUT,
            "/admin/attendance",
            Some(json!({ "calendar": [item(501, 2), points("event_points", 5)], "reset_on_miss": false, "timezone": null })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(
        (s, &b["timezone_effective"]),
        (StatusCode::OK, &json!("Europe/Berlin")),
        "{b}"
    );

    let (s, cal) = anna.get("/me/attendance").await;
    assert_eq!(s, StatusCode::OK, "{cal}");
    assert_eq!(
        (
            &cal["claimed_today"],
            &cal["position"],
            &cal["calendar"][0]["state"],
            &cal["calendar"][0]["reward"]["name"],
            &cal["calendar"][1]["state"]
        ),
        (
            &json!(false),
            &json!(0),
            &json!("today"),
            &json!("Red Potion"),
            &json!("upcoming")
        )
    );
    assert_eq!(
        unverified.post("/me/attendance/claim", json!({})).await.1["code"],
        "email_not_verified"
    );
    let (s, b) = anna.post("/me/attendance/claim", json!({})).await;
    assert_eq!(
        (s, &b["day"], &b["streak"], &b["reward"]["nameid"]),
        (StatusCode::OK, &json!(1), &json!(1), &json!(501)),
        "{b}"
    );
    assert_eq!(
        anna.post("/me/attendance/claim", json!({})).await.1["code"],
        "already_claimed"
    );
    let (_, inbox) = anna.get("/me/inbox").await;
    assert_eq!(
        (
            &inbox[0]["source"],
            &inbox[0]["nameid"],
            &inbox[0]["amount"]
        ),
        (&json!("attendance"), &json!(501), &json!(2))
    );
    let (_, cal) = anna.get("/me/attendance").await;
    assert_eq!(
        (
            &cal["claimed_today"],
            &cal["streak"],
            &cal["calendar"][0]["state"]
        ),
        (&json!(true), &json!(1), &json!("claimed"))
    );

    // Yesterday's claim: today pays day 2 (points) and the streak grows.
    sqlx::query("UPDATE attendance_claim SET day = day - 1")
        .execute(&env.pg)
        .await
        .unwrap();
    let (s, b) = anna.post("/me/attendance/claim", json!({})).await;
    assert_eq!(
        (s, &b["day"], &b["streak"], &b["reward"]["currency"]),
        (StatusCode::OK, &json!(2), &json!(2), &json!("event_points")),
        "{b}"
    );
    let (_, wallet) = anna.get("/me/wallet").await;
    assert_eq!(
        (
            &wallet["balances"][0]["currency"],
            &wallet["balances"][0]["balance"],
            &wallet["history"][0]["reason"]
        ),
        (&json!("event_points"), &json!(5), &json!("attendance"))
    );
    env.drop().await;
}

#[tokio::test]
async fn attendance_without_item_delivery_pays_points() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        "[features]\nattendance = true",
        &format!("data = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;

    // No realm takes items (no RODEX, no courier): the default calendar pays points, item days are refused.
    let (_, cal) = anna.get("/me/attendance").await;
    let kinds: Vec<_> = cal["calendar"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["reward"]["kind"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(kinds, ["points"; 7]);
    let (_, settings) = root.get("/admin/attendance").await;
    assert_eq!(settings["realms"][0]["delivery"], "none");
    let (s, b) = root
        .send(
            Method::PUT,
            "/admin/attendance",
            Some(json!({ "calendar": [{ "kind": "item", "nameid": 501, "amount": 1 }], "reset_on_miss": false, "timezone": null })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::UNPROCESSABLE_ENTITY, &json!("no_item_delivery"))
    );
    let (s, b) = anna.post("/me/attendance/claim", json!({})).await;
    assert_eq!(
        (s, &b["reward"]["kind"]),
        (StatusCode::OK, &json!("points")),
        "{b}"
    );
    assert_eq!(anna.get("/me/inbox").await.1, json!([]));
    env.drop().await;
}

/// A toplist calling `path` (outside `/api/v1`) from `ip`.
async fn toplist(
    env: &Env,
    method: Method,
    path: &str,
    ip: &str,
    json_body: Option<Value>,
    form: Option<&str>,
) -> (StatusCode, String) {
    let mut req = Request::builder().method(method).uri(path);
    let body = match (&json_body, form) {
        (Some(j), _) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(j.to_string())
        }
        (None, Some(f)) => {
            req = req.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            Body::from(f.to_string())
        }
        _ => Body::empty(),
    };
    let mut req = req.body(body).unwrap();
    req.extensions_mut()
        .insert(ConnectInfo(SocketAddr::new(ip.parse().unwrap(), 4000)));
    let res = env.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn vote_sites_callbacks_and_cooldown() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        "",
        &format!("delivery = \"claim\"\ndata = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;

    // Off by default: no page, no callback.
    assert_eq!(anna.get("/me/vote").await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        toplist(
            &env,
            Method::GET,
            "/hooks/vote/topg/x?p_resp=A",
            "145.239.130.28",
            None,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (s, _) = root
        .send(
            Method::PUT,
            "/admin/features",
            Some(json!({ "attendance": false, "vote": true })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::OK);

    let points = |n: i64| json!({ "kind": "points", "currency": "vote_points", "amount": n });
    let topg = json!({ "id": "topg", "name": "TopG", "kind": "topg", "vote_url": "https://topg.org/ragnarok-private-servers/server-1?p={user}", "reward": points(3), "cooldown_hours": 12, "allowed_ips": ["145.239.130.28"] });
    let gtop = json!({ "id": "gtop100", "name": "GTop100", "kind": "gtop100", "vote_url": "https://gtop100.com/sitedetails-1?vote=1&pingUsername={user}", "reward": points(5), "cooldown_hours": 12, "pingback_key": "k3y" });
    let xtreme = json!({ "id": "xtreme", "name": "Xtremetop100", "kind": "generic", "user_param": "custom", "vote_url": "https://www.xtremetop100.com/in.php?site=1&postback={user}", "reward": { "kind": "item", "nameid": 501, "amount": 1 }, "cooldown_hours": 12 });
    let mut put = async |sites: Value| {
        root.send(
            Method::PUT,
            "/admin/vote",
            Some(json!({ "sites": sites })),
            &[("x-csrf-token", &csrf)],
        )
        .await
    };
    let with = |mut v: Value, k: &str, x: Value| {
        v[k] = x;
        v
    };
    for (site, code) in [
        (
            with(topg.clone(), "vote_url", json!("https://topg.org/vote")),
            "vote_url_invalid",
        ),
        (
            with(gtop.clone(), "pingback_key", json!("")),
            "pingback_key_required",
        ),
        (
            with(xtreme.clone(), "user_param", json!("a b")),
            "user_param_invalid",
        ),
        (
            with(topg.clone(), "allowed_ips", json!(["nope"])),
            "ip_invalid",
        ),
        (with(topg.clone(), "id", json!("Top G")), "site_id_invalid"),
    ] {
        assert_eq!(put(json!([site])).await.1["code"], code);
    }
    let (s, saved) = put(json!([topg, gtop, xtreme])).await;
    assert_eq!(s, StatusCode::OK, "{saved}");
    let hook = |i: usize| {
        saved["sites"][i]["callback_url"]
            .as_str()
            .unwrap()
            .strip_prefix("http://cp.test")
            .unwrap()
            .to_string()
    };
    let (topg_hook, gtop_hook, xtreme_hook) = (hook(0), hook(1), hook(2));

    let (s, v) = anna.get("/me/vote").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let url = v["sites"][0]["vote_url"].as_str().unwrap();
    let token = url.rsplit('=').next().unwrap().to_string();
    assert_eq!(token.len(), 12, "{url}");
    assert_eq!(v["sites"][0]["next_at"], Value::Null);

    // TopG: wrong secret 404, wrong address 403, then paid once within the cooldown (their retries).
    let topg_get = |path: &str| format!("{path}?p_resp={}&ip=1.2.3.4", token.to_lowercase());
    assert_eq!(
        toplist(
            &env,
            Method::GET,
            &topg_get("/hooks/vote/topg/00"),
            "145.239.130.28",
            None,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        toplist(
            &env,
            Method::GET,
            &topg_get(&topg_hook),
            "6.6.6.6",
            None,
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    for _ in 0..3 {
        let (s, b) = toplist(
            &env,
            Method::GET,
            &topg_get(&topg_hook),
            "145.239.130.28",
            None,
            None,
        )
        .await;
        assert_eq!((s, b.as_str()), (StatusCode::OK, "OK"));
    }
    let (_, v) = anna.get("/me/vote").await;
    assert!(v["sites"][0]["next_at"].is_string(), "{v}");

    // GTop100: the key is checked; `Successful` 1 does not pay; JSON batches pay per entry.
    let form = |key: &str, ok: u8| {
        format!(
            "VoterIP=1.2.3.4&Successful={ok}&Reason=Already+voted&pingUsername={token}&pingbackkey={key}"
        )
    };
    assert_eq!(
        toplist(
            &env,
            Method::POST,
            &gtop_hook,
            "9.9.9.9",
            None,
            Some(&form("wrong", 0))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        toplist(
            &env,
            Method::POST,
            &gtop_hook,
            "9.9.9.9",
            None,
            Some(&form("k3y", 1))
        )
        .await
        .0,
        StatusCode::OK
    );
    let batch = json!({ "siteid": 1, "pingbackkey": "k3y", "Common": [
        [{ "pb_id": 1 }, { "ip": "1.2.3.4" }, { "success": 0 }, { "reason": "Vote accepted" }, { "pb_name": token }],
        [{ "pb_id": 2 }, { "ip": "5.6.7.8" }, { "success": 0 }, { "reason": "Vote accepted" }, { "pb_name": "NOBODY000000" }]
    ] });
    assert_eq!(
        toplist(&env, Method::POST, &gtop_hook, "9.9.9.9", Some(batch), None)
            .await
            .0,
        StatusCode::OK
    );
    let (_, wallet) = anna.get("/me/wallet").await;
    assert_eq!(wallet["balances"][0]["balance"], 8, "{wallet}");

    // Generic (Xtremetop100 `custom`): an item into the inbox.
    let (s, _) = toplist(
        &env,
        Method::GET,
        &format!("{xtreme_hook}?custom={token}"),
        "9.9.9.9",
        None,
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (_, inbox) = anna.get("/me/inbox").await;
    assert_eq!(
        (&inbox[0]["source"], &inbox[0]["nameid"]),
        (&json!("vote"), &json!(501))
    );

    // Staff log shows every outcome; a rotated secret retires the old URL.
    let (_, events) = root.get("/admin/vote/events").await;
    let results: Vec<_> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["result"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        results,
        [
            "credited",
            "unknown_voter",
            "credited",
            "failed",
            "cooldown",
            "cooldown",
            "credited"
        ]
    );
    let (s, _) = root
        .send(
            Method::POST,
            "/admin/vote/topg/rotate",
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        toplist(
            &env,
            Method::GET,
            &topg_get(&topg_hook),
            "145.239.130.28",
            None,
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    env.drop().await;
}

#[tokio::test]
async fn tickets_owner_only_staff_notes_and_mail() {
    let Some(env) = Env::with_toml("[features]\ntickets = true", "").await else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    let mut unverified = env
        .signup("carl@cp.test", "Carl", "carl password 1", false)
        .await;

    let new =
        |subject: &str, body: &str| json!({ "category": "bug", "subject": subject, "body": body });
    for (body, code) in [
        (
            json!({ "category": "cheats", "subject": "Hello", "body": "x" }),
            "category_unknown",
        ),
        (new("Hi", "x"), "subject_invalid"),
        (new("Stuck in wall", "   "), "message_invalid"),
        (
            json!({ "category": "bug", "subject": "Stuck", "body": "x", "realm": "nope" }),
            "realm_unknown",
        ),
    ] {
        assert_eq!(anna.post("/me/tickets", body).await.1["code"], code);
    }
    assert_eq!(
        unverified
            .post("/me/tickets", new("Stuck in wall", "Help"))
            .await
            .1["code"],
        "email_not_verified"
    );
    let mut ids = Vec::new();
    for n in 0..3 {
        let (s, b) = anna
            .post(
                "/me/tickets",
                new(
                    &format!("Stuck in wall {n}"),
                    "I cannot move at prontera 150 150.",
                ),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        ids.push(b["id"].as_i64().unwrap());
    }
    assert_eq!(
        anna.post("/me/tickets", new("One more", "x")).await.1["code"],
        "too_many_open_tickets"
    );
    let id = ids[0];
    let url = format!("/me/tickets/{id}");

    // Only the owner sees or answers it.
    assert_eq!(bob.get(&url).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        bob.post(&format!("{url}/messages"), json!({ "body": "mine now" }))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(bob.get("/me/tickets").await.1, json!([]));
    assert_eq!(
        bob.get(&format!("/admin/tickets/{id}")).await.1["code"],
        "not_staff"
    );

    // Staff: queue, a note the player never sees, an answer that mails the player.
    let (_, q) = root.get("/admin/tickets").await;
    assert_eq!(
        (
            q["waiting"].as_i64(),
            q["tickets"].as_array().unwrap().len()
        ),
        (Some(3), 3)
    );
    let staff_url = format!("/admin/tickets/{id}/messages");
    for (body, internal) in [
        ("Probably the cell bug again.", true),
        ("Warped you to the save point.", false),
    ] {
        let (s, b) = root
            .send(
                Method::POST,
                &staff_url,
                Some(json!({ "body": body, "internal": internal })),
                &[("x-csrf-token", &csrf)],
            )
            .await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    }
    let (_, t) = anna.get(&url).await;
    let bodies: Vec<_> = t["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        bodies,
        [
            "I cannot move at prontera 150 150.",
            "Warped you to the save point."
        ]
    );
    assert_eq!(
        (&t["ticket"]["state"], &t["ticket"]["assigned_name"]),
        (&json!("answered"), &json!("Root"))
    );
    let (_, staff_view) = root.get(&format!("/admin/tickets/{id}")).await;
    assert_eq!(staff_view["messages"].as_array().unwrap().len(), 3);
    let mail = env
        .mails
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|(to, _, _)| to == "anna@cp.test")
        .cloned()
        .unwrap();
    assert!(
        mail.1.contains("Stuck in wall 0") && mail.2.contains(&format!("/me/tickets/{id}")),
        "{mail:?}"
    );

    // The player answers (back to the team), then closes; closed tickets take no answers until staff reopen.
    assert_eq!(
        anna.post(
            &format!("{url}/messages"),
            json!({ "body": "Thanks, works!" })
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(anna.get(&url).await.1["ticket"]["state"], "open");
    assert_eq!(
        anna.post(&format!("{url}/close"), json!({})).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        anna.post(
            &format!("{url}/messages"),
            json!({ "body": "One more thing" })
        )
        .await
        .1["code"],
        "ticket_closed"
    );
    let (s, _) = root
        .send(
            Method::POST,
            &format!("/admin/tickets/{id}/state"),
            Some(json!({ "state": "open" })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(anna.get(&url).await.1["ticket"]["state"], "open");
    let n: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action = 'ticket.reopened'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(n, 1);
    // Closing frees a slot for a new ticket.
    assert_eq!(
        anna.post(&format!("/me/tickets/{}/close", ids[1]), json!({}))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        anna.post("/me/tickets", new("Another one", "x")).await.0,
        StatusCode::OK
    );
    env.drop().await;
}

async fn put_discord(root: &mut Client, csrf: &str, body: Value) -> (StatusCode, Value) {
    root.send(
        Method::PUT,
        "/admin/discord",
        Some(body),
        &[("x-csrf-token", csrf)],
    )
    .await
}

/// A stand-in for Discord: records every webhook body.
async fn fake_discord() -> (String, Arc<std::sync::Mutex<Vec<Value>>>) {
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
    let s = seen.clone();
    let app = axum::Router::new().route(
        "/api/webhooks/{id}/{token}",
        axum::routing::post(move |axum::Json(v): axum::Json<Value>| {
            let s = s.clone();
            async move {
                s.lock().unwrap().push(v);
                StatusCode::NO_CONTENT
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (
        format!("http://127.0.0.1:{port}/api/webhooks/123456789/AbCdEfGhIjKlMnOpQrStUvWxYz"),
        seen,
    )
}

async fn wait_for(seen: &std::sync::Mutex<Vec<Value>>, n: usize) -> Vec<Value> {
    for _ in 0..100 {
        if seen.lock().unwrap().len() >= n {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    seen.lock().unwrap().clone()
}

#[tokio::test]
async fn discord_webhook_events_and_escaping() {
    let Some(env) = Env::with_toml("[features]\ndiscord = true\ntickets = true", "").await else {
        return;
    };
    let (hook, seen) = fake_discord().await;
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    for (body, code) in [
        (
            json!({ "webhook": "https://evil.test/api/webhooks/1/AbCdEfGhIjKlMnOpQrStUvWx", "events": [] }),
            "webhook_invalid",
        ),
        (json!({ "events": ["everything"] }), "event_unknown"),
        (
            json!({ "events": [], "mention_role": "@here" }),
            "role_invalid",
        ),
    ] {
        assert_eq!(put_discord(&mut root, &csrf, body).await.1["code"], code);
    }
    let (s, b) = put_discord(&mut root, &csrf, json!({ "webhook": hook, "events": ["ticket", "registration", "staff"], "mention_role": "42" })).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        b["webhook"].as_str().unwrap().rsplit('/').next(),
        Some("…WxYz"),
        "masked: {b}"
    );
    let stored: Value = sqlx::query_scalar("SELECT value FROM site_setting WHERE key = 'discord'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert!(!stored.to_string().contains("AbCdEf"), "sealed at rest");
    let (s, _) = root
        .send(
            Method::POST,
            "/admin/discord/test",
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(wait_for(&seen, 1).await.len(), 1);

    // Registration, a ticket (player text defused, the role pinged) and a staff action.
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let (s, t) = anna
        .post(
            "/me/tickets",
            json!({ "category": "report", "subject": "@everyone *cheater*", "body": "see title" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{t}");
    let anna_id = account_id(&env, "anna@cp.test").await;
    let (s, _) = root
        .send(
            Method::PUT,
            &format!("/admin/accounts/{anna_id}/roles"),
            Some(json!({ "roles": ["support"], "reason": "Helps in the forum" })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let all = wait_for(&seen, 4).await;
    let titles: Vec<String> = all
        .iter()
        .map(|v| v["embeds"][0]["title"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(titles.contains(&"Anna".to_string()), "{titles:?}");
    assert!(
        titles.contains(&"admin.roles_changed".to_string()),
        "{titles:?}"
    );
    let ticket = all
        .iter()
        .find(|v| {
            v["embeds"][0]["title"]
                .as_str()
                .is_some_and(|t| t.starts_with('#'))
        })
        .unwrap();
    assert_eq!(
        ticket["embeds"][0]["title"],
        format!("#{} \\@everyone \\*cheater\\*", t["id"])
    );
    assert_eq!(ticket["content"], "<@&42>");
    assert_eq!(
        ticket["allowed_mentions"],
        json!({ "parse": [], "roles": ["42"] })
    );
    assert!(
        ticket["embeds"][0]["url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/admin/tickets/{}", t["id"]))
    );

    // Removing the webhook stops everything.
    let (s, b) = put_discord(
        &mut root,
        &csrf,
        json!({ "webhook": "", "events": ["ticket"] }),
    )
    .await;
    assert_eq!((s, &b["webhook"]), (StatusCode::OK, &Value::Null));
    assert_eq!(
        root.send(
            Method::POST,
            "/admin/discord/test",
            None,
            &[("x-csrf-token", &csrf)]
        )
        .await
        .1["code"],
        "webhook_missing"
    );
    env.drop().await;
}

#[tokio::test]
async fn gdpr_export_and_delete() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        "[features]\ntickets = true\nattendance = true",
        &format!("delivery = \"claim\"\ndata = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES (2000001, 'annagame', '{md5}', 'F', 'a@b.c');"
    )))
    .execute(&env.my)
    .await
    .unwrap();
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let link = json!({ "userid": "annagame", "password": "gamepass1" });
    assert_eq!(
        anna.post("/me/realms/hr/game-accounts/link", link.clone())
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        anna.post(
            "/me/tickets",
            json!({ "category": "bug", "subject": "My secret problem", "body": "details" })
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        anna.post("/me/attendance/claim", json!({})).await.0,
        StatusCode::OK
    );
    let anna_id: uuid::Uuid = account_id(&env, "anna@cp.test").await.parse().unwrap();
    midgard_store::ledger::post(
        &env.pg,
        &midgard_store::ledger::Posting {
            account_id: anna_id,
            currency: "event_points",
            amount: 5,
            reason: "event",
            ref_type: None,
            ref_id: None,
            idem_key: None,
            created_by: None,
        },
    )
    .await
    .unwrap();

    // Export: only after a fresh confirmation (signing in counts for 10 minutes); everything about her, no secrets.
    sqlx::query("UPDATE session SET reauth_at = now() - interval '1 hour' WHERE account_id = $1")
        .bind(anna_id)
        .execute(&env.pg)
        .await
        .unwrap();
    assert_eq!(anna.get("/me/export").await.1["code"], "reauth_required");
    assert_eq!(
        anna.post("/me/delete", json!({ "confirm": true })).await.1["code"],
        "reauth_required"
    );
    assert_eq!(
        anna.post("/auth/reauth", json!({ "password": "anna password 1" }))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (s, data) = anna.get("/me/export").await;
    assert_eq!(s, StatusCode::OK, "{data}");
    assert_eq!(data["account"]["email"], "anna@cp.test");
    assert_eq!(data["game_accounts"][0]["userid"], "annagame");
    assert_eq!(data["tickets"][0]["subject"], "My secret problem");
    assert_eq!(data["tickets"][0]["messages"][0]["body"], "details");
    assert_eq!(data["inbox"].as_array().unwrap().len(), 1);
    assert_eq!(data["ledger"][0]["amount"], 5);
    assert!(data["sessions"][0]["ip"].is_string());
    assert!(!data["audit_log"].as_array().unwrap().is_empty());
    let text = data.to_string();
    assert!(
        !text.contains("password_hash")
            && !text.contains("secret_enc")
            && !text.contains("$argon2"),
        "{text}"
    );

    // Deletion: confirmed, not while a reward is on its way.
    assert_eq!(
        anna.post("/me/delete", json!({ "confirm": false })).await.1["code"],
        "confirm_required"
    );
    sqlx::query("UPDATE escrow_item SET state = 'in_game' WHERE account_id = $1")
        .bind(anna_id)
        .execute(&env.pg)
        .await
        .unwrap();
    assert_eq!(
        anna.post("/me/delete", json!({ "confirm": true })).await.1["code"],
        "deliveries_open"
    );
    sqlx::query("UPDATE escrow_item SET state = 'pending' WHERE account_id = $1")
        .bind(anna_id)
        .execute(&env.pg)
        .await
        .unwrap();
    let (s, b) = anna.post("/me/delete", json!({ "confirm": true })).await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");

    // Signed out everywhere, cannot sign in, personal data gone; bookkeeping and audit stay, pseudonymised.
    assert_eq!(anna.get("/me/inbox").await.0, StatusCode::UNAUTHORIZED);
    let mut again = env.client();
    assert_eq!(
        again
            .post(
                "/auth/login",
                json!({ "email": "anna@cp.test", "password": "anna password 1" })
            )
            .await
            .1["code"],
        "invalid_credentials"
    );
    let (email, name, status, pw): (String, String, String, Option<String>) = sqlx::query_as(
        "SELECT email::text, display_name, status, password_hash FROM account WHERE id = $1",
    )
    .bind(anna_id)
    .fetch_one(&env.pg)
    .await
    .unwrap();
    assert_eq!(
        (email, name.as_str(), status.as_str(), pw),
        (
            format!("deleted+{anna_id}@invalid"),
            "Deleted account",
            "deleted",
            None
        )
    );
    for table in [
        "session",
        "game_account_link",
        "ticket",
        "vote_token",
        "account_totp",
        "email_token",
    ] {
        let n: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM {table} WHERE account_id = $1"
        )))
        .bind(anna_id)
        .fetch_one(&env.pg)
        .await
        .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    let (inbox_state, ledger): (String, i64) = sqlx::query_as(
        "SELECT (SELECT state FROM escrow_item WHERE account_id = $1), (SELECT COUNT(*) FROM ledger_entry WHERE account_id = $1)",
    )
    .bind(anna_id)
    .fetch_one(&env.pg)
    .await
    .unwrap();
    assert_eq!((inbox_state.as_str(), ledger), ("revoked", 1));
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE action = 'account.deleted' AND actor_id = $1",
    )
    .bind(anna_id)
    .fetch_one(&env.pg)
    .await
    .unwrap();
    assert_eq!(n, 1);
    assert!(
        env.mails
            .lock()
            .unwrap()
            .iter()
            .any(|(to, subject, _)| to == "anna@cp.test" && subject.contains("deleted"))
    );
    // The address and the game account are free again.
    let mut anna2 = env
        .signup("anna@cp.test", "Anna", "anna password 2", true)
        .await;
    assert_eq!(
        anna2.post("/me/realms/hr/game-accounts/link", link).await.0,
        StatusCode::OK
    );

    // Staff deletion on request: reason, not staff, not yourself.
    let anna2_id = account_id(&env, "anna@cp.test").await;
    let root_id = account_id(&env, "root@cp.test").await;
    let mut del = async |id: &str, reason: &str| {
        root.send(
            Method::POST,
            &format!("/admin/accounts/{id}/delete"),
            Some(json!({ "reason": reason })),
            &[("x-csrf-token", &csrf)],
        )
        .await
    };
    assert_eq!(del(&anna2_id, "").await.1["code"], "reason_required");
    assert_eq!(del(&root_id, "Testing").await.1["code"], "not_on_yourself");
    let (s, b) = del(&anna2_id, "Deletion request by e-mail").await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(del(&anna2_id, "Twice").await.0, StatusCode::NOT_FOUND);
    env.drop().await;
}

/// The link token (after `/magic#`) and the code (`123 456`) from the newest mail to `to`.
fn link_and_code(env: &Env, to: &str) -> (String, String) {
    let mails = env.mails.lock().unwrap();
    let (_, _, body) = mails
        .iter()
        .rev()
        .find(|(t, _, _)| t == to)
        .cloned()
        .unwrap();
    let token = body
        .split("/magic#")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();
    let code: String = body
        .split("code: ")
        .nth(1)
        .unwrap()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ' ')
        .filter(char::is_ascii_digit)
        .collect();
    (token, code)
}

#[tokio::test]
async fn email_link_sign_in_and_code_fallback() {
    let Some(env) = Env::with_toml("", "").await else {
        return;
    };
    // Passwordless sign-up by link is gone (a master account needs a name and a password first).
    let mut c = env.client();
    assert_eq!(
        c.post(
            "/auth/email-signup",
            json!({ "email": "x@cp.test", "display_name": "Xavier" })
        )
        .await
        .0,
        StatusCode::METHOD_NOT_ALLOWED
    );
    // A confirmed account without a password (what an older provider sign-up left behind) signs in by link.
    midgard_store::accounts::create_passwordless(&env.pg, "nora@cp.test", "Nora", "en")
        .await
        .unwrap()
        .unwrap();
    let (s, _) = c
        .post(
            "/auth/login-code/request",
            json!({ "email": "Nora@cp.test" }),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    let (token, code) = link_and_code(&env, "nora@cp.test");
    assert_eq!(code.len(), 6);
    let (s, b) = c.post("/auth/magic", json!({ "token": token })).await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        (
            &b["authenticated"],
            &b["account"]["email_verified"],
            &b["account"]["has_password"],
            &b["account"]["display_name"]
        ),
        (&json!(true), &json!(true), &json!(false), &json!("Nora"))
    );
    // No password: a sensitive step is confirmed with a code by e-mail, then a first password can be set.
    sqlx::query("UPDATE session SET reauth_at = now() - interval '1 hour'")
        .execute(&env.pg)
        .await
        .unwrap();
    assert_eq!(
        c.post("/me/password", json!({ "new": "nora password 1" }))
            .await
            .1["code"],
        "reauth_required"
    );
    assert_eq!(
        c.post("/auth/reauth/mail", json!({})).await.0,
        StatusCode::ACCEPTED
    );
    let (subject, text) = {
        let mails = env.mails.lock().unwrap();
        let m = mails
            .iter()
            .rev()
            .find(|(t, _, _)| t == "nora@cp.test")
            .unwrap();
        (m.1.clone(), m.2.clone())
    };
    assert_eq!(
        subject, "Confirmation code",
        "the code is not in the subject"
    );
    let mail_code: String = text
        .split("code: ")
        .nth(1)
        .unwrap()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ' ')
        .filter(char::is_ascii_digit)
        .collect();
    assert_eq!(
        c.post("/auth/reauth", json!({ "mail_code": "000000" }))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        c.post("/auth/reauth", json!({ "mail_code": mail_code }))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (s, b) = c
        .post("/me/password", json!({ "new": "nora password 1" }))
        .await;
    assert_eq!(
        (s, &b["account"]["has_password"]),
        (StatusCode::OK, &json!(true)),
        "{b}"
    );
    // Used once; the code of the same mail is used up with it.
    assert_eq!(
        env.client()
            .post("/auth/magic", json!({ "token": token }))
            .await
            .1["code"],
        "invalid_link"
    );
    assert_eq!(
        env.client()
            .post(
                "/auth/login-code",
                json!({ "email": "nora@cp.test", "code": code })
            )
            .await
            .1["code"],
        "invalid_code"
    );
    assert_eq!(
        env.client()
            .post("/auth/magic", json!({ "token": "made-up" }))
            .await
            .1["code"],
        "invalid_link"
    );

    // The code works on another device than the one that asked.
    let mut d = env.client();
    env.signup("otto@cp.test", "Otto", "otto password 1", true)
        .await;
    assert_eq!(
        d.post(
            "/auth/login-code/request",
            json!({ "email": "otto@cp.test" })
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let (_, code) = link_and_code(&env, "otto@cp.test");
    let (s, b) = d
        .post(
            "/auth/login-code",
            json!({ "email": "otto@cp.test", "code": code }),
        )
        .await;
    assert_eq!(
        (s, &b["account"]["display_name"]),
        (StatusCode::OK, &json!("Otto")),
        "{b}"
    );

    // Sign-in link for an existing account; the code works as the fallback.
    let mut f = env.client();
    assert_eq!(
        f.post(
            "/auth/login-code/request",
            json!({ "email": "otto@cp.test" })
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let (_, code) = link_and_code(&env, "otto@cp.test");
    let (s, b) = f
        .post(
            "/auth/login-code",
            json!({ "email": "otto@cp.test", "code": code }),
        )
        .await;
    assert_eq!(
        (s, &b["authenticated"]),
        (StatusCode::OK, &json!(true)),
        "{b}"
    );
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM account WHERE email IN ('nora@cp.test', 'otto@cp.test')",
    )
    .fetch_one(&env.pg)
    .await
    .unwrap();
    assert_eq!(n, 2);
    env.drop().await;
}

const TEST_APPLE_KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgDltcbqNAvxNwJ8Ua
lQ7OYTDWnuGJdC0fJt/I0knyNAGhRANCAATsK4oNzeJa64GHYUgpjGeg0x/amc8c
DXBuOiOIdDx4xhL+TN+jxwvyJWnTn/bWEM0WfInn9RYyWQFb4xnfBU1N
-----END PRIVATE KEY-----
";

/// What the stand-in providers answer; tests set it before each callback.
#[derive(Default)]
struct MockIdp {
    discord_user: Value,
    member: bool,
    /// Claims of the next Google/Apple ID token (the nonce is added from the flow).
    claims: Value,
    nonce: String,
    steam_valid: bool,
    apple_secret_ok: Option<bool>,
}

fn unsigned_jwt(claims: &Value) -> String {
    use base64::Engine;
    let e = |v: &Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
    format!("{}.{}.sig", e(&json!({ "alg": "none" })), e(claims))
}

async fn mock_idp() -> (String, Arc<std::sync::Mutex<MockIdp>>) {
    use axum::routing::{get, post};
    let state: Arc<std::sync::Mutex<MockIdp>> = Arc::default();
    let s = state.clone();
    let app = axum::Router::new()
        .route(
            "/api/oauth2/token",
            post(|body: String| async move {
                assert!(
                    body.contains("code_verifier=") && body.contains("client_secret=s3cret"),
                    "{body}"
                );
                axum::Json(json!({ "access_token": "AT", "token_type": "Bearer" }))
            }),
        )
        .route(
            "/api/users/@me",
            get({
                let s = s.clone();
                move || async move { axum::Json(s.lock().unwrap().discord_user.clone()) }
            }),
        )
        .route(
            // Discord's picture server (the CP builds the URL from the user's `avatar` hash).
            "/avatars/{id}/{file}",
            get(|| async {
                let mut png = Vec::new();
                image::RgbImage::from_pixel(8, 8, image::Rgb([200, 40, 40]))
                    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                    .unwrap();
                ([(header::CONTENT_TYPE, "image/png")], png)
            }),
        )
        .route(
            "/api/users/@me/guilds/{g}/member",
            get({
                let s = s.clone();
                move || async move {
                    if s.lock().unwrap().member {
                        StatusCode::OK
                    } else {
                        StatusCode::NOT_FOUND
                    }
                }
            }),
        )
        .route(
            "/token",
            post({
                let s = s.clone();
                move |body: String| async move {
                    assert!(
                        body.contains("code_verifier=") && body.contains("client_secret=g00gle"),
                        "{body}"
                    );
                    let st = s.lock().unwrap();
                    let mut c = st.claims.clone();
                    c["nonce"] = json!(st.nonce);
                    axum::Json(json!({ "id_token": unsigned_jwt(&c) }))
                }
            }),
        )
        .route(
            "/auth/token",
            post({
                let s = s.clone();
                move |body: String| async move {
                    // The client secret must be an ES256 JWT signed with the configured key.
                    use base64::Engine;
                    use p256::ecdsa::signature::Verifier;
                    use p256::pkcs8::DecodePrivateKey;
                    let form: std::collections::HashMap<String, String> =
                        serde_urlencoded::from_str(&body).unwrap();
                    let jwt = &form["client_secret"];
                    let (input, sig) = jwt.rsplit_once('.').unwrap();
                    let key = p256::ecdsa::SigningKey::from_pkcs8_pem(TEST_APPLE_KEY).unwrap();
                    let sig = p256::ecdsa::Signature::from_slice(
                        &base64::engine::general_purpose::URL_SAFE_NO_PAD
                            .decode(sig)
                            .unwrap(),
                    )
                    .unwrap();
                    let ok = p256::ecdsa::VerifyingKey::from(&key)
                        .verify(input.as_bytes(), &sig)
                        .is_ok();
                    let mut st = s.lock().unwrap();
                    st.apple_secret_ok = Some(ok);
                    let mut c = st.claims.clone();
                    c["nonce"] = json!(st.nonce);
                    axum::Json(json!({ "id_token": unsigned_jwt(&c) }))
                }
            }),
        )
        .route(
            "/openid/login",
            post({
                let s = s.clone();
                move |body: String| async move {
                    assert!(body.contains("openid.mode=check_authentication"), "{body}");
                    let valid = s.lock().unwrap().steam_valid;
                    format!("ns:http://specs.openid.net/auth/2.0\nis_valid:{valid}\n")
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}"), state)
}

/// A browser for the redirect flows: keeps cookies between requests.
struct Browser {
    cookies: std::collections::BTreeMap<String, String>,
}

impl Browser {
    fn new() -> Self {
        Self {
            cookies: Default::default(),
        }
    }

    fn with_session(c: &Client) -> Self {
        let mut b = Self::new();
        b.cookies
            .insert("midgard_session".into(), c.cookie.clone().unwrap());
        b
    }

    async fn go(
        &mut self,
        env: &Env,
        method: Method,
        uri: &str,
        form: Option<String>,
    ) -> (StatusCode, String) {
        let mut req = Request::builder().method(method).uri(uri);
        let cookie = self
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        if !cookie.is_empty() {
            req = req.header(header::COOKIE, cookie);
        }
        let body = match form {
            Some(f) => {
                req = req.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
                Body::from(f)
            }
            None => Body::empty(),
        };
        let mut req = req.body(body).unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            "10.9.9.9".parse().unwrap(),
            4000,
        )));
        let res = env.app.clone().oneshot(req).await.unwrap();
        for v in res.headers().get_all(header::SET_COOKIE) {
            let v = v.to_str().unwrap();
            let (kv, _) = v.split_once(';').unwrap_or((v, ""));
            let (k, val) = kv.split_once('=').unwrap();
            if val.is_empty() || v.contains("Max-Age=0") {
                self.cookies.remove(k);
            } else {
                self.cookies.insert(k.to_string(), val.to_string());
            }
        }
        let location = res
            .headers()
            .get(header::LOCATION)
            .map(|l| l.to_str().unwrap().to_string())
            .unwrap_or_default();
        (res.status(), location)
    }

    /// Start → provider (simulated) → callback; returns where the browser ends up.
    async fn sign_in(
        &mut self,
        env: &Env,
        idp: &std::sync::Mutex<MockIdp>,
        provider: &str,
        purpose: &str,
    ) -> String {
        let (s, to) = self
            .go(
                env,
                Method::GET,
                &format!("/oauth/{provider}/start?purpose={purpose}"),
                None,
            )
            .await;
        assert_eq!(s, StatusCode::SEE_OTHER, "{to}");
        let url = url::Url::parse(&to).unwrap_or_else(|_| panic!("not a provider URL: {to}"));
        let q: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
        if let Some(n) = q.get("nonce") {
            idp.lock().unwrap().nonce = n.clone();
        }
        let (s, to) = match provider {
            "apple" => {
                let form = serde_urlencoded::to_string([
                    ("code", "C"),
                    ("state", q["state"].as_str()),
                    (
                        "user",
                        r#"{"name":{"firstName":"Anna","lastName":"Apple"}}"#,
                    ),
                ])
                .unwrap();
                self.go(env, Method::POST, "/oauth/apple/callback", Some(form))
                    .await
            }
            "steam" => {
                let base = format!("{}://{}", url.scheme(), url.authority());
                let return_to = &q["openid.return_to"];
                let state = return_to.split("state=").nth(1).unwrap();
                let claimed = format!("{base}/openid/id/76561198000000042");
                let params = [
                    ("state", state.to_string()),
                    ("openid.ns", "http://specs.openid.net/auth/2.0".into()),
                    ("openid.mode", "id_res".into()),
                    ("openid.op_endpoint", format!("{base}/openid/login")),
                    ("openid.claimed_id", claimed.clone()),
                    ("openid.identity", claimed),
                    ("openid.return_to", return_to.clone()),
                    ("openid.response_nonce", "2026-11-26T20:00:00Zabc".into()),
                    ("openid.assoc_handle", "1234567890".into()),
                    ("openid.signed", "signed,op_endpoint,claimed_id,identity,return_to,response_nonce,assoc_handle".into()),
                    ("openid.sig", "c2lnbmF0dXJl".into()),
                ];
                let query = serde_urlencoded::to_string(params).unwrap();
                self.go(
                    env,
                    Method::GET,
                    &format!("/oauth/steam/callback?{query}"),
                    None,
                )
                .await
            }
            _ => {
                self.go(
                    env,
                    Method::GET,
                    &format!("/oauth/{provider}/callback?code=C&state={}", q["state"]),
                    None,
                )
                .await
            }
        };
        assert_eq!(s, StatusCode::SEE_OTHER, "{to}");
        to
    }

    /// The sign-up page's request after a provider: user name and password of the new master account.
    async fn complete(&self, env: &Env, body: Value) -> (StatusCode, Value, Vec<String>) {
        let cookie = self
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        let (s, _, cookies, json) = raw_json(
            env,
            Method::POST,
            "/api/v1/auth/oauth/complete",
            &cookie,
            &body.to_string(),
        )
        .await;
        (s, json, cookies)
    }

    /// Signs in with a provider as a new person and finishes the sign-up; returns the session.
    async fn sign_up(
        &mut self,
        env: &Env,
        idp: &std::sync::Mutex<MockIdp>,
        provider: &str,
        username: &str,
    ) -> Value {
        assert_eq!(
            self.sign_in(env, idp, provider, "login").await,
            format!("/oauth/complete?provider={provider}")
        );
        let (s, b, cookies) = self
            .complete(
                env,
                json!({ "username": username, "password": "provider password 1", "game_password": "ingame88" }),
            )
            .await;
        assert_eq!(s, StatusCode::OK, "{b}");
        for c in cookies {
            if let Some((k, v)) = c.split_once('=') {
                if v.is_empty() {
                    self.cookies.remove(k);
                } else {
                    self.cookies.insert(k.to_string(), v.to_string());
                }
            }
        }
        b
    }

    /// The session the browser holds now, as `/auth/session` sees it.
    async fn session(&self, env: &Env) -> Value {
        let mut c = env.client();
        c.cookie = self.cookies.get("midgard_session").cloned();
        c.get("/auth/session").await.1
    }
}

#[tokio::test]
async fn sign_in_with_providers() {
    let (base, idp) = mock_idp().await;
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| {
        let p = dir.path().join(name);
        std::fs::write(&p, text).unwrap();
        p.display().to_string()
    };
    let (discord, google, apple) = (
        file("d", "s3cret"),
        file("g", "g00gle"),
        file("a.p8", TEST_APPLE_KEY),
    );
    let data = dir.path().join("data").display().to_string();
    let extra = format!(
        "data_dir = \"{data}\"\n[oauth.discord]\nclient_id = \"d1\"\nclient_secret_file = \"{discord}\"\nguild_id = \"77\"\nendpoint_base = \"{base}\"\n\
         [oauth.google]\nclient_id = \"g1\"\nclient_secret_file = \"{google}\"\nendpoint_base = \"{base}\"\n\
         [oauth.apple]\nclient_id = \"com.cp.web\"\nteam_id = \"T1\"\nkey_id = \"K1\"\nprivate_key_file = \"{apple}\"\nendpoint_base = \"{base}\"\n\
         [oauth.steam]\nendpoint_base = \"{base}\"\n"
    );
    let Some(env) = Env::with_toml(&extra, "").await else {
        return;
    };
    let (_, opts) = env.client().get("/auth/options").await;
    assert_eq!(
        opts["providers"],
        json!(["discord", "google", "apple", "steam"])
    );
    let set = |f: &dyn Fn(&mut MockIdp)| f(&mut idp.lock().unwrap());

    // Discord: a member with a confirmed address signs up (no password) and signs in again later.
    set(&|m| {
        m.member = true;
        m.discord_user = json!({ "id": "111", "username": "dina", "global_name": "Dina", "email": "dina@cp.test", "verified": true, "avatar": "a1b2c3" });
    });
    let mut dina = Browser::new();
    // First time: the master account's user name and password are asked for, then she is in.
    assert_eq!(
        dina.sign_in(&env, &idp, "discord", "login").await,
        "/oauth/complete?provider=discord"
    );
    // The sign-up page offers her Discord picture, processed like an upload.
    let pending_cookie = dina
        .cookies
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ");
    let (s, _, _, pending) = raw_json(
        &env,
        Method::GET,
        "/api/v1/auth/oauth/pending",
        &pending_cookie,
        "",
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{pending}");
    let picture = pending["picture"].as_str().unwrap().to_owned();
    assert!(picture.starts_with("data:image/jpeg;base64,"), "{picture}");
    let (s, b, _) = dina
        .complete(
            &env,
            json!({ "username": "ab", "password": "dina-password-1" }),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("username_invalid"))
    );
    let (s, b, _) = dina
        .complete(&env, json!({ "username": "Dina_cp", "password": "abc" }))
        .await;
    assert!(s.is_client_error(), "a weak password is refused: {b}");
    let (s, b, cookies) = dina
        .complete(
            &env,
            json!({ "username": "Dina_cp", "password": "dina-password-1", "avatar": picture }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["account"]["username"], "Dina_cp");
    assert!(
        b["account"]["avatar_url"]
            .as_str()
            .is_some_and(|u| u.starts_with("/media/avatar/")),
        "{b}"
    );
    for c in cookies {
        if let Some((k, v)) = c.split_once('=') {
            if v.is_empty() {
                dina.cookies.remove(k);
            } else {
                dina.cookies.insert(k.to_string(), v.to_string());
            }
        }
    }
    let s = dina.session(&env).await;
    assert_eq!(
        (
            &s["authenticated"],
            &s["account"]["email"],
            &s["account"]["email_verified"],
            &s["account"]["has_password"]
        ),
        (
            &json!(true),
            &json!("dina@cp.test"),
            &json!(true),
            &json!(true)
        )
    );
    // The same name serves as login name and game account name.
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM login WHERE userid = 'Dina_cp'")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(
        n, 1,
        "the game account is made at once (the provider confirmed the address)"
    );
    let mut again = Browser::new();
    assert_eq!(again.sign_in(&env, &idp, "discord", "login").await, "/me");
    assert_eq!(
        again.session(&env).await["account"]["id"],
        s["account"]["id"]
    );
    // Not in the Discord server: refused.
    set(&|m| m.member = false);
    assert_eq!(
        Browser::new().sign_in(&env, &idp, "discord", "login").await,
        "/login?oauth_error=guild_required&provider=discord"
    );
    set(&|m| m.member = true);

    // The flow is bound to this browser and its state.
    let mut b = Browser::new();
    let (_, to) = b.go(&env, Method::GET, "/oauth/discord/start", None).await;
    assert!(to.starts_with(&base));
    let (_, to) = b
        .go(
            &env,
            Method::GET,
            "/oauth/discord/callback?code=C&state=forged",
            None,
        )
        .await;
    assert_eq!(to, "/login?oauth_error=oauth_invalid&provider=discord");
    let (_, to) = Browser::new()
        .go(
            &env,
            Method::GET,
            "/oauth/discord/callback?code=C&state=x",
            None,
        )
        .await;
    assert_eq!(to, "/login?oauth_error=oauth_expired&provider=discord");

    // Google with the address of an existing password account: never linked by itself.
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    set(
        &|m| m.claims = json!({ "iss": "https://accounts.google.com", "aud": "g1", "sub": "g-42", "email": "anna@cp.test", "email_verified": true, "name": "Anna G", "exp": 4102444800u64 }),
    );
    assert_eq!(
        Browser::new().sign_in(&env, &idp, "google", "login").await,
        "/login?oauth_error=account_exists&provider=google"
    );
    // Linking needs a fresh confirmation; a fresh sign-in counts as one.
    let mut anna_browser = Browser::with_session(&anna);
    sqlx::query("UPDATE session SET reauth_at = now() - interval '1 hour' WHERE account_id = (SELECT id FROM account WHERE email = 'anna@cp.test')")
        .execute(&env.pg)
        .await
        .unwrap();
    let (_, to) = anna_browser
        .go(&env, Method::GET, "/oauth/google/start?purpose=link", None)
        .await;
    assert_eq!(
        to,
        "/me/security?oauth_error=reauth_required&provider=google"
    );
    assert_eq!(
        anna.post("/auth/reauth", json!({ "password": "anna password 1" }))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    // Not while her address is unconfirmed (nobody plants a provider in an account made with someone else's address).
    let verified = |on: bool| {
        sqlx::query("UPDATE account SET email_verified_at = CASE WHEN $1 THEN now() END WHERE email = 'anna@cp.test'")
            .bind(on)
            .execute(&env.pg)
    };
    verified(false).await.unwrap();
    let (_, to) = anna_browser
        .go(&env, Method::GET, "/oauth/google/start?purpose=link", None)
        .await;
    assert_eq!(
        to,
        "/me/security?oauth_error=email_not_verified&provider=google"
    );
    verified(true).await.unwrap();
    // Anna links it herself, then signs in with Google.
    assert_eq!(
        anna_browser.sign_in(&env, &idp, "google", "link").await,
        "/me/security"
    );
    let (_, ids) = anna.get("/me/identities").await;
    assert_eq!(ids[0]["provider"], "google");
    let mut g = Browser::new();
    assert_eq!(g.sign_in(&env, &idp, "google", "login").await, "/me");
    assert_eq!(g.session(&env).await["account"]["email"], "anna@cp.test");
    // Another account cannot take the same Google identity.
    let mut dina_link = Browser::with_session(&{
        let mut c = env.client();
        c.cookie = dina.cookies.get("midgard_session").cloned();
        c
    });
    assert_eq!(
        dina_link.sign_in(&env, &idp, "google", "link").await,
        "/me/security?oauth_error=identity_taken&provider=google"
    );
    // An ID token for another client is refused.
    set(&|m| m.claims["aud"] = json!("someone-else"));
    assert_eq!(
        Browser::new().sign_in(&env, &idp, "google", "login").await,
        "/login?oauth_error=oauth_invalid&provider=google"
    );

    // Reauth without a password: confirm through Discord.
    let mut dina_api = env.client();
    dina_api.cookie = dina.cookies.get("midgard_session").cloned();
    dina_api.csrf = dina.session(&env).await["csrf_token"]
        .as_str()
        .map(str::to_owned);
    sqlx::query("UPDATE session SET reauth_at = now() - interval '1 hour'")
        .execute(&env.pg)
        .await
        .unwrap();
    assert_eq!(
        dina_api.get("/me/export").await.1["code"],
        "reauth_required"
    );
    assert_eq!(dina.sign_in(&env, &idp, "discord", "reauth").await, "/me");
    assert_eq!(dina_api.get("/me/export").await.0, StatusCode::OK);

    // Apple (answer posted from Apple's site): the client secret is signed with the key; the name comes once.
    set(
        &|m| m.claims = json!({ "iss": "https://appleid.apple.com", "aud": "com.cp.web", "sub": "a-1", "email": "x7@privaterelay.appleid.com", "email_verified": "true", "exp": 4102444800u64 }),
    );
    let mut ap = Browser::new();
    ap.sign_up(&env, &idp, "apple", "Anna_Apple").await;
    assert_eq!(idp.lock().unwrap().apple_secret_ok, Some(true));
    assert_eq!(
        ap.session(&env).await["account"]["display_name"],
        "Anna_Apple"
    );

    // Steam shares no address: sign-up asks for one, then Steam signs in.
    set(&|m| m.steam_valid = false);
    assert_eq!(
        Browser::new().sign_in(&env, &idp, "steam", "login").await,
        "/login?oauth_error=oauth_invalid&provider=steam"
    );
    set(&|m| m.steam_valid = true);
    let mut st = Browser::new();
    assert_eq!(
        st.sign_in(&env, &idp, "steam", "login").await,
        "/oauth/complete?provider=steam"
    );
    let pending_cookie = st.cookies.get("midgard_oauth_pending").cloned().unwrap();
    let complete = |email: &str, username: &str| {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/oauth/complete")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-midgardcp", "1")
            .header(
                header::COOKIE,
                format!("midgard_oauth_pending={pending_cookie}"),
            )
            .body(Body::from(
                json!({ "email": email, "username": username, "password": "steam-password-1" })
                    .to_string(),
            ))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            "10.9.9.8".parse().unwrap(),
            4000,
        )));
        env.app.clone().oneshot(req)
    };
    // An address with an account: its owner gets a sign-in mail; nothing is made or linked.
    assert_eq!(
        complete("anna@cp.test", "Steamy").await.unwrap().status(),
        StatusCode::ACCEPTED
    );
    let (subject, body) = {
        let mails = env.mails.lock().unwrap();
        let m = mails
            .iter()
            .rev()
            .find(|(to, _, _)| to == "anna@cp.test")
            .unwrap();
        (m.1.clone(), m.2.clone())
    };
    assert!(subject.starts_with("Sign in"), "{subject}");
    // Pre-account hijacking: the attacker types the victim's address. The victim finishes in their own browser and
    // gets a plain account; the attacker's Steam ID is not linked to it.
    assert_eq!(
        complete("victim@cp.test", "Victim_one")
            .await
            .unwrap()
            .status(),
        StatusCode::ACCEPTED
    );
    let (token, _) = link_and_code(&env, "victim@cp.test");
    let (s, b) = env
        .client()
        .post("/auth/magic", json!({ "token": token }))
        .await;
    assert_eq!(
        (s, &b["account"]["email"]),
        (StatusCode::OK, &json!("victim@cp.test")),
        "{b}"
    );
    assert_eq!(
        Browser::new().sign_in(&env, &idp, "steam", "login").await,
        "/oauth/complete?provider=steam"
    );
    // The real sign-up: link (or code) used in the browser that asked for it; Steam is linked.
    let res = complete("steamy@cp.test", "Steamy").await.unwrap();
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    let bind = res
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .find_map(|v| v.to_str().unwrap().strip_prefix("midgard_signup_bind="))
        .map(|v| v.split(';').next().unwrap().to_string())
        .expect("bind cookie");
    let (token, _) = link_and_code(&env, "steamy@cp.test");
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/auth/magic")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-midgardcp", "1")
        .header(header::COOKIE, format!("midgard_signup_bind={bind}"))
        .body(Body::from(json!({ "token": token }).to_string()))
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "10.9.9.8".parse().unwrap(),
        4000,
    )));
    let res = env.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let session = res
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .find_map(|v| v.to_str().unwrap().strip_prefix("midgard_session="))
        .map(|v| v.split(';').next().unwrap().to_string());
    let mut steamy = env.client();
    steamy.cookie = session;
    let b = steamy.get("/auth/session").await.1;
    assert_eq!(
        (
            &b["account"]["email_verified"],
            &b["account"]["display_name"]
        ),
        (&json!(true), &json!("Steamy")),
        "{b}"
    );
    let mut st2 = Browser::new();
    assert_eq!(st2.sign_in(&env, &idp, "steam", "login").await, "/me");
    assert_eq!(
        st2.session(&env).await["account"]["email"],
        "steamy@cp.test"
    );
    // Anna's sign-in mail signs her in to her own account, without Steam.
    let token = body
        .split("/magic#")
        .nth(1)
        .unwrap()
        .split_whitespace()
        .next()
        .unwrap();
    let (_, b) = env
        .client()
        .post("/auth/magic", json!({ "token": token }))
        .await;
    assert_eq!(b["account"]["email"], "anna@cp.test");
    // Mail sign-in needs a confirmed address; without one (and without a password), Steam is Steamy's only way in and
    // stays linked.
    sqlx::query("UPDATE account SET email_verified_at = NULL, password_hash = NULL WHERE email = 'steamy@cp.test'")
        .execute(&env.pg)
        .await
        .unwrap();
    let csrf = steamy.csrf.clone().unwrap();
    let (s, b) = steamy
        .send(
            Method::DELETE,
            "/me/identities/steam",
            None,
            &[("x-csrf-token", &csrf), ("origin", "http://cp.test")],
        )
        .await;
    assert_eq!(
        (s, &b["code"]),
        (StatusCode::CONFLICT, &json!("last_sign_in")),
        "{b}"
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM account_identity")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert_eq!(n, 4, "discord, google, apple, steam");

    // A session that still waits for the second factor cannot link or confirm: the password alone must not add a
    // way into a 2FA account.
    let mut mona = env
        .signup("mona@cp.test", "Mona", "mona password 1", true)
        .await;
    mona.enroll_totp().await;
    let mut half = env.client();
    let (_, b) = half
        .post(
            "/auth/login",
            json!({ "email": "mona@cp.test", "password": "mona password 1" }),
        )
        .await;
    assert_eq!(b["mfa_required"], true, "{b}");
    let mut hb = Browser::with_session(&half);
    for purpose in ["link", "reauth"] {
        let (_, to) = hb
            .go(
                &env,
                Method::GET,
                &format!("/oauth/discord/start?purpose={purpose}"),
                None,
            )
            .await;
        assert_eq!(
            to, "/login?oauth_error=not_signed_in&provider=discord",
            "{purpose}"
        );
    }
    // And `back` cannot leave the site, also not with a tab that browsers drop (`/\t/evil` → `//evil`).
    set(&|m| m.member = true);
    let mut evil = Browser::new();
    let (_, to) = evil
        .go(
            &env,
            Method::GET,
            "/oauth/discord/start?back=/%09/evil.example",
            None,
        )
        .await;
    let state: String = url::Url::parse(&to)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let (_, to) = evil
        .go(
            &env,
            Method::GET,
            &format!("/oauth/discord/callback?code=C&state={state}"),
            None,
        )
        .await;
    assert_eq!(to, "/me");
    env.drop().await;
}

/// Staff request with the CSRF token of `c`.
async fn staff_send(
    c: &mut Client,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let csrf = c.csrf.clone().unwrap();
    c.send(
        method,
        path,
        body,
        &[("x-csrf-token", &csrf), ("origin", "http://cp.test")],
    )
    .await
}

fn in_hours(h: i64) -> String {
    (time::OffsetDateTime::now_utc() + time::Duration::hours(h))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

#[tokio::test]
async fn seasons_rank_freeze_and_pay_each_reward_once() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        "[features]\nseasons = true\n",
        &format!("delivery = \"claim\"\ndata = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    sqlx::raw_sql(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES
           (2000001, 'p1', 'x', 'M', 'a@b.c', 0), (2000002, 'p2', 'x', 'F', 'a@b.c', 0), (2000003, 'gm', 'x', 'M', 'a@b.c', 99);
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`, `class`, `base_level`, `base_exp`) VALUES
           (150001, 2000001, 0, 'Alpha', 7, 99, 500), (150002, 2000002, 0, 'Beta', 4, 99, 100),
           (150003, 2000001, 1, 'Gamma', 1, 80, 0), (150004, 2000003, 0, 'Boss', 0, 255, 0);
         INSERT INTO `char_reg_num` (`char_id`, `key`, `index`, `value`) VALUES (150001, 'PvPKills', 0, 10), (150002, 'PvPKills', 0, 3);",
    )
    .execute(&env.my)
    .await
    .unwrap();
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    let link = |email: &'static str, game: i32| {
        let pg = env.pg.clone();
        async move {
            sqlx::query(
                "INSERT INTO game_account_link (account_id, realm_id, game_account_id, userid) \
                 SELECT id, 'hr', $2, 'x' FROM account WHERE email = $1",
            )
            .bind(email)
            .bind(game)
            .execute(&pg)
            .await
            .unwrap();
        }
    };
    link("anna@cp.test", 2000001).await;

    let body = |metric: &str, rewards: Value| {
        json!({ "realm": "hr", "name": "Season 1", "metric": metric, "starts_at": in_hours(-1),
                "ends_at": in_hours(24), "rewards": rewards })
    };
    let rewards = json!([
        { "from": 1, "to": 1, "reward": { "kind": "item", "nameid": 607, "amount": 5 } },
        { "from": 2, "to": 3, "reward": { "kind": "points", "currency": "event_points", "amount": 100 } }
    ]);
    // Staff only, and checked.
    assert_eq!(
        staff_send(
            &mut anna,
            Method::POST,
            "/admin/seasons",
            Some(body("base", rewards.clone()))
        )
        .await
        .1["code"],
        "not_staff"
    );
    for (b, code) in [
        (body("zeny", json!([])), "season_metric_unknown"),
        (
            json!({ "realm": "nope", "name": "x", "metric": "base", "starts_at": in_hours(-1), "ends_at": in_hours(1) }),
            "realm_unknown",
        ),
        (
            json!({ "realm": "hr", "name": "x", "metric": "base", "starts_at": in_hours(2), "ends_at": in_hours(1) }),
            "season_times_invalid",
        ),
        (
            body(
                "base",
                json!([{ "from": 1, "to": 3, "reward": { "kind": "points", "currency": "event_points", "amount": 1 } },
                             { "from": 3, "to": 4, "reward": { "kind": "points", "currency": "event_points", "amount": 1 } }]),
            ),
            "season_rewards_invalid",
        ),
        (
            body(
                "base",
                json!([{ "from": 1, "to": 1, "reward": { "kind": "item", "nameid": 999999, "amount": 1 } }]),
            ),
            "item_unknown",
        ),
    ] {
        let (s, r) = staff_send(&mut root, Method::POST, "/admin/seasons", Some(b)).await;
        assert_eq!(
            (s, r["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(code)),
            "{r}"
        );
    }
    // The MVP metric needs a realm that logs MVP kills; whether the rAthena tree under test does is up to its conf/import.
    // Only the refusal is checked here (a created extra season would change the counts below).
    let mvp_logged = midgard_yaml::conf::RealmSettings::read(std::path::Path::new(
        &std::env::var("RATHENA_DIR").unwrap(),
    ))
    .mvp_log;
    if !mvp_logged {
        let (s, r) = staff_send(
            &mut root,
            Method::POST,
            "/admin/seasons",
            Some(body("mvp", json!([]))),
        )
        .await;
        assert_eq!(
            (s, r["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("mvp_log_off")),
            "{r}"
        );
    }
    let (s, created) = staff_send(
        &mut root,
        Method::POST,
        "/admin/seasons",
        Some(body("base", rewards)),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{created}");
    let id = created["season"]["id"].as_i64().unwrap();
    assert_eq!(created["season"]["state"], "scheduled");

    // The job starts it; the ranking is live (GMs never take part).
    crate::api::seasons::run_once(&env.state).await;
    let (s, d) = anna.get(&format!("/seasons/{id}")).await;
    assert_eq!(
        (s, &d["season"]["state"]),
        (StatusCode::OK, &json!("running")),
        "{d}"
    );
    let names: Vec<&str> = d["standings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Alpha", "Beta", "Gamma"]);
    assert_eq!(d["standings"][0]["reward"]["nameid"], 607);
    assert!(d["standings"][2]["reward"]["amount"] == 100);
    assert_eq!(
        staff_send(
            &mut root,
            Method::PUT,
            &format!("/admin/seasons/{id}"),
            Some(body("base", json!([])))
        )
        .await
        .1["code"],
        "season_started"
    );

    // Ended by staff: frozen and paid – Alpha (anna) the item, Gamma (anna) points; Beta's account is not linked.
    let (s, f) = staff_send(
        &mut root,
        Method::POST,
        &format!("/admin/seasons/{id}/finish"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{f}");
    let payouts: Vec<(&str, &str)> = f["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["name"].as_str().unwrap(), r["payout"].as_str().unwrap()))
        .collect();
    assert_eq!(
        payouts,
        [("Alpha", "paid"), ("Beta", "waiting"), ("Gamma", "paid")]
    );
    let inbox = anna.get("/me/inbox").await.1;
    let season_items: Vec<&Value> = inbox
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["source"] == "season")
        .collect();
    assert_eq!(season_items.len(), 1, "{inbox}");
    assert_eq!(
        anna.get("/me/wallet").await.1["balances"][0]["balance"],
        100
    );

    // Later passes pay nothing twice; Beta is paid once the game account is linked.
    crate::api::seasons::run_once(&env.state).await;
    link("bob@cp.test", 2000002).await;
    crate::api::seasons::run_once(&env.state).await;
    crate::api::seasons::run_once(&env.state).await;
    assert_eq!(bob.get("/me/wallet").await.1["balances"][0]["balance"], 100);
    assert_eq!(
        anna.get("/me/wallet").await.1["balances"][0]["balance"],
        100
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM escrow_item WHERE source = 'season'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert_eq!(n, 1);
    // The result stays as it was at the end.
    sqlx::query("UPDATE `char` SET `base_level` = 200 WHERE `char_id` = 150003")
        .execute(&env.my)
        .await
        .unwrap();
    let d = anna.get(&format!("/seasons/{id}")).await.1;
    assert_eq!(
        (&d["standings"][2]["name"], &d["standings"][2]["value"]),
        (&json!("Gamma"), &json!(80))
    );
    assert_eq!(
        staff_send(
            &mut root,
            Method::DELETE,
            &format!("/admin/seasons/{id}"),
            None
        )
        .await
        .1["code"],
        "season_finished"
    );

    // PvP counts the kills made during the season (the baseline is taken at the start).
    let (_, p) = staff_send(
        &mut root,
        Method::POST,
        "/admin/seasons",
        Some(json!({ "realm": "hr", "name": "PvP", "metric": "pvp", "starts_at": in_hours(-1), "ends_at": in_hours(5) })),
    )
    .await;
    let pvp = p["season"]["id"].as_i64().unwrap();
    crate::api::seasons::run_once(&env.state).await;
    sqlx::raw_sql(
        "UPDATE `char_reg_num` SET `value` = `value` + 2 WHERE `char_id` = 150001;
         UPDATE `char_reg_num` SET `value` = `value` + 5 WHERE `char_id` = 150002;
         INSERT INTO `char_reg_num` (`char_id`, `key`, `index`, `value`) VALUES (150003, 'pvpkills', 0, 1);",
    )
    .execute(&env.my)
    .await
    .unwrap();
    let d = anna.get(&format!("/seasons/{pvp}")).await.1;
    let lines: Vec<(&str, i64)> = d["standings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["name"].as_str().unwrap(), e["value"].as_i64().unwrap()))
        .collect();
    assert_eq!(lines, [("Beta", 5), ("Alpha", 2), ("Gamma", 1)], "{d}");
    assert_eq!(
        staff_send(
            &mut root,
            Method::DELETE,
            &format!("/admin/seasons/{pvp}"),
            None
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        anna.get(&format!("/seasons/{pvp}")).await.0,
        StatusCode::NOT_FOUND
    );

    // Module off: no public pages (staff still sees the seasons).
    staff_send(
        &mut root,
        Method::PUT,
        "/admin/features",
        Some(json!({ "attendance": false, "seasons": false })),
    )
    .await;
    assert_eq!(anna.get("/seasons").await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        root.get("/admin/seasons").await.1.as_array().map(Vec::len),
        Some(2)
    );
    env.drop().await;
}

#[tokio::test]
async fn season_counts_mvp_kills_inside_its_window_and_ties_share_the_rank() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml("[features]\nseasons = true\n", "").await else {
        return;
    };
    let logs_sql = std::fs::read_to_string(format!("{rathena}/sql-files/logs.sql")).unwrap();
    sqlx::raw_sql(AssertSqlSafe(logs_sql))
        .execute(&env.my)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES (2000001, 'p1', 'x', 'M', 'a@b.c');
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`) VALUES (150001, 2000001, 0, 'Alpha'), (150002, 2000001, 1, 'Beta');
         INSERT INTO `mvplog` (`mvp_date`, `kill_char_id`, `monster_id`, `map`) VALUES
           (NOW() - INTERVAL 1 HOUR, 150001, 1038, 'x'), (NOW() - INTERVAL 2 HOUR, 150001, 1039, 'x'),
           (NOW() - INTERVAL 1 HOUR, 150002, 1038, 'x'), (NOW() - INTERVAL 30 MINUTE, 150002, 1039, 'x'),
           (NOW() - INTERVAL 3 DAY, 150001, 1038, 'x'), (NOW() - INTERVAL 3 DAY, 150001, 1038, 'x');",
    )
    .execute(&env.my)
    .await
    .unwrap();
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let (s, c) = staff_send(
        &mut root,
        Method::POST,
        "/admin/seasons",
        Some(json!({ "realm": "hr", "name": "MVP week", "metric": "mvp", "starts_at": in_hours(-24), "ends_at": in_hours(24),
                     "rewards": [{ "from": 1, "to": 1, "reward": { "kind": "points", "currency": "event_points", "amount": 50 } }] })),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{c}");
    let id = c["season"]["id"].as_i64().unwrap();
    crate::api::seasons::run_once(&env.state).await;
    let d = env.client().get(&format!("/seasons/{id}")).await.1;
    let lines: Vec<(&str, u64, i64, bool)> = d["standings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap(),
                e["rank"].as_u64().unwrap(),
                e["value"].as_i64().unwrap(),
                e["reward"].is_object(),
            )
        })
        .collect();
    assert_eq!(
        lines,
        [("Alpha", 1, 2, true), ("Beta", 1, 2, true)],
        "kills before the start do not count: {d}"
    );
    env.drop().await;
}

impl Client {
    /// The raw file as the body, as the browser's upload does.
    async fn upload_raw(
        &mut self,
        path: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1{path}"))
            .header(header::CONTENT_TYPE, content_type)
            .header("x-midgardcp", "1")
            .header("origin", "http://cp.test");
        if let Some(c) = &self.cookie {
            req = req.header(header::COOKIE, format!("midgard_session={c}"));
        }
        if let Some(t) = &self.csrf {
            req = req.header("x-csrf-token", t);
        }
        let mut req = req.body(Body::from(bytes)).unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            self.ip.parse().unwrap(),
            40000,
        )));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let body = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// A GET that answers bytes: (status, content type, body).
    async fn get_bytes(&self, path: &str) -> (StatusCode, String, Vec<u8>) {
        let mut req = Request::builder().uri(format!("/api/v1{path}"));
        if let Some(c) = &self.cookie {
            req = req.header(header::COOKIE, format!("midgard_session={c}"));
        }
        let mut req = req.body(Body::empty()).unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            self.ip.parse().unwrap(),
            40000,
        )));
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let ct = res
            .headers()
            .get(header::CONTENT_TYPE)
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        (
            status,
            ct,
            res.into_body().collect().await.unwrap().to_bytes().to_vec(),
        )
    }
}

fn test_png(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        w,
        h,
        image::Rgba([30, 120, 200, 255]),
    ))
    .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
    .unwrap();
    out
}

#[tokio::test]
async fn ticket_pictures_only_for_who_may_read_the_message() {
    let Some(env) = Env::with_toml("[features]\ntickets = true", "").await else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;

    // Upload: re-encoded to WebP, a draft only its uploader can see.
    let (s, up) = anna
        .upload_raw("/me/attachments", test_png(64, 48), "image/png")
        .await;
    assert_eq!(
        (s, &up["width"], &up["height"]),
        (StatusCode::CREATED, &json!(64), &json!(48)),
        "{up}"
    );
    let pic = up["id"].as_str().unwrap().to_string();
    let (s, ct, bytes) = anna.get_bytes(&format!("/attachments/{pic}")).await;
    assert_eq!((s, ct.as_str()), (StatusCode::OK, "image/webp"));
    assert_eq!(
        image::guess_format(&bytes).unwrap(),
        image::ImageFormat::WebP
    );
    assert_eq!(
        bob.get_bytes(&format!("/attachments/{pic}")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        env.client()
            .get_bytes(&format!("/attachments/{pic}"))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    // Not a picture, or too big.
    assert_eq!(
        anna.upload_raw("/me/attachments", b"%PDF-1.7".to_vec(), "image/png")
            .await
            .1["code"],
        "screenshot_invalid"
    );
    assert_eq!(
        anna.upload_raw("/me/attachments", test_png(5000, 2), "image/png")
            .await
            .1["code"],
        "screenshot_dimensions"
    );
    assert_eq!(
        anna.upload_raw("/me/attachments", vec![0; 5 * 1024 * 1024 + 1], "image/png")
            .await
            .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );

    // Sent with the ticket: bound to its message, in the thread.
    let (_, bob_up) = bob
        .upload_raw("/me/attachments", test_png(8, 8), "image/png")
        .await;
    let bob_pic = bob_up["id"].as_str().unwrap().to_string();
    let open = |atts: Value| json!({ "category": "bug", "subject": "Stuck in wall", "body": "See picture", "attachments": atts });
    assert_eq!(
        anna.post("/me/tickets", open(json!([bob_pic]))).await.1["code"],
        "attachment_invalid",
        "someone else's upload"
    );
    assert_eq!(
        anna.post("/me/tickets", open(json!(["nope"]))).await.1["code"],
        "attachment_invalid"
    );
    let (s, t) = anna.post("/me/tickets", open(json!([pic]))).await;
    assert_eq!(s, StatusCode::OK, "{t}");
    let id = t["id"].as_i64().unwrap();
    let (_, d) = anna.get(&format!("/me/tickets/{id}")).await;
    assert_eq!(d["messages"][0]["attachments"][0]["id"], pic.as_str());
    // Sent once: it cannot be attached again, nor deleted as a draft.
    assert_eq!(
        anna.post(
            &format!("/me/tickets/{id}/messages"),
            json!({ "body": "again", "attachments": [pic] })
        )
        .await
        .1["code"],
        "attachment_invalid"
    );
    let csrf = anna.csrf.clone().unwrap();
    assert_eq!(
        anna.send(
            Method::DELETE,
            &format!("/me/attachments/{pic}"),
            None,
            &[("x-csrf-token", &csrf), ("origin", "http://cp.test")]
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    // Readers: the player and staff; not another player.
    assert_eq!(
        bob.get_bytes(&format!("/attachments/{pic}")).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        root.get_bytes(&format!("/attachments/{pic}")).await.0,
        StatusCode::OK
    );

    // A picture in a staff note stays with the team.
    let (_, note_up) = root
        .upload_raw("/me/attachments", test_png(10, 10), "image/png")
        .await;
    let note_pic = note_up["id"].as_str().unwrap().to_string();
    let rcsrf = root.csrf.clone().unwrap();
    let (s, b) = root
        .send(
            Method::POST,
            &format!("/admin/tickets/{id}/messages"),
            Some(json!({ "body": "logs", "internal": true, "attachments": [note_pic] })),
            &[("x-csrf-token", &rcsrf), ("origin", "http://cp.test")],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    assert_eq!(
        anna.get_bytes(&format!("/attachments/{note_pic}")).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, d) = anna.get(&format!("/me/tickets/{id}")).await;
    assert_eq!(
        d["messages"].as_array().unwrap().len(),
        1,
        "the note is not in the player's thread"
    );
    let (_, d) = root.get(&format!("/admin/tickets/{id}")).await;
    assert_eq!(d["messages"][1]["attachments"][0]["id"], note_pic.as_str());

    // At most 10 unsent pictures; old drafts are cleaned up.
    let mut drafts = Vec::new();
    for _ in 0..10 {
        let (s, b) = bob
            .upload_raw("/me/attachments", test_png(4, 4), "image/png")
            .await;
        if s == StatusCode::CONFLICT {
            assert_eq!(b["code"], "attachment_limit");
            break;
        }
        drafts.push(b["id"].as_str().unwrap().to_string());
    }
    assert_eq!(drafts.len(), 9, "bob had one draft already");
    sqlx::query("UPDATE ticket_attachment SET created_at = now() - interval '2 days' WHERE message_id IS NULL")
        .execute(&env.pg)
        .await
        .unwrap();
    assert_eq!(
        midgard_store::tickets::clean_drafts(&env.pg, 24)
            .await
            .unwrap(),
        10
    );
    assert_eq!(
        root.get_bytes(&format!("/attachments/{pic}")).await.0,
        StatusCode::OK,
        "sent pictures stay"
    );

    // The data export carries the player's pictures.
    let (s, export) = anna.get("/me/export").await;
    assert_eq!(s, StatusCode::OK, "{export}");
    let data = export["tickets"][0]["messages"][0]["attachments"][0]["data_base64"]
        .as_str()
        .unwrap();
    assert!(data.len() > 20 && !data.contains('\n'));
    env.drop().await;
}

#[tokio::test]
async fn shop_cosmetics_policy_purchase_limits_and_refund() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let Some(env) = Env::with_toml(
        "",
        &format!("delivery = \"claim\"\ndata = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", false)
        .await;

    // Off by default.
    assert_eq!(anna.get("/shop").await.0, StatusCode::NOT_FOUND);
    assert_eq!(anna.get("/me/shop").await.0, StatusCode::NOT_FOUND);
    let (s, b) = root
        .send(
            Method::PUT,
            "/admin/features",
            Some(json!({ "attendance": false, "shop": true })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!((s, &b["current"]["shop"]), (StatusCode::OK, &json!(true)));
    assert_eq!(anna.get("/admin/shop").await.1["code"], "not_staff");

    // Cosmetics only by default: a potion or a stack of headgear is refused.
    let (_, shop) = root.get("/admin/shop").await;
    assert_eq!(shop["settings"]["policy"], "cosmetic");
    let product = |nameid: u32, amount: u32, currency: &str, price: i64| {
        json!({ "name": "Sphinx Helm", "category": "Costume", "items": [{ "nameid": nameid, "amount": amount }],
                "currency": currency, "price": price, "per_account": 2 })
    };
    for (body, code) in [
        (product(501, 1, "credits", 10), "item_not_cosmetic"),
        (product(19501, 2, "credits", 10), "item_not_stackable"),
        (product(99_999_999, 1, "credits", 10), "item_unknown"),
        (product(19501, 1, "gold", 10), "currency_unknown"),
        (product(19501, 1, "credits", 0), "price_invalid"),
        (
            json!({ "name": " ", "items": [], "currency": "credits", "price": 1 }),
            "product_name_invalid",
        ),
    ] {
        let (s, b) = root.post("/admin/shop/products", body).await;
        assert_eq!(
            (s, b["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(code)),
            "{b}"
        );
    }
    let (s, b) = root
        .post("/admin/shop/products", product(19501, 1, "credits", 100))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let helm = b["id"].as_str().unwrap().to_string();
    let (_, shop) = anna.get("/shop").await;
    assert_eq!(
        shop["products"][0]["items"][0]["name"], "T Spinx Helm",
        "{shop}"
    );

    // Buying: money first, verified e-mail, one purchase per key, at most two per account.
    let buy = |key: &str| json!({ "product_id": helm, "key": key });
    let k1 = uuid::Uuid::now_v7().to_string();
    assert_eq!(
        anna.post("/me/shop/buy", buy(&k1)).await.1["code"],
        "insufficient_funds"
    );
    let anna_id: uuid::Uuid = account_id(&env, "anna@cp.test").await.parse().unwrap();
    midgard_store::ledger::post(
        &env.pg,
        &midgard_store::ledger::Posting {
            account_id: anna_id,
            currency: "credits",
            amount: 250,
            reason: "test",
            ref_type: None,
            ref_id: None,
            idem_key: None,
            created_by: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        bob.post("/me/shop/buy", buy(&k1)).await.1["code"],
        "email_not_verified"
    );
    let (s, first) = anna.post("/me/shop/buy", buy(&k1)).await;
    assert_eq!(
        (s, &first["balance"], &first["again"]),
        (StatusCode::OK, &json!(150), &json!(false)),
        "{first}"
    );
    let (_, again) = anna.post("/me/shop/buy", buy(&k1)).await;
    assert_eq!(
        (&again["order_id"], &again["again"]),
        (&first["order_id"], &json!(true))
    );
    let k2 = uuid::Uuid::now_v7().to_string();
    assert_eq!(anna.post("/me/shop/buy", buy(&k2)).await.1["balance"], 50);
    let k3 = uuid::Uuid::now_v7().to_string();
    assert_eq!(
        anna.post("/me/shop/buy", buy(&k3)).await.1["code"],
        "purchase_limit"
    );
    assert_eq!(
        anna.post("/me/shop/buy", json!({ "product_id": helm, "key": "x" }))
            .await
            .1["code"],
        "key_invalid"
    );
    let (_, inbox) = anna.get("/me/inbox").await;
    let shop_items: Vec<&Value> = inbox
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["source"] == "shop")
        .collect();
    assert_eq!(shop_items.len(), 2, "{inbox}");
    assert!(
        shop_items
            .iter()
            .all(|e| e["nameid"] == 19501 && e["state"] == "pending")
    );
    let (_, mine) = anna.get("/me/shop").await;
    assert_eq!(mine["bought"][0]["count"], 2);
    assert_eq!(mine["orders"].as_array().unwrap().len(), 2);
    assert_eq!(
        mine["balances"],
        json!([{ "currency": "credits", "balance": 50 }])
    );

    // Policy `any` allows the potion; back to `cosmetic`, it disappears from the shop and cannot be bought.
    let (s, _) = root
        .send(
            Method::PUT,
            "/admin/shop/settings",
            Some(json!({ "policy": "any" })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, b) = root
        .post("/admin/shop/products", product(501, 5, "credits", 10))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    let potion = b["id"].as_str().unwrap().to_string();
    assert_eq!(
        anna.get("/shop").await.1["products"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    root.send(
        Method::PUT,
        "/admin/shop/settings",
        Some(json!({ "policy": "cosmetic" })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    assert_eq!(
        anna.get("/shop").await.1["products"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (_, shop) = root.get("/admin/shop").await;
    let p = shop["products"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == potion.as_str())
        .unwrap();
    assert_eq!(
        (&p["blocked"], &p["on_sale"]),
        (&json!(true), &json!(false))
    );
    let k4 = uuid::Uuid::now_v7().to_string();
    assert_eq!(
        anna.post("/me/shop/buy", json!({ "product_id": potion, "key": k4 }))
            .await
            .1["code"],
        "product_not_on_sale"
    );

    // Refund by staff only, with a reason, once; the items leave the inbox and the limit frees up.
    let order = first["order_id"].as_str().unwrap().to_string();
    let refund = format!("/admin/shop/orders/{order}/refund");
    assert_eq!(
        anna.post(&refund, json!({ "reason": "please" })).await.1["code"],
        "not_staff"
    );
    assert_eq!(
        root.post(&refund, json!({ "reason": "x" })).await.1["code"],
        "reason_invalid"
    );
    let (s, b) = root
        .post(&refund, json!({ "reason": "bought twice by mistake" }))
        .await;
    assert_eq!((s, &b["balance"]), (StatusCode::OK, &json!(150)), "{b}");
    assert_eq!(
        root.post(&refund, json!({ "reason": "again please" }))
            .await
            .1["code"],
        "already_refunded"
    );
    let (_, inbox) = anna.get("/me/inbox").await;
    assert_eq!(
        inbox
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["state"] == "revoked")
            .count(),
        1,
        "{inbox}"
    );
    let k5 = uuid::Uuid::now_v7().to_string();
    assert_eq!(anna.post("/me/shop/buy", buy(&k5)).await.0, StatusCode::OK);
    let (_, orders) = root.get("/admin/shop/orders").await;
    assert_eq!(orders.as_array().unwrap().len(), 3);
    assert_eq!(orders[2]["display_name"], "Anna");
    assert!(orders[2]["refunded_at"].is_string());
    let audited: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit_log WHERE action = 'shop.order_refunded'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(audited, 1);

    // Bought products can only be switched off.
    let del = |id: &str| format!("/admin/shop/products/{id}");
    assert_eq!(
        root.send(
            Method::DELETE,
            &del(&helm),
            None,
            &[("x-csrf-token", &csrf)]
        )
        .await
        .1["code"],
        "product_has_orders"
    );
    assert_eq!(
        root.send(
            Method::DELETE,
            &del(&potion),
            None,
            &[("x-csrf-token", &csrf)]
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    env.drop().await;
}

#[derive(Default)]
struct FakeStripe {
    sessions: std::collections::HashMap<String, Value>,
    charges: std::collections::HashMap<String, Value>,
    disputes: std::collections::HashMap<String, Value>,
    /// Idempotency key and form of every session created.
    created: Vec<(String, std::collections::HashMap<String, String>)>,
}

async fn fake_stripe() -> (String, Arc<std::sync::Mutex<FakeStripe>>) {
    use axum::extract::Path as P;
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    let state: Arc<std::sync::Mutex<FakeStripe>> = Arc::default();
    let authed = |h: &axum::http::HeaderMap| {
        h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) == Some("Bearer sk_test_x")
    };
    let lookup =
        |s: Arc<std::sync::Mutex<FakeStripe>>,
         pick: fn(&FakeStripe) -> &std::collections::HashMap<String, Value>| {
            move |h: axum::http::HeaderMap, P(id): P<String>| async move {
                if !authed(&h) {
                    return (StatusCode::UNAUTHORIZED, axum::Json(json!({}))).into_response();
                }
                match pick(&s.lock().unwrap()).get(&id) {
                    Some(v) => axum::Json(v.clone()).into_response(),
                    None => (StatusCode::NOT_FOUND, axum::Json(json!({}))).into_response(),
                }
            }
        };
    let app = axum::Router::new()
        .route(
            "/v1/checkout/sessions",
            post({
                let s = state.clone();
                move |h: axum::http::HeaderMap, body: String| async move {
                    assert!(authed(&h));
                    let form: std::collections::HashMap<String, String> =
                        serde_urlencoded::from_str(&body).unwrap();
                    let key = h["idempotency-key"].to_str().unwrap().to_string();
                    let mut st = s.lock().unwrap();
                    let id = format!("cs_test_{}", st.created.len() + 1);
                    st.sessions.insert(
                        id.clone(),
                        json!({ "id": id, "payment_status": "unpaid", "status": "open",
                                "amount_total": form["line_items[0][price_data][unit_amount]"].parse::<i64>().unwrap(),
                                "currency": form["line_items[0][price_data][currency]"],
                                "client_reference_id": form["client_reference_id"], "payment_intent": null }),
                    );
                    st.created.push((key, form));
                    axum::Json(json!({ "id": id, "url": format!("https://checkout.stripe.test/c/pay/{id}") }))
                }
            }),
        )
        .route("/v1/checkout/sessions/{id}", get(lookup(state.clone(), |f| &f.sessions)))
        .route("/v1/charges/{id}", get(lookup(state.clone(), |f| &f.charges)))
        .route("/v1/disputes/{id}", get(lookup(state.clone(), |f| &f.disputes)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}"), state)
}

/// Delivers a Stripe event as Stripe does: signed with the endpoint secret at time `t`.
async fn stripe_event(
    env: &Env,
    secret: &str,
    t: i64,
    kind: &str,
    id: &str,
    object: &str,
) -> StatusCode {
    use hmac::{Hmac, KeyInit, Mac};
    let body = json!({ "id": id, "object": "event", "type": kind, "data": { "object": { "id": object } } }).to_string();
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(format!("{t}.{body}").as_bytes());
    let sig = hex::encode(mac.finalize().into_bytes());
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/hooks/stripe")
        .header(header::CONTENT_TYPE, "application/json")
        .header("stripe-signature", format!("t={t},v1={sig}"))
        .body(Body::from(body))
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "54.187.174.169".parse().unwrap(),
        443,
    )));
    env.app.clone().oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn donations_credit_once_from_any_path_and_follow_refunds_and_chargebacks() {
    let (base, stripe) = fake_stripe().await;
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str, text: &str| {
        let p = dir.path().join(name);
        std::fs::write(&p, text).unwrap();
        p.display().to_string()
    };
    let (key, hook) = (file("k", "sk_test_x"), file("w", "whsec_test"));
    let extra = format!(
        "[donations.stripe]\nsecret_key_file = \"{key}\"\nwebhook_secret_file = \"{hook}\"\nendpoint_base = \"{base}\"\n"
    );
    let Some(env) = Env::with_toml(&extra, "").await else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", false)
        .await;
    let now = || time::OffsetDateTime::now_utc().unix_timestamp();

    // Off by default: no page, no webhook.
    assert_eq!(anna.get("/donations").await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        stripe_event(
            &env,
            "whsec_test",
            now(),
            "checkout.session.completed",
            "evt_0",
            "cs_x"
        )
        .await,
        StatusCode::NOT_FOUND
    );
    root.send(
        Method::PUT,
        "/admin/features",
        Some(json!({ "attendance": false, "donations": true })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    let (_, info) = anna.get("/donations").await;
    assert_eq!(info["providers"], json!(["stripe"]), "{info}");

    // Packages are checked.
    let pkg = |id: &str, amount: i64, credits: i64| json!({ "id": id, "amount": amount, "credits": credits });
    for (body, code) in [
        (
            json!({ "currency": "EURO", "packages": [pkg("a", 500, 5)] }),
            "currency_invalid",
        ),
        (
            json!({ "currency": "eur", "packages": [pkg("a", 10, 5)] }),
            "price_invalid",
        ),
        (
            json!({ "currency": "eur", "packages": [pkg("a", 500, 5), pkg("a", 600, 6)] }),
            "package_id_invalid",
        ),
        (
            json!({ "currency": "eur", "packages": [] }),
            "packages_invalid",
        ),
        (
            json!({ "currency": "eur", "packages": [{ "id": "a", "amount": 500, "credits": 5, "icon": "../x" }] }),
            "icon_invalid",
        ),
    ] {
        let (_, b) = root
            .send(
                Method::PUT,
                "/admin/donations",
                Some(body),
                &[("x-csrf-token", &csrf)],
            )
            .await;
        assert_eq!(b["code"], code);
    }
    let (s, b) = root
        .send(
            Method::PUT,
            "/admin/donations",
            Some(json!({ "currency": "eur", "packages": [pkg("p10", 1000, 500)], "notice": "Danke!" })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        b["providers"][0]["webhook_url"],
        "http://cp.test/hooks/stripe"
    );

    // Checkout: verified accounts, known packages; the session points back to the payment.
    assert_eq!(
        bob.post("/me/donations/checkout", json!({ "package": "p10" }))
            .await
            .1["code"],
        "email_not_verified"
    );
    assert_eq!(
        anna.post("/me/donations/checkout", json!({ "package": "nope" }))
            .await
            .1["code"],
        "package_unknown"
    );
    let (s, c) = anna
        .post("/me/donations/checkout", json!({ "package": "p10" }))
        .await;
    assert_eq!(
        (s, c["url"].as_str()),
        (
            StatusCode::OK,
            Some("https://checkout.stripe.test/c/pay/cs_test_1")
        ),
        "{c}"
    );
    let (idem, form) = stripe.lock().unwrap().created[0].clone();
    assert_eq!(
        form["client_reference_id"], idem,
        "the payment id is the idempotency key"
    );
    assert_eq!(
        (
            form["line_items[0][price_data][unit_amount]"].as_str(),
            form["line_items[0][price_data][currency]"].as_str()
        ),
        ("1000", "eur")
    );
    assert_eq!(
        form["success_url"],
        "http://cp.test/donate?session_id={CHECKOUT_SESSION_ID}"
    );

    let anna_id: uuid::Uuid = account_id(&env, "anna@cp.test").await.parse().unwrap();
    let credits = || async {
        midgard_store::ledger::balances(&env.pg, anna_id)
            .await
            .unwrap()
            .into_iter()
            .find(|(c, _)| c == "credits")
            .map_or(0, |(_, b)| b)
    };
    let pay = |id: &str, amount: i64, pi: &str| {
        let mut st = stripe.lock().unwrap();
        let s = st.sessions.get_mut(id).unwrap();
        s["payment_status"] = json!("paid");
        s["status"] = json!("complete");
        s["amount_total"] = json!(amount);
        s["payment_intent"] = json!(pi);
    };

    // Not paid yet: nothing. Forged or stale signatures: refused.
    assert_eq!(
        stripe_event(
            &env,
            "whsec_test",
            now(),
            "checkout.session.completed",
            "evt_1",
            "cs_test_1"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(credits().await, 0);
    pay("cs_test_1", 1000, "pi_1");
    assert_eq!(
        stripe_event(
            &env,
            "whsec_evil",
            now(),
            "checkout.session.completed",
            "evt_1",
            "cs_test_1"
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        stripe_event(
            &env,
            "whsec_test",
            now() - 600,
            "checkout.session.completed",
            "evt_1",
            "cs_test_1"
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(credits().await, 0);

    // Paid: credited once, whatever arrives how often.
    let mut deliveries = Vec::new();
    for i in 0..10 {
        let kind = if i % 2 == 0 {
            "checkout.session.completed"
        } else {
            "checkout.session.async_payment_succeeded"
        };
        deliveries.push(stripe_event(
            &env,
            "whsec_test",
            now(),
            kind,
            if i % 2 == 0 { "evt_1" } else { "evt_2" },
            "cs_test_1",
        ));
    }
    for d in futures_util::future::join_all(deliveries).await {
        assert_eq!(d, StatusCode::OK);
    }
    let (s, back) = anna
        .post("/me/donations/return", json!({ "session_id": "cs_test_1" }))
        .await;
    assert_eq!(
        (s, &back["state"], &back["credits"]),
        (StatusCode::OK, &json!("paid"), &json!(500)),
        "{back}"
    );
    assert_eq!(credits().await, 500);
    assert_eq!(
        bob.post("/me/donations/return", json!({ "session_id": "cs_test_1" }))
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    // A session that does not match its payment (other amount) books nothing.
    anna.post("/me/donations/checkout", json!({ "package": "p10" }))
        .await;
    pay("cs_test_2", 1, "pi_2");
    assert_eq!(
        stripe_event(
            &env,
            "whsec_test",
            now(),
            "checkout.session.completed",
            "evt_3",
            "cs_test_2"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(credits().await, 500);

    // No webhook at all: the reconciler asks Stripe.
    anna.post("/me/donations/checkout", json!({ "package": "p10" }))
        .await;
    pay("cs_test_3", 1000, "pi_3");
    super::donations::run_once(&env.state).await;
    assert_eq!(credits().await, 1000);

    // Half of the first refunded: 250 back. A chargeback on the third withholds 500 until it is won.
    stripe.lock().unwrap().charges.insert(
        "ch_1".into(),
        json!({ "id": "ch_1", "payment_intent": "pi_1", "amount_refunded": 500 }),
    );
    assert_eq!(
        stripe_event(
            &env,
            "whsec_test",
            now(),
            "charge.refunded",
            "evt_4",
            "ch_1"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        stripe_event(
            &env,
            "whsec_test",
            now(),
            "charge.refunded",
            "evt_4",
            "ch_1"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(credits().await, 750);
    stripe.lock().unwrap().disputes.insert(
        "dp_1".into(),
        json!({ "id": "dp_1", "payment_intent": "pi_3", "status": "needs_response" }),
    );
    assert_eq!(
        stripe_event(
            &env,
            "whsec_test",
            now(),
            "charge.dispute.created",
            "evt_5",
            "dp_1"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(credits().await, 250);
    stripe.lock().unwrap().disputes.get_mut("dp_1").unwrap()["status"] = json!("won");
    assert_eq!(
        stripe_event(
            &env,
            "whsec_test",
            now(),
            "charge.dispute.closed",
            "evt_6",
            "dp_1"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(credits().await, 750);

    // Stripe's API unreachable: 503, so Stripe tries again.
    stripe.lock().unwrap().charges.clear();
    assert_eq!(
        stripe_event(
            &env,
            "whsec_test",
            now(),
            "charge.refunded",
            "evt_7",
            "ch_1"
        )
        .await,
        StatusCode::SERVICE_UNAVAILABLE
    );

    let (_, mine) = anna.get("/me/donations").await;
    assert_eq!(
        mine.as_array()
            .unwrap()
            .iter()
            .filter(|p| p["state"] == "paid")
            .count(),
        2,
        "{mine}"
    );
    let (_, flagged) = root.get("/admin/donations/payments?flagged=true").await;
    assert_eq!(flagged.as_array().unwrap().len(), 2, "{flagged}");
    assert!(
        midgard_store::ledger::mismatches(&env.pg)
            .await
            .unwrap()
            .is_empty()
    );
    env.drop().await;
}

#[derive(Default)]
struct FakePayPal {
    orders: std::collections::HashMap<String, Value>,
    /// Capture status and amount the next capture gets (default: COMPLETED, the order's amount).
    next_capture: Option<(String, String)>,
    captures: std::collections::HashMap<String, Value>,
    refunds: std::collections::HashMap<String, Value>,
    disputes: std::collections::HashMap<String, Value>,
    request_ids: Vec<String>,
    token_requests: usize,
    capture_calls: usize,
}

impl FakePayPal {
    fn approve(&mut self, id: &str) {
        self.orders.get_mut(id).unwrap()["status"] = json!("APPROVED");
    }
    fn set_capture(&mut self, order: &str, status: &str) {
        let o = self.orders.get_mut(order).unwrap();
        let c = &mut o["purchase_units"][0]["payments"]["captures"][0];
        c["status"] = json!(status);
        let id = c["id"].as_str().unwrap().to_string();
        let c = c.clone();
        self.captures.insert(id, c);
    }
}

async fn fake_paypal() -> (String, Arc<std::sync::Mutex<FakePayPal>>) {
    use axum::extract::Path as P;
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    let state: Arc<std::sync::Mutex<FakePayPal>> = Arc::default();
    let bearer = |h: &axum::http::HeaderMap| {
        h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) == Some("Bearer A1")
    };
    let get_from =
        |s: Arc<std::sync::Mutex<FakePayPal>>,
         pick: fn(&FakePayPal) -> &std::collections::HashMap<String, Value>| {
            move |h: axum::http::HeaderMap, P(id): P<String>| async move {
                assert!(bearer(&h));
                match pick(&s.lock().unwrap()).get(&id) {
                    Some(v) => axum::Json(v.clone()).into_response(),
                    None => (StatusCode::NOT_FOUND, axum::Json(json!({}))).into_response(),
                }
            }
        };
    let app = axum::Router::new()
        .route(
            "/v1/oauth2/token",
            post({
                let s = state.clone();
                move |h: axum::http::HeaderMap, body: String| async move {
                    use base64::Engine;
                    let basic = base64::engine::general_purpose::STANDARD.encode("cid:pp-secret");
                    assert_eq!(h[header::AUTHORIZATION].to_str().unwrap(), format!("Basic {basic}"));
                    assert_eq!(body, "grant_type=client_credentials");
                    s.lock().unwrap().token_requests += 1;
                    axum::Json(json!({ "access_token": "A1", "token_type": "Bearer", "expires_in": 32400 }))
                }
            }),
        )
        .route(
            "/v2/checkout/orders",
            post({
                let s = state.clone();
                move |h: axum::http::HeaderMap, axum::Json(b): axum::Json<Value>| async move {
                    assert!(bearer(&h));
                    let mut st = s.lock().unwrap();
                    st.request_ids.push(h["paypal-request-id"].to_str().unwrap().to_string());
                    let id = format!("ORDER-{}", st.orders.len() + 1);
                    let unit = b["purchase_units"][0].clone();
                    st.orders.insert(
                        id.clone(),
                        json!({ "id": id, "status": "PAYER_ACTION_REQUIRED", "purchase_units": [unit], "request": b }),
                    );
                    axum::Json(json!({ "id": id, "status": "PAYER_ACTION_REQUIRED", "links": [
                        { "rel": "self", "href": format!("https://api-m.sandbox.paypal.com/v2/checkout/orders/{id}") },
                        { "rel": "payer-action", "href": format!("https://www.sandbox.paypal.com/checkoutnow?token={id}") }] }))
                }
            }),
        )
        .route("/v2/checkout/orders/{id}", get(get_from(state.clone(), |f| &f.orders)))
        .route(
            "/v2/checkout/orders/{id}/capture",
            post({
                let s = state.clone();
                move |h: axum::http::HeaderMap, P(id): P<String>| async move {
                    assert!(bearer(&h));
                    let mut st = s.lock().unwrap();
                    st.capture_calls += 1;
                    let n = st.captures.len() + 1;
                    let next = st.next_capture.take();
                    let o = st.orders.get_mut(&id).unwrap();
                    match o["status"].as_str().unwrap() {
                        "APPROVED" => {}
                        "COMPLETED" => {
                            return (StatusCode::UNPROCESSABLE_ENTITY,
                                axum::Json(json!({ "name": "UNPROCESSABLE_ENTITY", "details": [{ "issue": "ORDER_ALREADY_CAPTURED" }] }))).into_response();
                        }
                        _ => {
                            return (StatusCode::UNPROCESSABLE_ENTITY,
                                axum::Json(json!({ "details": [{ "issue": "PAYER_ACTION_REQUIRED" }] }))).into_response();
                        }
                    }
                    let (status, value) = next.unwrap_or_else(|| ("COMPLETED".into(), o["purchase_units"][0]["amount"]["value"].as_str().unwrap().into()));
                    let capture = json!({ "id": format!("CAP-{n}"), "status": status,
                        "amount": { "currency_code": o["purchase_units"][0]["amount"]["currency_code"], "value": value },
                        "supplementary_data": { "related_ids": { "order_id": id } } });
                    o["status"] = json!("COMPLETED");
                    o["purchase_units"][0]["payments"] = json!({ "captures": [capture.clone()] });
                    let o = o.clone();
                    st.captures.insert(format!("CAP-{n}"), capture);
                    (StatusCode::CREATED, axum::Json(o)).into_response()
                }
            }),
        )
        .route("/v2/payments/captures/{id}", get(get_from(state.clone(), |f| &f.captures)))
        .route("/v2/payments/refunds/{id}", get(get_from(state.clone(), |f| &f.refunds)))
        .route("/v1/customer/disputes/{id}", get(get_from(state.clone(), |f| &f.disputes)))
        .route(
            "/v1/notifications/verify-webhook-signature",
            post(move |h: axum::http::HeaderMap, body: String| async move {
                assert!(bearer(&h));
                let v: Value = serde_json::from_str(&body).unwrap();
                // The event must come back exactly as delivered: its raw text is part of the request.
                let raw = v["transmission_id"].as_str().unwrap().strip_prefix("raw:").unwrap_or_default().to_string();
                let unchanged = body.contains(&raw);
                let ok = v["transmission_sig"] == "good" && v["webhook_id"] == "WH-1" && v["auth_algo"] == "SHA256withRSA" && unchanged;
                axum::Json(json!({ "verification_status": if ok { "SUCCESS" } else { "FAILURE" } }))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}"), state)
}

async fn paypal_checkout(c: &mut Client) -> (StatusCode, Value) {
    c.post(
        "/me/donations/checkout",
        json!({ "package": "p10", "provider": "paypal" }),
    )
    .await
}

/// Delivers a PayPal event; `sig` "good" passes the fake's check. The raw body (with odd spacing that re-serialising
/// would lose) rides in the transmission id, so the fake can tell whether it came back unchanged.
async fn paypal_event(env: &Env, sig: &str, id: &str, kind: &str, resource: Value) -> StatusCode {
    let body =
        format!("{{ \"id\" : \"{id}\", \"event_type\":\"{kind}\",  \"resource\": {resource} }}");
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/hooks/paypal")
        .header(header::CONTENT_TYPE, "application/json")
        .header("paypal-auth-algo", "SHA256withRSA")
        .header(
            "paypal-cert-url",
            "https://api.sandbox.paypal.com/v1/notifications/certs/CERT-1",
        )
        .header("paypal-transmission-id", format!("raw:{body}"))
        .header("paypal-transmission-sig", sig)
        .header("paypal-transmission-time", "2026-11-27T08:00:00Z")
        .body(Body::from(body))
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "173.0.80.1".parse().unwrap(),
        443,
    )));
    env.app.clone().oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn paypal_orders_are_captured_and_credited_once_and_follow_refunds_and_disputes() {
    let (base, pp) = fake_paypal().await;
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join("s");
    std::fs::write(&secret, "pp-secret").unwrap();
    let extra = format!(
        "[donations.paypal]\nclient_id = \"cid\"\nclient_secret_file = \"{}\"\nwebhook_id = \"WH-1\"\nendpoint_base = \"{base}\"\n",
        secret.display()
    );
    let Some(env) = Env::with_toml(&extra, "").await else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    root.send(
        Method::PUT,
        "/admin/features",
        Some(json!({ "attendance": false, "donations": true })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    root.send(
        Method::PUT,
        "/admin/donations",
        Some(json!({ "currency": "eur", "packages": [{ "id": "p10", "amount": 1000, "credits": 500 }] })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    assert_eq!(
        anna.get("/donations").await.1["providers"],
        json!(["paypal"])
    );
    let anna_id: uuid::Uuid = account_id(&env, "anna@cp.test").await.parse().unwrap();
    let credits = || async {
        midgard_store::ledger::balances(&env.pg, anna_id)
            .await
            .unwrap()
            .into_iter()
            .find(|(c, _)| c == "credits")
            .map_or(0, |(_, b)| b)
    };

    // The order: payment id as request id and reference, amount as PayPal writes it, no shipping.
    let (s, c) = paypal_checkout(&mut anna).await;
    assert_eq!(
        (s, c["url"].as_str()),
        (
            StatusCode::OK,
            Some("https://www.sandbox.paypal.com/checkoutnow?token=ORDER-1")
        ),
        "{c}"
    );
    {
        let st = pp.lock().unwrap();
        let req = &st.orders["ORDER-1"]["request"];
        assert_eq!(req["intent"], "CAPTURE");
        assert_eq!(
            req["purchase_units"][0]["amount"],
            json!({ "currency_code": "EUR", "value": "10.00" })
        );
        assert_eq!(
            req["purchase_units"][0]["custom_id"].as_str(),
            Some(st.request_ids[0].as_str())
        );
        assert_eq!(
            req["payment_source"]["paypal"]["experience_context"]["return_url"],
            "http://cp.test/donate?provider=paypal"
        );
    }

    // Back before approving: nothing. A delivery PayPal does not confirm: refused, nothing captured.
    let back = |token: &str| json!({ "session_id": token, "provider": "paypal" });
    assert_eq!(
        anna.post("/me/donations/return", back("ORDER-1")).await.1["state"],
        "created"
    );
    pp.lock().unwrap().approve("ORDER-1");
    assert_eq!(
        paypal_event(
            &env,
            "forged",
            "WH-A",
            "CHECKOUT.ORDER.APPROVED",
            json!({ "id": "ORDER-1" })
        )
        .await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!((credits().await, pp.lock().unwrap().capture_calls), (0, 0));

    // Approved: captured once and credited once, however often it is reported.
    assert_eq!(
        paypal_event(
            &env,
            "good",
            "WH-A",
            "CHECKOUT.ORDER.APPROVED",
            json!({ "id": "ORDER-1" })
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(credits().await, 500);
    assert_eq!(
        paypal_event(
            &env,
            "good",
            "WH-A",
            "CHECKOUT.ORDER.APPROVED",
            json!({ "id": "ORDER-1" })
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        paypal_event(
            &env,
            "good",
            "WH-B",
            "PAYMENT.CAPTURE.COMPLETED",
            json!({ "id": "CAP-1" })
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        anna.post("/me/donations/return", back("ORDER-1")).await.1["state"],
        "paid"
    );
    assert_eq!(
        (credits().await, pp.lock().unwrap().capture_calls),
        (500, 1)
    );

    // Ten deliveries at once for a second order: one capture wins, the others read it; credited once.
    paypal_checkout(&mut anna).await;
    pp.lock().unwrap().approve("ORDER-2");
    let deliveries: Vec<_> = (0..10)
        .map(|i| {
            paypal_event(
                &env,
                "good",
                if i % 2 == 0 { "WH-C" } else { "WH-D" },
                "CHECKOUT.ORDER.APPROVED",
                json!({ "id": "ORDER-2" }),
            )
        })
        .collect();
    for d in futures_util::future::join_all(deliveries).await {
        assert_eq!(d, StatusCode::OK);
    }
    assert_eq!(credits().await, 1000);

    // A capture of another amount is not credited.
    paypal_checkout(&mut anna).await;
    {
        let mut st = pp.lock().unwrap();
        st.approve("ORDER-3");
        st.next_capture = Some(("COMPLETED".into(), "1.00".into()));
    }
    paypal_event(
        &env,
        "good",
        "WH-E",
        "CHECKOUT.ORDER.APPROVED",
        json!({ "id": "ORDER-3" }),
    )
    .await;
    assert_eq!(credits().await, 1000);

    // A pending capture is credited when PayPal reports it completed.
    paypal_checkout(&mut anna).await;
    {
        let mut st = pp.lock().unwrap();
        st.approve("ORDER-4");
        st.next_capture = Some(("PENDING".into(), "10.00".into()));
    }
    paypal_event(
        &env,
        "good",
        "WH-F",
        "CHECKOUT.ORDER.APPROVED",
        json!({ "id": "ORDER-4" }),
    )
    .await;
    assert_eq!(credits().await, 1000);
    pp.lock().unwrap().set_capture("ORDER-4", "COMPLETED");
    paypal_event(
        &env,
        "good",
        "WH-G",
        "PAYMENT.CAPTURE.COMPLETED",
        json!({ "id": "CAP-4" }),
    )
    .await;
    assert_eq!(credits().await, 1500);

    // Approved but never reported: the reconciler captures it. Never approved for hours: given up.
    paypal_checkout(&mut anna).await;
    pp.lock().unwrap().approve("ORDER-5");
    paypal_checkout(&mut anna).await;
    sqlx::query(
        "UPDATE payment SET created_at = now() - interval '7 hours' WHERE external_id = 'ORDER-6'",
    )
    .execute(&env.pg)
    .await
    .unwrap();
    super::donations::run_once(&env.state).await;
    assert_eq!(credits().await, 2000);
    let state: String =
        sqlx::query_scalar("SELECT state FROM payment WHERE external_id = 'ORDER-6'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(state, "expired");

    // Half of the first refunded: 250 back. A dispute on the second withholds 500 until the seller wins it.
    pp.lock().unwrap().refunds.insert("R-1".into(), json!({ "id": "R-1", "status": "COMPLETED",
        "seller_payable_breakdown": { "total_refunded_amount": { "currency_code": "EUR", "value": "5.00" } },
        "links": [{ "rel": "up", "href": "https://api-m.sandbox.paypal.com/v2/payments/captures/CAP-1" }] }));
    assert_eq!(
        paypal_event(
            &env,
            "good",
            "WH-H",
            "PAYMENT.CAPTURE.REFUNDED",
            json!({ "id": "R-1" })
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(credits().await, 1750);
    let dispute = |status: &str, outcome: &str| {
        json!({ "dispute_id": "PP-D-1", "status": status,
        "dispute_outcome": { "outcome_code": outcome }, "disputed_transactions": [{ "seller_transaction_id": "CAP-2" }] })
    };
    pp.lock().unwrap().disputes.insert(
        "PP-D-1".into(),
        dispute("WAITING_FOR_SELLER_RESPONSE", "NONE"),
    );
    paypal_event(
        &env,
        "good",
        "WH-I",
        "CUSTOMER.DISPUTE.CREATED",
        json!({ "dispute_id": "PP-D-1" }),
    )
    .await;
    assert_eq!(credits().await, 1250);
    pp.lock().unwrap().disputes.insert(
        "PP-D-1".into(),
        dispute("RESOLVED", "RESOLVED_SELLER_FAVOUR"),
    );
    paypal_event(
        &env,
        "good",
        "WH-J",
        "CUSTOMER.DISPUTE.RESOLVED",
        json!({ "dispute_id": "PP-D-1" }),
    )
    .await;
    assert_eq!(credits().await, 1750);

    assert_eq!(
        pp.lock().unwrap().token_requests,
        1,
        "the access token is reused"
    );
    assert!(
        midgard_store::ledger::mismatches(&env.pg)
            .await
            .unwrap()
            .is_empty()
    );
    env.drop().await;
}

#[derive(Default)]
struct FakeBtcPay {
    invoices: std::collections::HashMap<String, Value>,
    created: Vec<Value>,
}

async fn fake_btcpay() -> (String, Arc<std::sync::Mutex<FakeBtcPay>>) {
    use axum::extract::Path as P;
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    let state: Arc<std::sync::Mutex<FakeBtcPay>> = Arc::default();
    let authed = |h: &axum::http::HeaderMap| {
        h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) == Some("token bk")
    };
    let app = axum::Router::new()
        .route(
            "/api/v1/stores/STORE1/invoices",
            post({
                let s = state.clone();
                move |h: axum::http::HeaderMap, axum::Json(b): axum::Json<Value>| async move {
                    assert!(authed(&h));
                    let mut st = s.lock().unwrap();
                    st.created.push(b.clone());
                    let id = format!("INV{}", st.invoices.len() + 1);
                    let inv = json!({ "id": id, "storeId": "STORE1", "amount": b["amount"], "currency": b["currency"],
                        "status": "New", "additionalStatus": "None", "metadata": b["metadata"],
                        "checkoutLink": format!("https://pay.test/i/{id}") });
                    st.invoices.insert(id, inv.clone());
                    axum::Json(inv)
                }
            }),
        )
        .route(
            "/api/v1/stores/STORE1/invoices/{id}",
            get({
                let s = state.clone();
                move |h: axum::http::HeaderMap, P(id): P<String>| async move {
                    assert!(authed(&h));
                    match s.lock().unwrap().invoices.get(&id) {
                        Some(v) => axum::Json(v.clone()).into_response(),
                        None => (StatusCode::NOT_FOUND, axum::Json(json!({ "code": "invoice-not-found" }))).into_response(),
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}"), state)
}

/// Delivers a BTCPay webhook signed with `secret`.
async fn btcpay_event(
    env: &Env,
    secret: &str,
    delivery: &str,
    kind: &str,
    invoice: &str,
) -> StatusCode {
    use hmac::{KeyInit, Mac};
    let body = format!(
        "{{\n  \"deliveryId\": \"{delivery}\",\n  \"webhookId\": \"W1\",\n  \"isRedelivery\": false,\n  \"type\": \"{kind}\",\n  \"storeId\": \"STORE1\",\n  \"invoiceId\": \"{invoice}\",\n  \"metadata\": {{}}\n}}"
    );
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body.as_bytes());
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/hooks/btcpay")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            "btcpay-sig",
            format!("sha256={}", hex::encode(mac.finalize().into_bytes())),
        )
        .body(Body::from(body))
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "10.1.1.1".parse().unwrap(),
        443,
    )));
    env.app.clone().oneshot(req).await.unwrap().status()
}

async fn btcpay_checkout(c: &mut Client) -> (StatusCode, Value) {
    c.post(
        "/me/donations/checkout",
        json!({ "package": "p10", "provider": "btcpay" }),
    )
    .await
}

/// Staff turns donations on with one 10 € package for 500 credits; Anna signs up.
async fn donations_env(env: &Env) -> (Client, Client, uuid::Uuid) {
    let mut root = admin_client(env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    root.send(
        Method::PUT,
        "/admin/features",
        Some(json!({ "attendance": false, "donations": true })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    root.send(
        Method::PUT,
        "/admin/donations",
        Some(json!({ "currency": "eur", "packages": [{ "id": "p10", "amount": 1000, "credits": 500 }] })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    let anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let id = account_id(env, "anna@cp.test").await.parse().unwrap();
    (root, anna, id)
}

async fn credits_of(env: &Env, account: uuid::Uuid) -> i64 {
    midgard_store::ledger::balances(&env.pg, account)
        .await
        .unwrap()
        .into_iter()
        .find(|(c, _)| c == "credits")
        .map_or(0, |(_, b)| b)
}

#[tokio::test]
async fn btcpay_invoices_are_credited_once_when_settled_and_follow_invalid_marks() {
    let (base, fake) = fake_btcpay().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("key"), "bk").unwrap();
    std::fs::write(dir.path().join("hook"), "bh").unwrap();
    let extra = format!(
        "[donations.btcpay]\nurl = \"{base}/\"\nstore_id = \"STORE1\"\napi_key_file = \"{}\"\nwebhook_secret_file = \"{}\"\n",
        dir.path().join("key").display(),
        dir.path().join("hook").display()
    );
    let Some(env) = Env::with_toml(&extra, "").await else {
        return;
    };
    let (_, mut anna, anna_id) = donations_env(&env).await;
    assert_eq!(
        anna.get("/donations").await.1["providers"],
        json!(["btcpay"])
    );
    let set = |id: &str, k: &str, v: Value| {
        fake.lock().unwrap().invoices.get_mut(id).unwrap()[k] = v;
    };

    // The invoice: amount as a decimal, the payment id as order id, back to the site with the invoice id filled in.
    let (s, c) = btcpay_checkout(&mut anna).await;
    assert_eq!(
        (s, c["url"].as_str()),
        (StatusCode::OK, Some("https://pay.test/i/INV1")),
        "{c}"
    );
    let payment: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM payment WHERE external_id = 'INV1'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    {
        let st = fake.lock().unwrap();
        let req = &st.created[0];
        assert_eq!(
            (&req["amount"], &req["currency"]),
            (&json!("10.00"), &json!("EUR"))
        );
        assert_eq!(req["metadata"]["orderId"], payment.to_string());
        assert_eq!(
            req["checkout"]["redirectURL"],
            "http://cp.test/donate?provider=btcpay&token={InvoiceId}"
        );
    }

    // A forged delivery is refused; paid but unconfirmed (Processing) books nothing yet.
    assert_eq!(
        btcpay_event(&env, "wrong", "D0", "InvoiceSettled", "INV1").await,
        StatusCode::BAD_REQUEST
    );
    set("INV1", "status", json!("Processing"));
    assert_eq!(
        btcpay_event(&env, "bh", "D1", "InvoiceProcessing", "INV1").await,
        StatusCode::OK
    );
    let back = json!({ "session_id": "INV1", "provider": "btcpay" });
    assert_eq!(
        anna.post("/me/donations/return", back.clone()).await.1["state"],
        "created"
    );
    assert_eq!(credits_of(&env, anna_id).await, 0);

    // Settled, reported ten times at once: booked once.
    set("INV1", "status", json!("Settled"));
    let ids: Vec<String> = (0..10).map(|i| format!("S{i}")).collect();
    let all = futures_util::future::join_all(
        ids.iter()
            .map(|d| btcpay_event(&env, "bh", d, "InvoiceSettled", "INV1")),
    )
    .await;
    assert!(all.iter().all(|s| *s == StatusCode::OK), "{all:?}");
    assert_eq!(credits_of(&env, anna_id).await, 500);
    assert_eq!(
        anna.post("/me/donations/return", back).await.1["state"],
        "paid"
    );

    // An invoice that is not for this payment's amount books nothing, whatever its status.
    btcpay_checkout(&mut anna).await;
    set("INV2", "amount", json!("1.00"));
    set("INV2", "status", json!("Settled"));
    btcpay_event(&env, "bh", "D2", "InvoiceSettled", "INV2").await;
    assert_eq!(credits_of(&env, anna_id).await, 500);

    // Staff marks the first invoice invalid: the credits go back; marked settled again, they return.
    set("INV1", "status", json!("Invalid"));
    btcpay_event(&env, "bh", "D3", "InvoiceInvalid", "INV1").await;
    assert_eq!(credits_of(&env, anna_id).await, 0);
    set("INV1", "status", json!("Settled"));
    btcpay_event(&env, "bh", "D4", "InvoiceSettled", "INV1").await;
    assert_eq!(credits_of(&env, anna_id).await, 500);

    // Never paid: the reconciler closes it once BTCPay says expired; a settled one it books without a webhook.
    btcpay_checkout(&mut anna).await;
    btcpay_checkout(&mut anna).await;
    set("INV3", "status", json!("Expired"));
    set("INV4", "status", json!("Settled"));
    super::donations::run_once(&env.state).await;
    let state: String = sqlx::query_scalar("SELECT state FROM payment WHERE external_id = 'INV3'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert_eq!(state, "expired");
    assert_eq!(credits_of(&env, anna_id).await, 1000);

    assert!(
        midgard_store::ledger::mismatches(&env.pg)
            .await
            .unwrap()
            .is_empty()
    );
    env.drop().await;
}

#[derive(Default)]
struct FakeNowPayments {
    created: Vec<Value>,
    payments: std::collections::HashMap<String, Value>,
}

async fn fake_nowpayments() -> (String, Arc<std::sync::Mutex<FakeNowPayments>>) {
    use axum::extract::Path as P;
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    let state: Arc<std::sync::Mutex<FakeNowPayments>> = Arc::default();
    let authed =
        |h: &axum::http::HeaderMap| h.get("x-api-key").and_then(|v| v.to_str().ok()) == Some("nk");
    let app = axum::Router::new()
        .route(
            "/v1/invoice",
            post({
                let s = state.clone();
                move |h: axum::http::HeaderMap, axum::Json(b): axum::Json<Value>| async move {
                    assert!(authed(&h));
                    let mut st = s.lock().unwrap();
                    st.created.push(b.clone());
                    let id = format!("{}", 4_522_625_840 + st.created.len());
                    axum::Json(
                        json!({ "id": id, "order_id": b["order_id"], "price_amount": "10",
                        "invoice_url": format!("https://nowpayments.test/payment/?iid={id}") }),
                    )
                }
            }),
        )
        .route(
            "/v1/payment/{id}",
            get({
                let s = state.clone();
                move |h: axum::http::HeaderMap, P(id): P<String>| async move {
                    assert!(authed(&h));
                    match s.lock().unwrap().payments.get(&id) {
                        Some(v) => axum::Json(v.clone()).into_response(),
                        None => (StatusCode::NOT_FOUND, axum::Json(json!({}))).into_response(),
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}"), state)
}

/// A NOWPayments callback signed like their Node sample (keys sorted; these bodies hold no floats or arrays).
async fn nowpayments_ipn(env: &Env, secret: &str, body: &Value) -> StatusCode {
    use hmac::{KeyInit, Mac};
    let mut mac = hmac::Hmac::<sha2::Sha512>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(serde_json::to_string(body).unwrap().as_bytes());
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/hooks/nowpayments")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            "x-nowpayments-sig",
            hex::encode(mac.finalize().into_bytes()),
        )
        // Sent with other spacing and key order than it is signed.
        .body(Body::from(serde_json::to_string_pretty(body).unwrap()))
        .unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "10.1.1.2".parse().unwrap(),
        443,
    )));
    env.app.clone().oneshot(req).await.unwrap().status()
}

#[tokio::test]
async fn nowpayments_are_credited_once_after_asking_the_api_and_follow_refunds() {
    let (base, fake) = fake_nowpayments().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("key"), "nk").unwrap();
    std::fs::write(dir.path().join("ipn"), "ns").unwrap();
    let extra = format!(
        "[donations.nowpayments]\napi_key_file = \"{}\"\nipn_secret_file = \"{}\"\nendpoint_base = \"{base}\"\n",
        dir.path().join("key").display(),
        dir.path().join("ipn").display()
    );
    let Some(env) = Env::with_toml(&extra, "").await else {
        return;
    };
    let (_, mut anna, anna_id) = donations_env(&env).await;
    assert_eq!(
        anna.get("/donations").await.1["providers"],
        json!(["nowpayments"])
    );

    // The invoice: price as a number, the payment id as order id, callbacks and the way back to the site.
    let (s, c) = anna
        .post(
            "/me/donations/checkout",
            json!({ "package": "p10", "provider": "nowpayments" }),
        )
        .await;
    assert_eq!(
        (s, c["url"].as_str()),
        (
            StatusCode::OK,
            Some("https://nowpayments.test/payment/?iid=4522625841")
        ),
        "{c}"
    );
    let payment: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM payment WHERE external_id = '4522625841'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    {
        let st = fake.lock().unwrap();
        let req = &st.created[0];
        assert_eq!(
            (req["price_amount"].as_f64(), &req["price_currency"]),
            (Some(10.0), &json!("eur"))
        );
        assert_eq!(req["order_id"], payment.to_string());
        assert_eq!(req["ipn_callback_url"], "http://cp.test/hooks/nowpayments");
        assert_eq!(
            req["success_url"],
            format!("http://cp.test/donate?provider=nowpayments&token={payment}")
        );
    }
    let pay = |id: u64, status: &str, price: Value, invoice: u64, order: uuid::Uuid| {
        json!({ "payment_id": id, "invoice_id": invoice, "payment_status": status, "price_amount": price,
            "price_currency": "eur", "pay_currency": "btc", "actually_paid": 0,
            "order_id": order.to_string(), "order_description": "500 Credits" })
    };

    // A callback that says "finished" books nothing while NOWPayments' API still says "waiting".
    fake.lock().unwrap().payments.insert(
        "111".into(),
        pay(111, "waiting", json!(10), 4_522_625_841, payment),
    );
    let claim = pay(111, "finished", json!(10), 4_522_625_841, payment);
    assert_eq!(
        nowpayments_ipn(&env, "wrong", &claim).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(nowpayments_ipn(&env, "ns", &claim).await, StatusCode::OK);
    assert_eq!(credits_of(&env, anna_id).await, 0);
    let back = json!({ "session_id": payment.to_string(), "provider": "nowpayments" });
    assert_eq!(
        anna.post("/me/donations/return", back.clone()).await.1["state"],
        "created"
    );
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    assert_eq!(
        bob.post("/me/donations/return", back.clone()).await.0,
        StatusCode::NOT_FOUND
    );

    // Finished at NOWPayments: the reconciler books it without a callback; callbacks after it change nothing.
    fake.lock()
        .unwrap()
        .payments
        .insert("111".into(), claim.clone());
    super::donations::run_once(&env.state).await;
    assert_eq!(credits_of(&env, anna_id).await, 500);
    let all =
        futures_util::future::join_all((0..10).map(|_| nowpayments_ipn(&env, "ns", &claim))).await;
    assert!(all.iter().all(|s| *s == StatusCode::OK), "{all:?}");
    assert_eq!(credits_of(&env, anna_id).await, 500);
    assert_eq!(
        anna.post("/me/donations/return", back).await.1["state"],
        "paid"
    );

    // A second payment under the invoice refunded takes nothing; the booked one refunded takes it all back.
    let mut other = pay(222, "refunded", json!(10), 4_522_625_841, payment);
    fake.lock()
        .unwrap()
        .payments
        .insert("222".into(), other.clone());
    nowpayments_ipn(&env, "ns", &other).await;
    assert_eq!(credits_of(&env, anna_id).await, 500);
    other = pay(111, "refunded", json!(10), 4_522_625_841, payment);
    fake.lock()
        .unwrap()
        .payments
        .insert("111".into(), other.clone());
    nowpayments_ipn(&env, "ns", &other).await;
    assert_eq!(credits_of(&env, anna_id).await, 0);

    // A payment for another price books nothing; an invoice nobody paid for eight days is given up.
    anna.post(
        "/me/donations/checkout",
        json!({ "package": "p10", "provider": "nowpayments" }),
    )
    .await;
    let second: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM payment WHERE external_id = '4522625842'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    let cheap = pay(333, "finished", json!(1), 4_522_625_842, second);
    fake.lock()
        .unwrap()
        .payments
        .insert("333".into(), cheap.clone());
    nowpayments_ipn(&env, "ns", &cheap).await;
    assert_eq!(credits_of(&env, anna_id).await, 0);
    sqlx::query("UPDATE payment SET created_at = now() - interval '8 days 12 hours' WHERE external_id = '4522625842'")
        .execute(&env.pg)
        .await
        .unwrap();
    super::donations::run_once(&env.state).await;
    let state: String =
        sqlx::query_scalar("SELECT state FROM payment WHERE external_id = '4522625842'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(state, "expired");

    assert!(
        midgard_store::ledger::mismatches(&env.pg)
            .await
            .unwrap()
            .is_empty()
    );
    env.drop().await;
}

#[derive(Default)]
struct FakeDiscordGuild {
    members: std::collections::HashMap<String, std::collections::HashSet<String>>,
    calls: Vec<String>,
}

async fn fake_discord_guild() -> (String, Arc<std::sync::Mutex<FakeDiscordGuild>>) {
    use axum::extract::Path as P;
    use axum::response::IntoResponse;
    use axum::routing::{get, put};
    let state: Arc<std::sync::Mutex<FakeDiscordGuild>> = Arc::default();
    let bot = |h: &axum::http::HeaderMap| {
        assert_eq!(h[header::AUTHORIZATION], "Bot dt");
    };
    // The bot's own role sits at position 5: it may give Patron (4) and Supporter (3), not Mods (6).
    let roles = json!([
        { "id": "555", "name": "@everyone", "position": 0, "permissions": "0", "managed": false, "color": 0 },
        { "id": "900", "name": "MidgardBot", "position": 5, "permissions": (1u64 << 28).to_string(), "managed": true, "color": 0 },
        { "id": "901", "name": "Patron", "position": 4, "permissions": "0", "managed": false, "color": 16766720,
          "colors": { "primary_color": 16766720, "secondary_color": null, "tertiary_color": null } },
        { "id": "902", "name": "Supporter", "position": 3, "permissions": "0", "managed": false, "color": 3447003 },
        { "id": "903", "name": "Mods", "position": 6, "permissions": "0", "managed": false, "color": 0 },
    ]);
    let change = |s: Arc<std::sync::Mutex<FakeDiscordGuild>>, give: bool| {
        move |h: axum::http::HeaderMap, P((user, role)): P<(String, String)>| async move {
            bot(&h);
            assert_eq!(h["x-audit-log-reason"], "MidgardCP donor tier");
            let mut st = s.lock().unwrap();
            st.calls
                .push(format!("{} {user} {role}", if give { "+" } else { "-" }));
            if !["901", "902", "903"].contains(&role.as_str()) {
                return (
                    StatusCode::NOT_FOUND,
                    axum::Json(json!({ "code": 10011, "message": "Unknown Role" })),
                )
                    .into_response();
            }
            let Some(m) = st.members.get_mut(&user) else {
                return (
                    StatusCode::NOT_FOUND,
                    axum::Json(json!({ "code": 10007, "message": "Unknown Member" })),
                )
                    .into_response();
            };
            if give {
                m.insert(role);
            } else {
                m.remove(&role);
            }
            StatusCode::NO_CONTENT.into_response()
        }
    };
    let app = axum::Router::new()
        .route(
            "/users/@me",
            get(move |h: axum::http::HeaderMap| async move {
                bot(&h);
                axum::Json(json!({ "id": "777", "username": "MidgardBot", "bot": true }))
            }),
        )
        .route(
            "/guilds/555/members/777",
            get(move |h: axum::http::HeaderMap| async move {
                bot(&h);
                axum::Json(json!({ "roles": ["900"] }))
            }),
        )
        .route(
            "/guilds/555/roles",
            get(move |h: axum::http::HeaderMap| {
                let roles = roles.clone();
                async move {
                    bot(&h);
                    axum::Json(roles)
                }
            }),
        )
        .route(
            "/guilds/555/members/{user}/roles/{role}",
            put(change(state.clone(), true)).delete(change(state.clone(), false)),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://127.0.0.1:{port}"), state)
}

/// A donation paid through Stripe, booked like the webhook would.
async fn paid_donation(env: &Env, account: uuid::Uuid, amount: i64, reference: &str) {
    use midgard_store::donation;
    let id = donation::create(
        &env.pg,
        &donation::NewPayment {
            account_id: account,
            provider: "stripe",
            package: "p10",
            amount,
            currency: "eur",
            credits: amount / 2,
        },
    )
    .await
    .unwrap();
    donation::set_external_id(&env.pg, id, &format!("cs_{reference}"))
        .await
        .unwrap();
    donation::credit(&env.pg, id, Some(reference))
        .await
        .unwrap();
}

#[tokio::test]
async fn donors_get_the_discord_role_of_their_tier_and_lose_it_with_refunds() {
    let (base, discord) = fake_discord_guild().await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("bot"), "dt").unwrap();
    let extra = format!(
        "[donations.discord]\nguild_id = \"555\"\nbot_token_file = \"{}\"\nendpoint_base = \"{base}\"\n",
        dir.path().join("bot").display()
    );
    let Some(env) = Env::with_toml(&extra, "").await else {
        return;
    };
    let (mut root, mut anna, anna_id) = donations_env(&env).await;
    let csrf = root.csrf.clone().unwrap();
    let calls = || discord.lock().unwrap().calls.clone();
    discord
        .lock()
        .unwrap()
        .members
        .insert("1001".into(), Default::default());

    // Staff sees the server's roles: what the bot may give, without @everyone and its own integration role.
    let (s, v) = root.get("/admin/donations/discord").await;
    assert_eq!(
        (s, &v["bot"], &v["can_manage_roles"]),
        (StatusCode::OK, &json!("MidgardBot"), &json!(true)),
        "{v}"
    );
    let roles: Vec<(String, bool)> = v["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap().to_string(),
                r["assignable"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        roles,
        [
            ("Mods".into(), false),
            ("Patron".into(), true),
            ("Supporter".into(), true)
        ]
    );
    assert_eq!(v["roles"][1]["color"], 16766720);

    // Tiers: Supporter from 5 €, Patron from 20 €. Two tiers with one role are refused.
    let save = |tiers: Value| json!({ "currency": "eur", "packages": [{ "id": "p10", "amount": 1000, "credits": 500 }], "donor_roles": tiers });
    let supporter =
        json!({ "role_id": "902", "name": "Supporter", "color": 3447003, "min_total": 500 });
    let patron =
        json!({ "role_id": "901", "name": "Patron", "color": 16766720, "min_total": 2000 });
    let (s, e) = root
        .send(
            Method::PUT,
            "/admin/donations",
            Some(save(
                json!([supporter, { "role_id": "902", "name": "X", "min_total": 900 }]),
            )),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(
        (s, &e["code"]),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            &json!("donor_roles_invalid")
        )
    );
    let (s, _) = root
        .send(
            Method::PUT,
            "/admin/donations",
            Some(save(json!([patron, supporter]))),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let tiers = anna.get("/donations").await.1["donor_roles"].clone();
    assert_eq!(
        (&tiers[0]["name"], &tiers[1]["min_total"]),
        (&json!("Supporter"), &json!(2000))
    );

    // Anna gave 10 € with Discord linked: Supporter. Asked again, nothing is sent twice.
    midgard_store::identity::link(&env.pg, anna_id, "discord", "1001", None, Some("anna"))
        .await
        .unwrap();
    paid_donation(&env, anna_id, 1000, "pi_a1").await;
    let (_, me) = anna.get("/me/donations/standing").await;
    assert_eq!(
        (&me["total"], &me["discord_linked"]),
        (&json!(1000), &json!(true))
    );
    super::donations::run_once(&env.state).await;
    super::donations::run_once(&env.state).await;
    assert_eq!(calls(), ["+ 1001 902"]);

    // Another 15 €: Patron instead of Supporter. Refunded: back to Supporter.
    paid_donation(&env, anna_id, 1500, "pi_a2").await;
    super::donations::run_once(&env.state).await;
    assert_eq!(calls()[1..], ["- 1001 902", "+ 1001 901"]);
    midgard_store::donation::adjust(&env.pg, "stripe", "pi_a2", Some(1500), None)
        .await
        .unwrap();
    super::donations::run_once(&env.state).await;
    assert_eq!(calls()[3..], ["- 1001 901", "+ 1001 902"]);

    // Bob is not in the server: noted, not asked again until "sync now" – which gives it once he joined.
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    let bob_id: uuid::Uuid = account_id(&env, "bob@cp.test").await.parse().unwrap();
    midgard_store::identity::link(&env.pg, bob_id, "discord", "1002", None, None)
        .await
        .unwrap();
    paid_donation(&env, bob_id, 600, "pi_b1").await;
    super::donations::run_once(&env.state).await;
    super::donations::run_once(&env.state).await;
    assert_eq!(calls()[5..], ["+ 1002 902"]);
    assert_eq!(bob.get("/me/donations/standing").await.1["total"], 600);
    discord
        .lock()
        .unwrap()
        .members
        .insert("1002".into(), Default::default());
    let (s, r) = root
        .send(
            Method::POST,
            "/admin/donations/discord/sync",
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(
        (s, &r["given"], &r["error"]),
        (StatusCode::OK, &json!(1), &json!(null)),
        "{r}"
    );
    assert!(discord.lock().unwrap().members["1002"].contains("902"));

    // A chargeback withholds Bob's money: the role comes off. Anna unlinks Discord: hers too.
    midgard_store::donation::adjust(&env.pg, "stripe", "pi_b1", None, Some("needs_response"))
        .await
        .unwrap();
    sqlx::query("DELETE FROM account_identity WHERE account_id = $1")
        .bind(anna_id)
        .execute(&env.pg)
        .await
        .unwrap();
    super::donations::run_once(&env.state).await;
    let members = discord.lock().unwrap().members.clone();
    assert!(
        members["1001"].is_empty() && members["1002"].is_empty(),
        "{members:?}"
    );
    assert_eq!(root.get("/admin/donations/discord").await.1["given"], 0);
    env.drop().await;
}

/// `POST /mcp` with an optional key and extra headers; the answer's status, headers and JSON (or `null`).
async fn mcp_post(
    env: &Env,
    key: Option<&str>,
    body: &str,
    extra: &[(&str, &str)],
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    if let Some(k) = key {
        req = req.header(header::AUTHORIZATION, format!("Bearer {k}"));
    }
    for (n, v) in extra {
        req = req.header(*n, *v);
    }
    let mut req = req.body(Body::from(body.to_string())).unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "10.2.2.2".parse().unwrap(),
        50000,
    )));
    let res = env.app.clone().oneshot(req).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn api_keys_open_the_remote_mcp_endpoint_by_scope() {
    let Some(env) = Env::with_toml("", "").await else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let read = json!({ "name": "VS Code", "scopes": ["mcp:read"], "tier": "standard", "expires_days": 30 });

    // Creating a key needs the password again; bad input is refused.
    sqlx::query("UPDATE session SET reauth_at = now() - interval '1 hour'")
        .execute(&env.pg)
        .await
        .unwrap();
    let (s, e) = root.post("/admin/api-keys", read.clone()).await;
    assert_eq!(
        (s, &e["code"]),
        (StatusCode::FORBIDDEN, &json!("reauth_required"))
    );
    root.post(
        "/auth/reauth",
        json!({ "password": "a long admin password" }),
    )
    .await;
    for (body, code) in [
        (
            json!({ "name": " ", "scopes": ["mcp:read"], "tier": "standard" }),
            "name_invalid",
        ),
        (
            json!({ "name": "x", "scopes": [], "tier": "standard" }),
            "scopes_invalid",
        ),
        (
            json!({ "name": "x", "scopes": ["admin:*"], "tier": "standard" }),
            "scopes_invalid",
        ),
        (
            json!({ "name": "x", "scopes": ["mcp:read"], "tier": "unlimited" }),
            "tier_invalid",
        ),
        (
            json!({ "name": "x", "scopes": ["mcp:read"], "tier": "high", "expires_days": 0 }),
            "expiry_invalid",
        ),
    ] {
        assert_eq!(root.post("/admin/api-keys", body).await.1["code"], code);
    }

    // The key is shown once; the list has its prefix only.
    let (s, made) = root.post("/admin/api-keys", read).await;
    assert_eq!(s, StatusCode::CREATED, "{made}");
    let key = made["key"].as_str().unwrap().to_string();
    let prefix = made["api_key"]["prefix"].as_str().unwrap().to_string();
    assert!(key.starts_with(&format!("mcp_{prefix}_")));
    let (_, list) = root.get("/admin/api-keys").await;
    assert_eq!(list["keys"][0]["state"], "active");
    assert!(
        !list.to_string().contains(&key),
        "the secret never comes back"
    );
    let (_, writer) = root
        .post(
            "/admin/api-keys",
            json!({ "name": "Ops bot", "scopes": ["mcp:read", "mcp:write"], "tier": "high" }),
        )
        .await;
    let writer = writer["key"].as_str().unwrap().to_string();

    // Without a key, with a wrong one (also: right prefix, wrong secret), from a foreign page: refused.
    let rpc = |method: &str, params: Value| {
        json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params }).to_string()
    };
    let init = rpc("initialize", json!({ "protocolVersion": "2025-06-18" }));
    let (s, h, _) = mcp_post(&env, None, &init, &[]).await;
    assert_eq!(
        (s, h.get(header::WWW_AUTHENTICATE).is_some()),
        (StatusCode::UNAUTHORIZED, true)
    );
    let forged = format!("mcp_{prefix}_{}", "A".repeat(43));
    for bad in ["nope", forged.as_str()] {
        let (s, h, e) = mcp_post(&env, Some(bad), &init, &[]).await;
        assert_eq!(
            (s, &e["code"]),
            (StatusCode::UNAUTHORIZED, &json!("api_key_invalid"))
        );
        assert!(
            h[header::WWW_AUTHENTICATE]
                .to_str()
                .unwrap()
                .contains("invalid_token")
        );
    }
    assert_eq!(
        mcp_post(&env, Some(&key), &init, &[("origin", "https://evil.test")])
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        mcp_post(
            &env,
            Some(&key),
            &init,
            &[("mcp-protocol-version", "1999-01-01")]
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        mcp_post(&env, Some(&key), &format!("[{init}]"), &[])
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    // With the key: MCP as on stdio. Notifications get 202; a read key sees no writing tools.
    let (s, h, r) = mcp_post(&env, Some(&key), &init, &[]).await;
    assert_eq!(
        (s, &r["result"]["protocolVersion"], &r["id"]),
        (StatusCode::OK, &json!("2025-06-18"), &json!(7))
    );
    assert_eq!(h[header::CONTENT_TYPE], "application/json");
    let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string();
    assert_eq!(
        mcp_post(
            &env,
            Some(&key),
            &note,
            &[("mcp-protocol-version", "2025-06-18")]
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let names = |r: &Value| -> Vec<String> {
        r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    };
    let (_, _, tools) = mcp_post(&env, Some(&key), &rpc("tools/list", json!({})), &[]).await;
    assert!(
        names(&tools).contains(&"cp_realms".to_string())
            && !names(&tools).contains(&"cp_game_ban".to_string())
    );
    let (_, _, realms) = mcp_post(
        &env,
        Some(&key),
        &rpc(
            "tools/call",
            json!({ "name": "cp_realms", "arguments": {} }),
        ),
        &[],
    )
    .await;
    assert_eq!(realms["result"]["isError"], false, "{realms}");

    // A write key may ban; the audit log names the key.
    sqlx::query("INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES (2000120, 'keyuser', 'x', 'M', 'a@b.c', 0)")
        .execute(&env.my)
        .await
        .unwrap();
    let ban = rpc(
        "tools/call",
        json!({ "name": "cp_game_ban", "arguments": { "realm": "hr", "account_id": 2000120, "reason": "botting", "days": 1, "confirm": true } }),
    );
    let (_, _, hidden) = mcp_post(&env, Some(&key), &ban, &[]).await;
    assert_eq!(hidden["error"]["code"], -32602);
    let (_, _, done) = mcp_post(&env, Some(&writer), &ban, &[]).await;
    assert_eq!(
        done["result"]["structuredContent"]["banned"], true,
        "{done}"
    );
    let via: Value = sqlx::query_scalar(
        "SELECT details FROM audit_log WHERE action = 'admin.game_banned' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&env.pg)
    .await
    .unwrap();
    let writer_prefix = &writer[4..12];
    assert_eq!(
        (&via["via"], via["api_key"].as_str()),
        (&json!("mcp"), Some(writer_prefix))
    );

    // Revoked or expired: gone at once. GET has no event stream here.
    let id = made["api_key"]["id"].as_str().unwrap();
    assert_eq!(
        root.send(
            Method::DELETE,
            &format!("/admin/api-keys/{id}"),
            None,
            &[("x-csrf-token", &csrf)]
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        mcp_post(&env, Some(&key), &init, &[]).await.0,
        StatusCode::UNAUTHORIZED
    );
    sqlx::query("UPDATE api_key SET expires_at = now() - interval '1 second'")
        .execute(&env.pg)
        .await
        .unwrap();
    assert_eq!(
        mcp_post(&env, Some(&writer), &init, &[]).await.0,
        StatusCode::UNAUTHORIZED
    );
    let mut get = Request::builder().uri("/mcp").body(Body::empty()).unwrap();
    get.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "10.2.2.2".parse().unwrap(),
        50000,
    )));
    assert_eq!(
        env.app.clone().oneshot(get).await.unwrap().status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    env.drop().await;
}

#[tokio::test]
async fn api_keys_never_outgrow_their_creator() {
    let Some(env) = Env::new().await else { return };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES
           (2000130, 'rootgame', '{md5}', 'M', 'a@b.c', 0), (2000131, 'plain', '{md5}', 'M', 'a@b.c', 0);"
    )))
    .execute(&env.my)
    .await
    .unwrap();
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    let (s, _) = root
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "rootgame", "password": "gamepass1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = root
        .post(
            "/admin/roles",
            json!({ "id": "keymaster", "name": "Keys", "rank": 100,
            "permissions": ["api_keys.manage", "accounts.view"], "reason": "tools" }),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let mut gina = env
        .signup("g@cp.test", "Gina", "gina password 1", true)
        .await;
    let gina_id = account_id(&env, "g@cp.test").await;
    let roles = |r: Value| json!({ "roles": r, "reason": "test" });
    let set = |c: &mut Client, body: Value| {
        let t = csrf.clone();
        let mut c2 = Client {
            app: c.app.clone(),
            cookie: c.cookie.clone(),
            csrf: c.csrf.clone(),
            ip: c.ip.clone(),
            origin: c.origin.clone(),
            cookie_name: c.cookie_name.clone(),
        };
        let url = format!("/admin/accounts/{gina_id}/roles");
        async move {
            c2.send(Method::PUT, &url, Some(body), &[("x-csrf-token", &t)])
                .await
                .0
        }
    };
    assert_eq!(
        set(&mut root, roles(json!(["keymaster"]))).await,
        StatusCode::NO_CONTENT
    );
    gina.enroll_totp().await;
    let key = |scope: &str| json!({ "name": "k", "scopes": [scope], "tier": "standard" });

    // Without `game.ban` no write key; a read key needs `accounts.view`, which she has.
    let (s, b) = gina.post("/admin/api-keys", key("mcp:write")).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("missing_permission"))
    );
    let (s, made) = gina.post("/admin/api-keys", key("mcp:read")).await;
    assert_eq!(s, StatusCode::CREATED, "{made}");
    let reader = made["key"].as_str().unwrap().to_string();

    // As GM she may ban, but not the game account of the administrator above her.
    assert_eq!(
        set(&mut root, roles(json!(["gm", "keymaster"]))).await,
        StatusCode::NO_CONTENT
    );
    let (s, made) = gina.post("/admin/api-keys", key("mcp:write")).await;
    assert_eq!(s, StatusCode::CREATED, "{made}");
    let writer = made["key"].as_str().unwrap().to_string();
    let ban = |id: u32| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "cp_game_ban",
            "arguments": { "realm": "hr", "account_id": id, "reason": "botting", "days": 1, "confirm": true } } })
        .to_string()
    };
    let (_, _, r) = mcp_post(&env, Some(&writer), &ban(2000130), &[]).await;
    assert_eq!(r["result"]["isError"], true, "{r}");
    let (_, _, r) = mcp_post(&env, Some(&writer), &ban(2000131), &[]).await;
    assert_eq!(r["result"]["structuredContent"]["banned"], true, "{r}");

    // Without the roles her keys stop working at once.
    assert_eq!(
        set(&mut root, roles(json!([]))).await,
        StatusCode::NO_CONTENT
    );
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();
    for k in [&reader, &writer] {
        let (s, _, b) = mcp_post(&env, Some(k), &ping, &[]).await;
        assert_eq!(
            (s, b["code"].as_str()),
            (StatusCode::UNAUTHORIZED, Some("api_key_invalid"))
        );
    }
    env.drop().await;
}

#[tokio::test]
async fn second_factor_guesses_have_a_daily_cap() {
    let Some(env) = Env::new().await else { return };
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let (_, b) = anna.post("/me/totp/setup", json!({})).await;
    let secret = midgard_core::totp::secret_from_base32(b["secret"].as_str().unwrap()).unwrap();
    let code = |t: u64| midgard_core::totp::code_at(&secret, t).unwrap();
    let (s, _) = anna
        .post("/me/totp/confirm", json!({ "code": code(now()) }))
        .await;
    assert_eq!(s, StatusCode::OK);
    let valid = [
        code(now() - 30),
        code(now()),
        code(now() + 30),
        code(now() + 60),
    ];
    let wrong = (0..1_000_000u32)
        .map(|n| format!("{n:06}"))
        .find(|c| !valid.contains(c))
        .unwrap();
    let pending = || async {
        let mut c = env.client();
        let (s, b) = c
            .post(
                "/auth/login",
                json!({ "email": "anna@cp.test", "password": "anna password 1" }),
            )
            .await;
        assert_eq!(
            (s, b["mfa_required"].as_bool()),
            (StatusCode::OK, Some(true))
        );
        c
    };
    // Twenty wrong codes from twenty networks (each below the per-network limit), then even the right one waits.
    for _ in 0..20 {
        let (s, _) = pending()
            .await
            .post("/auth/totp", json!({ "code": wrong }))
            .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    let (s, _) = pending()
        .await
        .post("/auth/totp", json!({ "code": code(now() + 30) }))
        .await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM mfa_attempt")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert_eq!(
        kept, 21,
        "every try counts, the right one too while blocked"
    );
    env.drop().await;
}

#[tokio::test]
async fn unconfirmed_accounts_cannot_keep_a_way_in_after_the_owner_claims_them() {
    let Some(env) = Env::new().await else { return };
    // Mallory registers with Vera's address and never confirms it.
    let mut mallory = env
        .signup("vera@cp.test", "Vera", "mallory password", false)
        .await;
    for path in ["/me/totp/setup", "/me/passkeys/options"] {
        let (s, b) = mallory.post(path, json!({})).await;
        assert_eq!(
            (s, b["code"].as_str()),
            (StatusCode::FORBIDDEN, Some("email_not_verified")),
            "{path}"
        );
    }
    // Planted anyway (e.g. before this check existed): Vera's password reset removes it all.
    let id = uuid::Uuid::parse_str(&account_id(&env, "vera@cp.test").await).unwrap();
    for q in [
        "INSERT INTO account_totp (account_id, secret_enc, confirmed_at) VALUES ($1, '\\x00', now())",
        "INSERT INTO account_identity (provider, subject, account_id) VALUES ('discord', 'mallory', $1)",
        "INSERT INTO passkey (id, account_id, credential_id, public_key, alg, name, aaguid, backup_eligible, backed_up) \
         VALUES (gen_random_uuid(), $1, '\\x00112233445566778899aabbccddeeff', '\\x00', -7, 'Mallory', gen_random_uuid(), false, false)",
    ] {
        sqlx::query(q).bind(id).execute(&env.pg).await.unwrap();
    }
    let token = midgard_store::accounts::email_token(&env.pg, id, "reset", 1)
        .await
        .unwrap();
    let mut vera = env.client();
    let (s, _) = vera
        .post(
            "/auth/password-reset/confirm",
            json!({ "token": token, "password": "veras own password" }),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM account_totp WHERE account_id = $1) \
         + (SELECT count(*) FROM account_identity WHERE account_id = $1) \
         + (SELECT count(*) FROM passkey WHERE account_id = $1)",
    )
    .bind(id)
    .fetch_one(&env.pg)
    .await
    .unwrap();
    assert_eq!(left, 0);
    assert_eq!(mallory.get("/auth/session").await.1["authenticated"], false);
    let (s, b) = vera
        .post(
            "/auth/login",
            json!({ "email": "vera@cp.test", "password": "veras own password" }),
        )
        .await;
    assert_eq!(
        (s, b["mfa_required"].as_bool()),
        (StatusCode::OK, Some(false)),
        "{b}"
    );
    // A confirmed account keeps its sign-in ways through a reset.
    let token = midgard_store::accounts::email_token(&env.pg, id, "reset", 1)
        .await
        .unwrap();
    sqlx::query("INSERT INTO account_identity (provider, subject, account_id) VALUES ('discord', 'vera', $1)")
        .bind(id)
        .execute(&env.pg)
        .await
        .unwrap();
    let (s, _) = vera
        .post(
            "/auth/password-reset/confirm",
            json!({ "token": token, "password": "veras newer password" }),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM account_identity WHERE account_id = $1")
            .bind(id)
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(kept, 1);
    env.drop().await;
}

#[tokio::test]
async fn the_profile_picture_is_set_served_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().display().to_string().replace('\\', "/");
    let Some(env) = Env::with_toml(&format!("data_dir = \"{data}\""), "").await else {
        return;
    };
    let anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let csrf = anna.csrf.clone().unwrap();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        600,
        300,
        image::Rgb([180, 40, 20]),
    ))
    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
    .unwrap();
    let send = |method: Method, bytes: Vec<u8>, ctype: &str| {
        let mut req = Request::builder()
            .method(method)
            .uri("/api/v1/me/avatar")
            .header(
                header::COOKIE,
                format!("midgard_session={}", anna.cookie.clone().unwrap()),
            )
            .header("x-csrf-token", &csrf)
            .header("origin", "http://cp.test")
            .header(header::CONTENT_TYPE, ctype)
            .body(Body::from(bytes))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            anna.ip.parse().unwrap(),
            40000,
        )));
        env.app.clone().oneshot(req)
    };
    let fetch = |path: &str| {
        let mut req = Request::builder()
            .uri(path.to_string())
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            "10.9.9.9".parse().unwrap(),
            40000,
        )));
        let app = env.app.clone();
        async move {
            let res = app.oneshot(req).await.unwrap();
            let status = res.status();
            let ct = res
                .headers()
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap().to_string())
                .unwrap_or_default();
            (
                status,
                ct,
                res.into_body().collect().await.unwrap().to_bytes().to_vec(),
            )
        }
    };
    let body = |res: axum::response::Response| async move {
        serde_json::from_slice::<Value>(&res.into_body().collect().await.unwrap().to_bytes())
            .unwrap()
    };
    assert_eq!(
        send(
            Method::PUT,
            b"<svg onload=alert(1)/>".to_vec(),
            "image/svg+xml"
        )
        .await
        .unwrap()
        .status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        send(Method::PUT, vec![0; 3 * 1024 * 1024], "image/png")
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let res = send(Method::PUT, png, "image/png").await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let b = body(res).await;
    let url = b["account"]["avatar_url"].as_str().unwrap().to_string();
    assert!(
        url.starts_with("/media/avatar/") && url.ends_with(".jpg"),
        "{url}"
    );

    let (s, ctype, bytes) = fetch(&url).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(ctype, "image/jpeg");
    let img = image::load_from_memory(&bytes).unwrap();
    assert_eq!(
        (img.width(), img.height()),
        (256, 256),
        "cut square and scaled"
    );

    // the forum fetches it by the account id
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = 'anna@cp.test'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert_eq!(fetch(&format!("/sso/avatar/{id}")).await.0, StatusCode::OK);
    let handle = crate::sso::handle(id);
    assert_eq!(
        fetch(&format!("/sso/avatar/{handle}")).await.0,
        StatusCode::OK,
        "the forum knows the handle"
    );
    assert_eq!(
        fetch("/sso/avatar/bro-000000000000").await.0,
        StatusCode::NOT_FOUND
    );

    let b = body(
        send(Method::DELETE, Vec::new(), "application/json")
            .await
            .unwrap(),
    )
    .await;
    assert!(b["account"]["avatar_url"].is_null(), "{b}");
    assert_eq!(
        fetch(&url).await.0,
        StatusCode::NOT_FOUND,
        "the file is gone"
    );
    assert_eq!(
        fetch(&format!("/sso/avatar/{id}")).await.0,
        StatusCode::NOT_FOUND
    );

    // The profile a site keeps in step: 200 while active, 404 when locked or unknown, 410 once deleted.
    let profile = format!("/sso/profile/{handle}");
    assert_eq!(fetch(&profile).await.0, StatusCode::OK);
    assert_eq!(
        fetch("/sso/profile/bro-000000000000").await.0,
        StatusCode::NOT_FOUND
    );
    midgard_store::staff::set_status(&env.pg, id, true)
        .await
        .unwrap();
    assert_eq!(fetch(&profile).await.0, StatusCode::NOT_FOUND);
    sqlx::query("UPDATE account SET status = 'deleted' WHERE id = $1")
        .bind(id)
        .execute(&env.pg)
        .await
        .unwrap();
    assert_eq!(fetch(&profile).await.0, StatusCode::GONE);

    // a picture can come with the sign-up form
    let data = {
        use base64::Engine as _;
        let mut p = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            64,
            64,
            image::Rgb([10, 90, 200]),
        ))
        .write_to(&mut std::io::Cursor::new(&mut p), image::ImageFormat::Png)
        .unwrap();
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(p)
        )
    };
    let mut c = env.client();
    let (s, b) = c.post("/auth/register", json!({ "email": "pic@cp.test", "username": "Pic_user", "password": "pic-password-123", "game_password": "ingame88", "avatar": "not an image" })).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("image_invalid"))
    );
    let (s, b) = c.post("/auth/register", json!({ "email": "pic@cp.test", "username": "Pic_user", "password": "pic-password-123", "game_password": "ingame88", "avatar": data })).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    let file: Option<String> =
        sqlx::query_scalar("SELECT avatar FROM account WHERE email = 'pic@cp.test'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert!(file.is_some_and(|f| f.ends_with(".jpg")));
    env.drop().await;
}

#[tokio::test]
async fn every_page_has_its_own_link_preview_that_the_owner_can_change() {
    let Some(env) = Env::new().await else { return };
    let fetch = |path: &str| {
        let mut req = Request::builder()
            .uri(path.to_string())
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            "10.9.9.9".parse().unwrap(),
            40000,
        )));
        let app = env.app.clone();
        async move {
            let res = app.oneshot(req).await.unwrap();
            let status = res.status();
            let body = res.into_body().collect().await.unwrap().to_bytes();
            (status, String::from_utf8_lossy(&body).to_string())
        }
    };
    let (s, home) = fetch("/").await;
    if s == StatusCode::SERVICE_UNAVAILABLE {
        env.drop().await;
        return; // no built frontend
    }
    assert!(home.contains(r#"og:title" content="MidgardCP""#), "{home}");
    let (_, info) = fetch("/info").await;
    assert!(
        info.contains(r#"og:title" content="MidgardCP – Server Info""#),
        "{info}"
    );
    assert!(info.contains(r#"og:site_name" content="MidgardCP""#));
    assert!(
        info.contains(r#"og:url" content="http://cp.test/info""#),
        "{info}"
    );
    sqlx::query("INSERT INTO site_setting (key, value) VALUES ('site', $1)")
        .bind(json!({ "name": "Example RO", "previews": { "/downloads": { "title": "Get the game", "description": "Client and patcher." } } }))
        .execute(&env.pg)
        .await
        .unwrap();
    let (_, dl) = fetch("/downloads").await;
    assert!(dl.contains(r#"og:title" content="Get the game""#), "{dl}");
    assert!(dl.contains(r#"og:description" content="Client and patcher.""#));
    // The first paint has the site data without a request; no text can end the data block.
    assert!(
        dl.contains(r#"<script id="site-data" type="application/json">"#)
            && dl.contains(r#""name":"Example RO""#),
        "{dl}"
    );
    assert_eq!(
        dl.matches("</script>").count(),
        dl.matches("<script").count(),
        "{dl}"
    );
    let (_, online) = fetch("/online").await;
    assert!(
        online.contains(r#"og:title" content="Example RO – Who&#39;s Online""#)
            || online.contains("Example RO – Who's Online"),
        "{online}"
    );
    env.drop().await;
}

#[tokio::test]
async fn a_reserved_id_that_a_hand_made_row_took_falls_back_to_an_ordinary_id() {
    let Some(env) = Env::new().await else { return };
    let mut c = env.client();
    let (s, b) = c.post("/auth/register", json!({ "email": "clash@cp.test", "username": "Clash_user", "password": "clash-password-1" })).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    let (id, master_no): (uuid::Uuid, i64) =
        sqlx::query_as("SELECT id, master_no FROM account WHERE email = 'clash@cp.test'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    let base = 2_000_000 + 3 * (master_no as u32 - 1);
    sqlx::query("INSERT INTO login (account_id, userid, user_pass, sex, email) VALUES (?, 'Handmade', 'x', 'M', 'a@a.com')")
        .bind(base)
        .execute(&env.my)
        .await
        .unwrap();
    let t = midgard_store::accounts::email_token(&env.pg, id, "verify", 1)
        .await
        .unwrap();
    assert_eq!(
        c.post("/auth/verify-email", json!({ "token": t })).await.0,
        StatusCode::OK
    );
    let got: u32 = sqlx::query_scalar("SELECT account_id FROM login WHERE userid = 'Clash_user'")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_ne!(got, base, "the id was taken by a row made by hand");
    env.drop().await;
}

#[tokio::test]
async fn a_typed_game_account_id_finds_its_linked_owner_before_the_block_owner() {
    let Some(env) = Env::new().await else { return };
    let _anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let _bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    let anna_no: i64 =
        sqlx::query_scalar("SELECT master_no FROM account WHERE email = 'anna@cp.test'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    // Bob's game account sits in Anna's block (an ordinary id, as after a collision).
    let strange = 2_000_000 + 3 * (anna_no as i32 - 1) + 1;
    let bob_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM account WHERE email = 'bob@cp.test'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert!(
        midgard_store::accounts::add_link(&env.pg, bob_id, "hr", strange, "bobgame", true)
            .await
            .unwrap()
    );
    let find = |master_no: Option<i64>, id: Option<i32>| {
        let pg = env.pg.clone();
        async move {
            midgard_store::staff::search(
                &pg,
                &id.map(|i| i.to_string()).unwrap_or_default(),
                50,
                master_no,
                id,
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.display_name)
            .collect::<Vec<_>>()
        }
    };
    let found = find(Some(anna_no), Some(strange)).await;
    assert_eq!(
        found,
        vec!["Bobx".to_string()],
        "the link decides, not the block"
    );
    // An id nobody is linked to still leads to the block's master account.
    let free = strange + 1;
    assert_eq!(
        find(Some(anna_no), Some(free)).await,
        vec!["Anna".to_string()]
    );
    env.drop().await;
}

#[tokio::test]
async fn sign_ups_nobody_confirmed_are_deleted_and_free_their_name() {
    let Some(env) = Env::new().await else { return };
    for (email, name) in [
        ("old@cp.test", "Old_squatter"),
        ("new@cp.test", "New_squatter"),
        ("kept@cp.test", "Kept_player"),
    ] {
        let mut c = env.client();
        let (s, b) = c
            .post(
                "/auth/register",
                json!({ "email": email, "username": name, "password": "squat-password-1", "game_password": "ingame77" }),
            )
            .await;
        assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    }
    let kept: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM account WHERE email = 'kept@cp.test'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    midgard_store::accounts::mark_email_verified(&env.pg, kept)
        .await
        .unwrap();
    sqlx::query("UPDATE account SET created_at = now() - interval '8 days' WHERE email IN ('old@cp.test', 'kept@cp.test')")
        .execute(&env.pg)
        .await
        .unwrap();

    assert_eq!(crate::signup::purge_unverified(&env.state).await, 1);
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT COALESCE(username::text, '-') FROM account WHERE status = 'active' ORDER BY username",
    )
    .fetch_all(&env.pg)
    .await
    .unwrap();
    assert_eq!(
        left,
        vec!["Kept_player", "New_squatter"],
        "only the old unconfirmed one went"
    );
    let status: String =
        sqlx::query_scalar("SELECT status FROM account WHERE email LIKE 'deleted+%'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(status, "deleted");
    // The name and the address are free again.
    let mut c = env.client();
    let (s, b) = c
        .post(
            "/auth/register",
            json!({ "email": "old@cp.test", "username": "Old_squatter", "password": "real-password-12", "game_password": "ingame78" }),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    let (s, _) = {
        let mut other = env.client();
        other
            .post(
                "/auth/register",
                json!({ "email": "other@cp.test", "username": "Old_squatter", "password": "real-password-12", "game_password": "ingame79" }),
            )
            .await
    };
    assert_eq!(s, StatusCode::CONFLICT, "the new owner holds the name now");
    env.drop().await;
}

#[tokio::test]
async fn a_game_name_waiting_for_confirmation_is_held_for_its_sign_up() {
    let Some(env) = Env::new().await else { return };
    let mut first = env.client();
    let (s, b) = first.post("/auth/register", json!({ "email": "f1@cp.test", "username": "First one", "password": "first-password-1", "game_username": "Samename", "game_password": "ingame11" })).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    let mut second = env.client();
    let (s, b) = second.post("/auth/register", json!({ "email": "f2@cp.test", "username": "Second one", "password": "second-password-1", "game_username": "samename", "game_password": "ingame22" })).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("game_username_taken")),
        "the name belongs to the first sign-up until it is purged"
    );
    // After the first one is gone the name is free again.
    sqlx::query(
        "UPDATE account SET created_at = now() - interval '8 days' WHERE email = 'f1@cp.test'",
    )
    .execute(&env.pg)
    .await
    .unwrap();
    assert_eq!(crate::signup::purge_unverified(&env.state).await, 1);
    let (s, b) = second.post("/auth/register", json!({ "email": "f2@cp.test", "username": "Second one", "password": "second-password-1", "game_username": "samename", "game_password": "ingame22" })).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    env.drop().await;
}

#[tokio::test]
async fn confirming_the_address_signs_the_person_in() {
    let Some(env) = Env::new().await else { return };
    let mut c = env.client();
    let (s, b) = c.post("/auth/register", json!({ "email": "inn@cp.test", "username": "Signed_in", "password": "inn-password-1" })).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = 'inn@cp.test'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    let t = midgard_store::accounts::email_token(&env.pg, id, "verify", 1)
        .await
        .unwrap();
    // Another browser than the one that registered: the link alone is enough.
    let mut other = env.client();
    assert_eq!(other.get("/auth/session").await.1["authenticated"], false);
    let (s, view) = other
        .post("/auth/verify-email", json!({ "token": t }))
        .await;
    assert_eq!(s, StatusCode::OK, "{view}");
    assert_eq!(view["authenticated"], true);
    assert_eq!(other.get("/auth/session").await.1["authenticated"], true);
    env.drop().await;
}

#[tokio::test]
async fn game_groups_follow_the_web_roles_and_can_be_set_by_hand() {
    let Some(env) = Env::with_realm(
        "role_groups = { admin = 99, gm = 40 }\ngroups = [{ id = 99, name = \"Supreme Admin\" }]",
    )
    .await
    else {
        return;
    };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES
           (2000001, 'pgame', '{md5}', 'M', 'a@b.c', 0), (2000002, 'loose', '{md5}', 'M', 'a@b.c', 0);"
    )))
    .execute(&env.my)
    .await
    .unwrap();
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let mut pia = env
        .signup("p@cp.test", "Pia", "pia password 12", true)
        .await;
    let (s, _) = pia
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "pgame", "password": "gamepass1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let pia_id = account_id(&env, "p@cp.test").await;
    let group = |id: u32| {
        let my = env.my.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "SELECT CAST(`group_id` AS SIGNED) FROM `login` WHERE `account_id` = ?",
            )
            .bind(id)
            .fetch_one(&my)
            .await
            .unwrap()
        }
    };
    async fn roles(root: &mut Client, id: &str, roles: Value) {
        let csrf = root.csrf.clone().unwrap();
        let (s, b) = root
            .send(
                Method::PUT,
                &format!("/admin/accounts/{id}/roles"),
                Some(json!({ "roles": roles, "reason": "test" })),
                &[("x-csrf-token", &csrf)],
            )
            .await;
        assert_eq!(s, StatusCode::NO_CONTENT, "{b}");
    }

    // A role moves the game account along, up and down.
    roles(&mut root, &pia_id, json!(["gm"])).await;
    assert_eq!(group(2000001).await, 40);
    let (_, d) = root.get(&format!("/admin/accounts/{pia_id}")).await;
    assert_eq!(d["game"][0]["expected_group"], 40, "{d}");
    assert_eq!(d["game"][0]["groups"][0]["name"], "Supreme Admin");
    roles(&mut root, &pia_id, json!(["admin"])).await;
    assert_eq!(group(2000001).await, 99);
    roles(&mut root, &pia_id, json!(["gm"])).await;
    assert_eq!(group(2000001).await, 40, "taking a role lowers the group");
    roles(&mut root, &pia_id, json!([])).await;
    assert_eq!(group(2000001).await, 0);

    // A group that no role stands for is not touched.
    let csrf = root.csrf.clone().unwrap();
    let put = |gid: i64, why: &str| json!({ "group_id": gid, "reason": why });
    let (s, _) = root
        .send(
            Method::PUT,
            "/admin/realms/hr/game-accounts/2000001/group",
            Some(put(97, "developer")),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(group(2000001).await, 97);
    roles(&mut root, &pia_id, json!(["gm"])).await;
    assert_eq!(group(2000001).await, 97);
    roles(&mut root, &pia_id, json!([])).await;
    assert_eq!(group(2000001).await, 97);

    // By hand: a reason is needed, the range is checked, an unknown account is not found.
    for (gid, why, id, want) in [
        (5, "", 2000001, StatusCode::UNPROCESSABLE_ENTITY),
        (
            -1,
            "valid reason",
            2000001,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            10000,
            "valid reason",
            2000001,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (5, "valid reason", 2999999, StatusCode::NOT_FOUND),
    ] {
        let (s, _) = root
            .send(
                Method::PUT,
                &format!("/admin/realms/hr/game-accounts/{id}/group"),
                Some(put(gid, why)),
                &[("x-csrf-token", &csrf)],
            )
            .await;
        assert_eq!(s, want, "{gid} {why} {id}");
    }
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action IN ('admin.game_group_changed', 'admin.game_group_synced')",
    )
    .fetch_one(&env.pg)
    .await
    .unwrap();
    assert!(audited >= 5, "{audited}");

    // Search finds linked and loose accounts.
    let (s, found) = root.get("/admin/realms/hr/game-accounts?q=pgam").await;
    assert_eq!(s, StatusCode::OK, "{found}");
    assert_eq!(found["accounts"][0]["owner_name"], "Piax");
    assert_eq!(found["accounts"][0]["group_id"], 97);
    let (_, found) = root.get("/admin/realms/hr/game-accounts?q=2000002").await;
    assert_eq!(found["accounts"][0]["userid"], "loose");
    assert!(found["accounts"][0]["owner"].is_null());

    // Staff without the permission cannot change groups (the admin role has `*`, a GM does not).
    let mut gina = env
        .signup("g@cp.test", "Gina", "gina password 1", true)
        .await;
    let gina_id = account_id(&env, "g@cp.test").await;
    roles(&mut root, &gina_id, json!(["gm"])).await;
    gina.enroll_totp().await;
    let gcsrf = gina.csrf.clone().unwrap();
    let (s, b) = gina
        .send(
            Method::PUT,
            "/admin/realms/hr/game-accounts/2000002/group",
            Some(put(5, "valid reason")),
            &[("x-csrf-token", &gcsrf)],
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("missing_permission"))
    );
    env.drop().await;
}

async fn put_preferences(c: &mut Client, body: Value) -> (StatusCode, Value) {
    let csrf = c.csrf.clone().unwrap();
    let origin = c.origin.clone();
    c.send(
        Method::PUT,
        "/me/preferences",
        Some(body),
        &[("x-csrf-token", &csrf), ("origin", &origin)],
    )
    .await
}

#[tokio::test]
async fn the_preferred_realm_is_saved_per_account_and_must_exist() {
    let Some(env) = Env::new().await else { return };
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    assert_eq!(
        anna.get("/auth/session").await.1["account"]["preferred_realm"],
        Value::Null
    );

    let (s, b) = put_preferences(&mut anna, json!({ "preferred_realm": "hr" })).await;
    assert_eq!(
        (s, &b["account"]["preferred_realm"]),
        (StatusCode::OK, &json!("hr")),
        "{b}"
    );
    assert_eq!(
        anna.get("/auth/session").await.1["account"]["preferred_realm"],
        "hr"
    );
    assert_eq!(
        bob.get("/auth/session").await.1["account"]["preferred_realm"],
        Value::Null,
        "per account"
    );

    // A realm that does not exist (or an injection attempt) is refused and changes nothing.
    for bad in ["nope", "hr'; DROP TABLE account;--", &"x".repeat(40)] {
        let (s, b) = put_preferences(&mut anna, json!({ "preferred_realm": bad })).await;
        assert_eq!(
            (s, b["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("realm_unknown")),
            "{bad}"
        );
    }
    assert_eq!(
        anna.get("/auth/session").await.1["account"]["preferred_realm"],
        "hr"
    );

    // Clearing it, and not signed in.
    let (s, b) = put_preferences(&mut anna, json!({ "preferred_realm": null })).await;
    assert_eq!(
        (s, &b["account"]["preferred_realm"]),
        (StatusCode::OK, &Value::Null)
    );
    let mut anon = env.client();
    let (s, _) = anon
        .send(
            Method::PUT,
            "/me/preferences",
            Some(json!({ "preferred_realm": "hr" })),
            &[("x-midgardcp", "1"), ("origin", &anon.origin.clone())],
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    env.drop().await;
}

#[tokio::test]
async fn api_keys_are_rate_limited_by_tier() {
    let Some(env) = Env::with_toml("", "").await else {
        return;
    };
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    root.post(
        "/auth/reauth",
        json!({ "password": "a long admin password" }),
    )
    .await;
    let (_, made) = root
        .post(
            "/admin/api-keys",
            json!({ "name": "Loop", "scopes": ["mcp:read"], "tier": "standard" }),
        )
        .await;
    let key = made["key"].as_str().unwrap().to_string();
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();
    // 120 at once, then about one more every half second: under a busy test run a few may get through.
    let mut statuses = Vec::new();
    while statuses.len() < 160 && statuses.last() != Some(&StatusCode::TOO_MANY_REQUESTS) {
        statuses.push(mcp_post(&env, Some(&key), &ping, &[]).await.0);
    }
    assert!(
        statuses[..120].iter().all(|s| *s == StatusCode::OK),
        "{statuses:?}"
    );
    assert_eq!(
        statuses.last(),
        Some(&StatusCode::TOO_MANY_REQUESTS),
        "{statuses:?}"
    );
    env.drop().await;
}

async fn launcher_get(
    env: &Env,
    uri: &str,
    lang: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, String) {
    let mut req = Request::builder().uri(uri);
    if let Some(l) = lang {
        req = req.header(header::ACCEPT_LANGUAGE, l);
    }
    let mut req = req.body(Body::empty()).unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "10.3.3.3".parse().unwrap(),
        50000,
    )));
    let res = env.app.clone().oneshot(req).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn launcher_page_is_plain_html_the_patcher_may_frame() {
    let extra = "[public]\nlauncher_frame_ancestors = [\"https://launcher.example.org\", \"x; script-src *\"]\n";
    let Some(env) = Env::with_toml(extra, "").await else {
        return;
    };
    assert_eq!(
        launcher_get(&env, "/launcher?realm=hr", None).await.0,
        StatusCode::NOT_FOUND,
        "module off"
    );
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    root.send(
        Method::PUT,
        "/admin/features",
        Some(json!({ "attendance": false, "launcher": true })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    let (s, _) = root
        .post("/admin/news", json!({ "title": "<script>alert(1)</script> Patch 1.2", "markdown": "New **maps** & fixes", "realm": "hr", "pinned": false, "published": true }))
        .await;
    assert_eq!(s, StatusCode::CREATED);

    let (s, h, html) = launcher_get(&env, "/launcher?realm=hr&lang=de", None).await;
    assert_eq!(
        (s, h[header::CONTENT_TYPE].to_str().unwrap()),
        (StatusCode::OK, "text/html; charset=utf-8")
    );
    let csp = h[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(
        csp.ends_with("frame-ancestors 'self' tauri://localhost http://tauri.localhost https://tauri.localhost https://launcher.example.org"),
        "{csp}"
    );
    assert!(
        csp.contains("default-src 'none'") && !csp.contains("script-src"),
        "no scripts at all: {csp}"
    );
    assert!(
        h.get(header::X_FRAME_OPTIONS).is_none(),
        "the policy decides about frames"
    );
    assert!(h.get(header::SET_COOKIE).is_none());
    assert_eq!(h[header::CACHE_CONTROL], "public, max-age=30");
    assert!(
        html.contains("<html lang=\"de\"")
            && html.contains("Neuigkeiten")
            && html.contains("<p class=\"realm\">HR</p>")
    );
    assert!(
        html.contains("&lt;script&gt;alert(1)&lt;/script&gt; Patch 1.2"),
        "{html}"
    );
    assert!(!html.contains("<script"), "nothing runs: {html}");
    assert!(html.contains("New maps &amp; fixes") && html.contains("href=\"http://cp.test/news/"));

    // English by parameter or by the browser; the first realm without one; an unknown realm is 404.
    let (_, _, en) = launcher_get(&env, "/launcher?realm=hr&lang=en", None).await;
    assert!(
        en.contains("<html lang=\"en\"") && en.contains(">News<") && en.contains("Status unknown")
    );
    let (s, _, by_browser) = launcher_get(&env, "/launcher", Some("de-DE,de;q=0.9,en;q=0.8")).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        by_browser.contains("<html lang=\"de\"")
            && by_browser.contains("<p class=\"realm\">HR</p>")
    );
    assert_eq!(
        launcher_get(&env, "/launcher?realm=nope", None).await.0,
        StatusCode::NOT_FOUND
    );

    // Other pages keep refusing foreign frames.
    let (_, h, _) = launcher_get(&env, "/", None).await;
    assert_eq!(h[header::X_FRAME_OPTIONS], "SAMEORIGIN");
    env.drop().await;
}

#[tokio::test]
async fn odinguard_flags_machines_and_machine_bans() {
    let Some(env) = Env::new().await else { return };
    let (a, c, d) = ("a".repeat(64), "c".repeat(64), "d".repeat(64));
    sqlx::raw_sql(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES
           (2000201, 'ogcheat', 'x', 'M', 'a@b.c', 0), (2000202, 'ogalt', 'x', 'M', 'a@b.c', 0),
           (2000203, 'oggm', 'x', 'M', 'a@b.c', 99), (2000204, 'ogreinstall', 'x', 'M', 'a@b.c', 0);",
    )
    .execute(&env.my)
    .await
    .unwrap();
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let (s, _) = root.get("/admin/realms/hr/odinguard/flags").await;
    assert_eq!(s, StatusCode::NOT_FOUND, "module off");
    let csrf = root.csrf.clone().unwrap();
    root.send(
        Method::PUT,
        "/admin/features",
        Some(json!({ "attendance": false, "odinguard": true })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    let (s, b) = root.get("/admin/realms/hr/odinguard/flags").await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("odinguard_missing")),
        "{b}"
    );

    sqlx::raw_sql(include_str!("../../testdata/odinguard.sql"))
        .execute(&env.my)
        .await
        .unwrap();
    // ogcheat plays on a (shared with ogalt) and c (shared with the GM); ogreinstall's d has a's disks and board.
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `og_client` (`unique_id`, `account_id`, `last_ip`, `build`) VALUES
           ('{a}', 2000201, '10.0.0.1', '2025-01-01'), ('{a}', 2000202, '10.0.0.1', '2025-01-01'),
           ('{c}', 2000201, '10.0.0.2', '2025-01-01'), ('{c}', 2000203, '10.0.0.2', '2025-01-01'),
           ('{d}', 2000204, '10.0.0.3', '2025-01-01');
         INSERT INTO `og_component` (`unique_id`, `name`, `hash`) VALUES
           ('{a}', 'disk', 'h1'), ('{a}', 'board', 'h2'), ('{a}', 'cpu', 'h3'), ('{a}', 'mac', 'h4'),
           ('{d}', 'disk', 'h1'), ('{d}', 'board', 'h2'), ('{d}', 'cpu', 'h3'), ('{d}', 'mac', 'other'),
           ('{c}', 'disk', 'h1');
         INSERT INTO `og_flag` (`unique_id`, `account_id`, `char_name`, `rule`, `score`, `ban`, `detail`, `state`) VALUES
           ('{a}', 2000201, 'Cheater', 'speedhack', 80, 1, 'move 3x', 'open'),
           ('{a}', 2000201, 'Cheater', 'tool_found', 40, 0, 'cheatengine', 'open'),
           ('{a}', 2000201, 'Cheater', 'macro', 10, 0, '', 'cleared');
         INSERT INTO `og_event` (`unique_id`, `account_id`, `char_name`, `type`, `detail`, `action`) VALUES
           ('{a}', 2000201, 'Cheater', 'tool_found', 'cheatengine', 'kick');"
    )))
    .execute(&env.my)
    .await
    .unwrap();

    let (s, b) = root.get("/admin/realms/hr/odinguard/flags").await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(
        (b["total"].as_u64(), b["flags"][0]["rule"].as_str()),
        (Some(2), Some("tool_found")),
        "open ones, newest first: {b}"
    );
    let flag_id = b["flags"][1]["id"].as_u64().unwrap();
    let (_, all) = root
        .get("/admin/realms/hr/odinguard/flags?state=all&account_id=2000201")
        .await;
    assert_eq!(all["total"], 3);
    let (s, _) = root.get("/admin/realms/hr/odinguard/flags?state=x").await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);

    let (s, acc) = root
        .get("/admin/realms/hr/odinguard/accounts/2000201")
        .await;
    assert_eq!(s, StatusCode::OK, "{acc}");
    assert_eq!(
        (
            acc["userid"].as_str(),
            acc["open_flags"].as_u64(),
            acc["machines"].as_array().unwrap().len()
        ),
        (Some("ogcheat"), Some(2), 2)
    );
    assert_eq!(acc["events"][0]["kind"], "tool_found");
    assert_eq!(
        acc["related"],
        json!([
            { "account_id": 2000202, "userid": "ogalt", "why": "machine", "gm": false },
            { "account_id": 2000203, "userid": "oggm", "why": "machine", "gm": true },
            { "account_id": 2000204, "userid": "ogreinstall", "why": "hardware", "gm": false }
        ]),
        "one shared disk is not the same hardware, three hashes are"
    );

    // A GM bans machines, but not one a GM account played on.
    let mut gina = env
        .signup("g@cp.test", "Gina", "gina password 1", true)
        .await;
    let gina_id = account_id(&env, "g@cp.test").await;
    let (s, _) = root
        .send(
            Method::PUT,
            &format!("/admin/accounts/{gina_id}/roles"),
            Some(json!({ "roles": ["gm"], "reason": "new GM" })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    gina.enroll_totp().await;
    let ban = |m: &str| format!("/admin/realms/hr/odinguard/machines/{m}/ban");
    let (s, b) = gina
        .post(&ban(&c), json!({ "reason": "shared with a GM" }))
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("rank_too_low"))
    );
    let (s, b) = gina.post(&ban("xyz"), json!({ "reason": "typo" })).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("machine_invalid"))
    );
    let (s, _) = gina
        .post(&ban(&"e".repeat(64)), json!({ "reason": "never seen" }))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, b) = gina
        .post(
            &ban(&a),
            json!({ "reason": "speedhack", "days": 7, "kick": true }),
        )
        .await;
    assert_eq!(
        (s, b["kicked"].as_bool()),
        (StatusCode::OK, Some(true)),
        "{b}"
    );
    let ban_id = b["ban_id"].as_u64().unwrap();
    let (by, temporary): (String, i64) = sqlx::query_as(
        "SELECT `banned_by`, `expires` > NOW() + INTERVAL 6 DAY FROM `og_ban` WHERE `id` = ?",
    )
    .bind(ban_id)
    .fetch_one(&env.my)
    .await
    .unwrap();
    assert_eq!((by.as_str(), temporary), ("Gina", 1));
    let kick: (String, String) =
        sqlx::query_as("SELECT CAST(`command` AS CHAR), `unique_id` FROM `og_command`")
            .fetch_one(&env.my)
            .await
            .unwrap();
    assert_eq!(kick, ("kick".to_string(), a.clone()));
    let (_, acc) = gina
        .get("/admin/realms/hr/odinguard/accounts/2000202")
        .await;
    assert_eq!(acc["machines"][0]["bans"][0]["reason"], "speedhack");
    let (_, list) = gina.get("/admin/realms/hr/odinguard/bans").await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    // False positives and lifted bans; both only once.
    let clear = format!("/admin/realms/hr/odinguard/flags/{flag_id}/clear");
    let (s, _) = gina
        .post(&clear, json!({ "reason": "lag, not a hack" }))
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = gina
        .post(&clear, json!({ "reason": "lag, not a hack" }))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, b) = gina.get("/admin/realms/hr/odinguard/flags").await;
    assert_eq!(b["total"], 1);
    let lift = format!("/admin/realms/hr/odinguard/bans/{ban_id}/lift");
    let (s, _) = gina.post(&lift, json!({ "reason": "appeal" })).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = gina.post(&lift, json!({ "reason": "appeal" })).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // The administrator may ban the GM's machine; everything is in the audit log.
    let (s, _) = root
        .post(&ban(&c), json!({ "reason": "shared account" }))
        .await;
    assert_eq!(s, StatusCode::OK);
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action LIKE 'odinguard.%' ORDER BY id",
    )
    .fetch_all(&env.pg)
    .await
    .unwrap();
    assert_eq!(
        actions,
        [
            "odinguard.machine_banned",
            "odinguard.flag_cleared",
            "odinguard.ban_lifted",
            "odinguard.machine_banned"
        ]
    );
    env.drop().await;
}

#[tokio::test]
async fn fluxcp_import_takes_news_pages_and_credits_once() {
    let Some(env) = Env::new().await else { return };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES
           (2000301, 'fluxlater', '{md5}', 'M', 'a@b.c', 0), (2000302, 'fluxnow', '{md5}', 'F', 'a@b.c', 0);"
    )))
    .execute(&env.my)
    .await
    .unwrap();
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let (s, none) = root.get("/admin/realms/hr/import/fluxcp").await;
    assert_eq!(s, StatusCode::OK, "{none}");
    assert_eq!(
        (&none["news"]["found"], &none["credits"]["accounts"]),
        (&Value::Null, &Value::Null),
        "no FluxCP here"
    );

    // FluxCP's tables as it creates them: latin1, here with UTF-8 bytes in them as many installs have.
    sqlx::raw_sql(
        "CREATE TABLE `cp_cmsnews` (`id` int(11) NOT NULL AUTO_INCREMENT, `title` varchar(100) NOT NULL,
           `body` text NOT NULL, `link` varchar(100) NOT NULL, `author` varchar(100) NOT NULL,
           `created` datetime NOT NULL, `modified` datetime NOT NULL, PRIMARY KEY (`id`)) ENGINE=MyISAM DEFAULT CHARSET=latin1;
         CREATE TABLE `cp_cmspages` (`id` int(11) NOT NULL AUTO_INCREMENT, `path` varchar(100) NOT NULL,
           `title` varchar(100) NOT NULL, `body` text NOT NULL, `modified` datetime NOT NULL, PRIMARY KEY (`id`))
           ENGINE=MyISAM DEFAULT CHARSET=latin1;
         CREATE TABLE `cp_credits` (`account_id` int(11) unsigned NOT NULL, `balance` int(11) unsigned NOT NULL DEFAULT '0',
           `last_donation_date` datetime DEFAULT NULL, `last_donation_amount` float unsigned DEFAULT NULL,
           PRIMARY KEY (`account_id`)) ENGINE=MyISAM DEFAULT CHARSET=latin1;
         INSERT INTO `cp_cmsnews` VALUES
           (1, X'4772C3BCC39F6520617573204D69646761726421', '<p>Neue <strong>Karte</strong> &amp; <script>x()</script>Events</p>', '', 'Admin', '2024-03-01 18:30:00', '2024-03-01 18:30:00'),
           (2, 'WoE-Zeiten', '<ul><li>Sa 20:00</li><li>So 18:00</li></ul>', 'https://forum.example/woe', 'GM', '0000-00-00 00:00:00', '0000-00-00 00:00:00');
         INSERT INTO `cp_cmspages` VALUES (1, 'rules', 'Rules', '<p>Old rules</p>', NOW()),
           (2, 'Server Info', 'Server-Info', '<h2>Raten</h2><table><tr><td>EXP</td><td>10x</td></tr></table>', NOW());
         INSERT INTO `cp_credits` (`account_id`, `balance`) VALUES (2000301, 500), (2000302, 250), (2000303, 0), (2000999, 100);",
    )
    .execute(&env.my)
    .await
    .unwrap();
    let csrf = root.csrf.clone().unwrap();
    let (s, _) = root
        .send(
            Method::PUT,
            "/admin/pages/rules",
            Some(json!({ "title": "Regeln", "markdown": "Unsere Regeln", "published": true, "in_nav": true })),
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert!(s.is_success());

    // Anna linked her game account before the import, Bob links his afterwards.
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let (s, linked) = anna
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "fluxnow", "password": "gamepass1" }),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        linked.get("imported_credits").is_none(),
        "nothing staged yet"
    );

    let mut gina = env
        .signup("g@cp.test", "Gina", "gina password 1", true)
        .await;
    let gina_id = account_id(&env, "g@cp.test").await;
    root.send(
        Method::PUT,
        &format!("/admin/accounts/{gina_id}/roles"),
        Some(json!({ "roles": ["gm"], "reason": "new GM" })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    gina.enroll_totp().await;
    let (s, _) = gina.get("/admin/realms/hr/import/fluxcp").await;
    assert_eq!(s, StatusCode::FORBIDDEN, "credits are for administrators");

    let (_, p) = root.get("/admin/realms/hr/import/fluxcp").await;
    assert_eq!(
        p,
        json!({
            "news": { "found": 2, "new": 2 },
            "pages": { "found": 2, "new": 1, "taken": ["rules"] },
            "credits": { "accounts": 3, "total": 850, "new_accounts": 3, "linked": 1 }
        })
    );
    let all = json!({ "news": true, "pages": true, "credits": true });
    let (s, r) = root
        .post("/admin/realms/hr/import/fluxcp", all.clone())
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(
        r,
        json!({ "news": 2, "pages": 1, "pages_skipped": ["rules"], "news_skipped": [], "credit_accounts": 3,
                "booked_accounts": 1, "booked_credits": 250 })
    );
    assert_eq!(
        anna.get("/me/wallet").await.1["balances"][0]["balance"],
        250
    );

    let mut guest = env.client();
    let (_, news) = guest.get("/news?realm=hr").await;
    let titles: Vec<&str> = news["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["title"].as_str().unwrap())
        .collect();
    assert!(
        titles.contains(&"Grüße aus Midgard!"),
        "UTF-8 bytes in latin1: {titles:?}"
    );
    let first = news["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["title"] == "Grüße aus Midgard!")
        .unwrap();
    assert_eq!(
        first["html"],
        "<p>Neue <strong>Karte</strong> &amp; Events</p>\n"
    );
    assert!(
        first["published_at"]
            .as_str()
            .unwrap()
            .starts_with("2024-03-01T18:30:00")
    );
    assert!(
        news["items"]
            .to_string()
            .contains("https://forum.example/woe")
    );
    let (_, page) = guest.get("/pages/server-info").await;
    assert_eq!(page["title"], "Server-Info");
    assert!(
        page["html"].as_str().unwrap().contains("<h2>Raten</h2>")
            && page["html"].as_str().unwrap().contains("<th>10x</th>")
    );
    assert_eq!(guest.get("/pages/rules").await.1["title"], "Regeln", "kept");

    // A second run finds nothing new; Bob's link books his balance once.
    let (_, again) = root.post("/admin/realms/hr/import/fluxcp", all).await;
    assert_eq!(
        (
            &again["news"],
            &again["pages"],
            &again["credit_accounts"],
            &again["booked_credits"]
        ),
        (&json!(0), &json!(0), &json!(0), &json!(0)),
        "{again}"
    );
    let mut bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    let (_, linked) = bob
        .post(
            "/me/realms/hr/game-accounts/link",
            json!({ "userid": "fluxlater", "password": "gamepass1" }),
        )
        .await;
    assert_eq!(linked["imported_credits"], 500);
    assert_eq!(bob.get("/me/wallet").await.1["balances"][0]["balance"], 500);
    let audits: i64 =
        sqlx::query_scalar("SELECT count(*) FROM audit_log WHERE action = 'import.fluxcp'")
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(audits, 2);
    env.drop().await;
}

/// The JSON a browser sends for a new passkey.
fn passkey_created(
    a: &crate::webauthn::soft::Authenticator,
    options: &Value,
    origin: &str,
) -> Value {
    use crate::webauthn::{b64, unb64};
    let challenge = unb64(options["public_key"]["challenge"].as_str().unwrap()).unwrap();
    let rp = options["public_key"]["rp"]["id"].as_str().unwrap();
    let (cd, att) = a.create(rp, origin, &challenge);
    json!({ "id": b64(&a.id), "rawId": b64(&a.id), "type": "public-key",
            "response": { "clientDataJSON": b64(&cd), "attestationObject": b64(&att) } })
}

/// The JSON a browser sends to sign in; `user` is the user handle (the account id).
fn passkey_assertion(
    a: &mut crate::webauthn::soft::Authenticator,
    options: &Value,
    origin: &str,
    user: &str,
) -> Value {
    use crate::webauthn::{b64, unb64};
    let challenge = unb64(options["public_key"]["challenge"].as_str().unwrap()).unwrap();
    let rp = options["public_key"]["rpId"].as_str().unwrap();
    let (cd, ad, sig) = a.get(rp, origin, &challenge);
    let user = uuid::Uuid::parse_str(user).unwrap();
    json!({ "challenge_id": options["challenge_id"], "credential": {
        "id": b64(&a.id), "rawId": b64(&a.id), "type": "public-key",
        "response": { "clientDataJSON": b64(&cd), "authenticatorData": b64(&ad), "signature": b64(&sig),
                      "userHandle": b64(user.as_bytes()) } } })
}

#[tokio::test]
async fn passkeys_register_sign_in_and_confirm() {
    use crate::webauthn::soft::Authenticator;
    let Some(env) = Env::with_toml(
        "public_url = \"https://cp.test\"\n[mail]\nlog_only = true",
        "",
    )
    .await
    else {
        return;
    };
    let origin = "https://cp.test";
    let mut guest = env.client();
    assert_eq!(guest.get("/auth/options").await.1["passkeys"], true);
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let anna_id = account_id(&env, "anna@cp.test").await;
    let bob_id = {
        env.signup("bob@cp.test", "Bob", "bob password 12", true)
            .await;
        account_id(&env, "bob@cp.test").await
    };

    // Adding one needs a fresh confirmation.
    sqlx::query("UPDATE session SET reauth_at = NULL")
        .execute(&env.pg)
        .await
        .unwrap();
    let (s, b) = anna.post("/me/passkeys/options", json!({})).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("reauth_required"))
    );
    let (s, _) = anna
        .post("/auth/reauth", json!({ "password": "anna password 1" }))
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, opts) = anna.post("/me/passkeys/options", json!({})).await;
    assert_eq!(s, StatusCode::OK, "{opts}");
    let pk = &opts["public_key"];
    assert_eq!(
        (
            &pk["rp"]["id"],
            &pk["authenticatorSelection"]["userVerification"],
            &pk["attestation"]
        ),
        (&json!("cp.test"), &json!("required"), &json!("none"))
    );
    assert_eq!(
        pk["user"]["id"],
        crate::webauthn::b64(uuid::Uuid::parse_str(&anna_id).unwrap().as_bytes())
    );

    let mut phone = Authenticator::p256();
    let created = passkey_created(&phone, &opts, origin);
    let body =
        json!({ "challenge_id": opts["challenge_id"], "name": "iPhone", "credential": created });
    let (s, made) = anna.post("/me/passkeys", body.clone()).await;
    assert_eq!(s, StatusCode::CREATED, "{made}");
    assert_eq!(
        (&made["name"], &made["synced"]),
        (&json!("iPhone"), &json!(true))
    );
    let (s, b) = anna.post("/me/passkeys", body).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("passkey_challenge")),
        "once"
    );
    let (_, opts2) = anna.post("/me/passkeys/options", json!({})).await;
    assert_eq!(
        opts2["public_key"]["excludeCredentials"][0]["id"],
        crate::webauthn::b64(&phone.id)
    );
    let again = json!({ "challenge_id": opts2["challenge_id"], "name": "x", "credential": passkey_created(&phone, &opts2, origin) });
    let (s, b) = anna.post("/me/passkeys", again).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("passkey_exists"))
    );
    let (_, opts3) = anna.post("/me/passkeys/options", json!({})).await;
    let phished = json!({ "challenge_id": opts3["challenge_id"], "name": "x",
                          "credential": passkey_created(&Authenticator::ed25519(), &opts3, "https://cp-test.evil") });
    let (s, b) = anna.post("/me/passkeys", phished).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("passkey_origin"))
    );

    // Sign in from a new browser: no e-mail, no password; the passkey counts as two factors.
    let mut browser = env.client();
    let (_, lo) = browser.post("/auth/passkey/options", json!({})).await;
    assert_eq!(lo["public_key"]["allowCredentials"], json!([]));
    let answer = passkey_assertion(&mut phone, &lo, origin, &anna_id);
    let (s, session) = browser.post("/auth/passkey", answer.clone()).await;
    assert_eq!(s, StatusCode::OK, "{session}");
    assert_eq!(
        (
            &session["authenticated"],
            &session["account"]["email"],
            &session["mfa_required"]
        ),
        (&json!(true), &json!("anna@cp.test"), &json!(false))
    );
    assert_eq!(browser.get("/me/passkeys").await.1[0]["name"], "iPhone");
    let mut replay = env.client();
    let (s, b) = replay.post("/auth/passkey", answer).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("passkey_challenge"))
    );
    let (_, lo) = replay.post("/auth/passkey/options", json!({})).await;
    let foreign = passkey_assertion(&mut phone, &lo, origin, &bob_id);
    let (s, b) = replay.post("/auth/passkey", foreign).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("passkey_unknown")),
        "user handle of another account"
    );
    let (_, lo) = replay.post("/auth/passkey/options", json!({})).await;
    let stranger = passkey_assertion(&mut Authenticator::p256(), &lo, origin, &anna_id);
    let (s, b) = replay.post("/auth/passkey", stranger).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("passkey_unknown"))
    );

    // A counting authenticator: the counter must grow, or the key may have been copied.
    let (_, o) = anna.post("/me/passkeys/options", json!({})).await;
    let mut key = Authenticator::p256();
    key.counter = 5;
    let (s, _) = anna
        .post("/me/passkeys", json!({ "challenge_id": o["challenge_id"], "name": "YubiKey", "credential": passkey_created(&key, &o, origin) }))
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let (_, lo) = replay.post("/auth/passkey/options", json!({})).await;
    let (s, _) = replay
        .post(
            "/auth/passkey",
            passkey_assertion(&mut key, &lo, origin, &anna_id),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    key.counter = 2;
    let (_, lo) = env.client().post("/auth/passkey/options", json!({})).await;
    let (s, b) = env
        .client()
        .post(
            "/auth/passkey",
            passkey_assertion(&mut key, &lo, origin, &anna_id),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("passkey_counter"))
    );

    // Confirming a sensitive action with a passkey, then removing one.
    sqlx::query("UPDATE session SET reauth_at = NULL")
        .execute(&env.pg)
        .await
        .unwrap();
    let id = made["id"].as_str().unwrap().to_string();
    let csrf = browser.csrf.clone().unwrap();
    let (s, b) = browser
        .send(
            Method::DELETE,
            &format!("/me/passkeys/{id}"),
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("reauth_required"))
    );
    let (s, ro) = browser
        .post("/auth/reauth/passkey/options", json!({}))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        ro["public_key"]["allowCredentials"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let (s, _) = browser
        .post(
            "/auth/reauth/passkey",
            passkey_assertion(&mut phone, &ro, origin, &anna_id),
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = browser
        .send(
            Method::DELETE,
            &format!("/me/passkeys/{id}"),
            None,
            &[("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(
        browser
            .get("/me/passkeys")
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let (_, lo) = env.client().post("/auth/passkey/options", json!({})).await;
    let (s, b) = env
        .client()
        .post(
            "/auth/passkey",
            passkey_assertion(&mut phone, &lo, origin, &anna_id),
        )
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("passkey_unknown")),
        "removed"
    );

    let mut bob = env.client();
    bob.post(
        "/auth/login",
        json!({ "email": "bob@cp.test", "password": "bob password 12" }),
    )
    .await;
    let (s, b) = bob.post("/auth/reauth/passkey/options", json!({})).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("no_passkey"))
    );
    let audits: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE action LIKE 'auth.passkey%' ORDER BY id",
    )
    .fetch_all(&env.pg)
    .await
    .unwrap();
    assert_eq!(
        audits,
        [
            "auth.passkey_added",
            "auth.passkey_added",
            "auth.passkey_removed"
        ]
    );

    // The data export lists them; deleting the account (which keeps an anonymous row) removes them.
    let (s, data) = browser.get("/me/export").await;
    assert_eq!(s, StatusCode::OK, "{data}");
    assert_eq!(data["passkeys"][0]["name"], "YubiKey");
    let (s, _) = browser.post("/me/delete", json!({ "confirm": true })).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM passkey WHERE account_id = $1::uuid")
        .bind(&anna_id)
        .fetch_one(&env.pg)
        .await
        .unwrap();
    assert_eq!(left, 0);
    env.drop().await;
}

#[tokio::test]
async fn passkeys_need_an_https_domain() {
    let Some(env) = Env::new().await else { return };
    let mut guest = env.client();
    assert_eq!(guest.get("/auth/options").await.1["passkeys"], false);
    let (s, b) = guest.post("/auth/passkey/options", json!({})).await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("passkeys_unavailable"))
    );
    env.drop().await;
}

async fn raw_get(
    env: &Env,
    uri: &str,
    origin: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, String) {
    let mut req = Request::builder().uri(uri);
    if let Some(o) = origin {
        req = req.header(header::ORIGIN, o);
    }
    let mut req = req.body(Body::empty()).unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "10.4.4.4".parse().unwrap(),
        50000,
    )));
    let res = env.app.clone().oneshot(req).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test]
async fn hsts_only_on_https_deployments() {
    let Some(plain) = Env::new().await else {
        return;
    };
    let (_, h, _) = raw_get(&plain, "/healthz", None).await;
    assert!(h.get(header::STRICT_TRANSPORT_SECURITY).is_none());
    plain.drop().await;

    let Some(tls) = Env::with_toml(
        "public_url = \"https://cp.test\"\n[mail]\nlog_only = true",
        "",
    )
    .await
    else {
        return;
    };
    let (_, h, _) = raw_get(&tls, "/healthz", None).await;
    assert_eq!(h[header::STRICT_TRANSPORT_SECURITY], "max-age=31536000");
    tls.drop().await;
}

#[tokio::test]
async fn widgets_and_cors_for_other_websites() {
    let Some(env) = Env::new().await else { return };
    let fan = Some("https://fan.example");
    assert_eq!(
        raw_get(&env, "/embed/status", None).await.0,
        StatusCode::NOT_FOUND,
        "module off"
    );
    let (_, h, _) = raw_get(&env, "/api/v1/site", fan).await;
    assert!(
        h.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
        "no CORS while off"
    );

    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    root.send(
        Method::PUT,
        "/admin/features",
        Some(json!({ "attendance": false, "widgets": true })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    root.post("/admin/news", json!({ "title": "<img src=x onerror=alert(1)> Patch", "markdown": "Neue **Karte**", "realm": "hr", "pinned": false, "published": true }))
        .await;
    sqlx::raw_sql(
        "INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`, `class`, `base_level`, `job_level`, `zeny`) VALUES
           (150201, 2000401, 0, 'Topspieler', 4008, 99, 70, 1234567), (150202, 2000402, 0, 'Zweiter', 4010, 98, 70, 5);
         INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`, `group_id`) VALUES
           (2000401, 'w1', 'x', 'M', 'a@b.c', 0), (2000402, 'w2', 'x', 'F', 'a@b.c', 0);",
    )
    .execute(&env.my)
    .await
    .unwrap();

    let (s, h, html) = raw_get(&env, "/embed/status?realm=hr&lang=de", None).await;
    assert_eq!(s, StatusCode::OK);
    let csp = h[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(
        csp.ends_with("frame-ancestors *") && !csp.contains("script-src"),
        "{csp}"
    );
    assert!(h.get(header::X_FRAME_OPTIONS).is_none() && h.get(header::SET_COOKIE).is_none());
    assert!(
        html.contains("Status unbekannt") && !html.contains("<script"),
        "{html}"
    );

    let (_, _, html) = raw_get(&env, "/embed/news?realm=hr&lang=en&appearance=light", None).await;
    assert!(
        html.contains("class=\"light\"")
            && html.contains("&lt;img src=x onerror=alert(1)&gt; Patch"),
        "{html}"
    );
    assert!(html.contains("Neue Karte") && !html.contains("<img src=x"));

    let (s, _, html) = raw_get(
        &env,
        "/embed/rankings?realm=hr&type=zeny&limit=1&lang=en",
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        html.contains("Richest players")
            && html.contains("Topspieler")
            && html.contains("1\u{202f}234\u{202f}567"),
        "{html}"
    );
    assert!(!html.contains("Zweiter"), "limit 1");
    for missing in [
        "/embed/rankings?type=nope",
        "/embed/forum",
        "/embed/status?realm=nope",
    ] {
        assert_eq!(
            raw_get(&env, missing, None).await.0,
            StatusCode::NOT_FOUND,
            "{missing}"
        );
    }

    // CORS: every site reads public data; nothing behind a session, nothing that changes state.
    let (_, h, _) = raw_get(&env, "/api/v1/realms/hr/rankings/base", fan).await;
    assert_eq!(h[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    assert!(h.get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS).is_none());
    for closed in [
        "/api/v1/auth/session",
        "/api/v1/me/inbox",
        "/api/v1/admin/overview",
    ] {
        let (_, h, _) = raw_get(&env, closed, fan).await;
        assert!(
            h.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
            "{closed}"
        );
    }
    let (_, h, _) = raw_get(&env, "/api/v1/site", Some("http://cp.test")).await;
    assert!(
        h.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none(),
        "same origin"
    );
    env.drop().await;
}

#[tokio::test]
async fn widgets_only_for_listed_sites() {
    let extra = "[public]\nembed_origins = [\"https://example.org\"]\n[features]\nwidgets = true\n";
    let Some(env) = Env::with_toml(extra, "").await else {
        return;
    };
    let (s, h, _) = raw_get(&env, "/embed/status", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        h[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .ends_with("frame-ancestors 'self' https://example.org")
    );
    let (_, h, _) = raw_get(&env, "/api/v1/status", Some("https://example.org")).await;
    assert_eq!(
        (
            h[header::ACCESS_CONTROL_ALLOW_ORIGIN].to_str().unwrap(),
            h[header::VARY].to_str().unwrap()
        ),
        ("https://example.org", "Origin")
    );
    let (_, h, _) = raw_get(&env, "/api/v1/status", Some("https://other.example")).await;
    assert!(h.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
    env.drop().await;
}

#[tokio::test]
async fn shop_try_on_dresses_the_own_character_like_the_game() {
    let Some(rathena) = var("RATHENA_DIR") else {
        return;
    };
    let seen: Arc<std::sync::Mutex<Vec<Value>>> = Arc::default();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image::RgbaImage::new(150, 180))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let fake = {
        let seen = seen.clone();
        axum::Router::new().route(
            "/render",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let (seen, png) = (seen.clone(), png.clone());
                async move {
                    seen.lock().unwrap().push(body);
                    (StatusCode::OK, png)
                }
            }),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), "tok").unwrap();
    let path = |p: &std::path::Path| p.display().to_string().replace('\\', "/");
    let Some(env) = Env::with_toml(
        &format!(
            "data_dir = \"{}\"\n[preview]\nzrenderer_url = \"http://127.0.0.1:{port}\"\ntoken_file = \"{}\"",
            path(dir.path()),
            path(&dir.path().join("token"))
        ),
        &format!("mode = \"pre-renewal\"\ndelivery = \"claim\"\ndata = {{ source = \"dir\", path = \"{rathena}\" }}"),
    )
    .await
    else {
        return;
    };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "gamepass1");
    sqlx::raw_sql(AssertSqlSafe(format!(
        "INSERT INTO `login` (`account_id`, `userid`, `user_pass`, `sex`, `email`) VALUES (2000001, 'annagame', '{md5}', 'F', 'a@b.c');
         INSERT INTO `char` (`char_id`, `account_id`, `char_num`, `name`, `class`, `sex`, `hair`, `hair_color`, `head_top`, `head_bottom`, `robe`) VALUES
           (150001, 2000001, 0, 'Anna', 4012, 'F', 18, 3, 311, 50, 1);"
    )))
    .execute(&env.my)
    .await
    .unwrap();
    let mut root = admin_client(&env).await;
    root.enroll_totp().await;
    let csrf = root.csrf.clone().unwrap();
    root.send(
        Method::PUT,
        "/admin/features",
        Some(json!({ "attendance": false, "shop": true })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    let (_, helm) = root
        .post(
            "/admin/shop/products",
            json!({ "name": "Sphinx", "items": [{ "nameid": 19501, "amount": 1 }], "currency": "credits", "price": 1 }),
        )
        .await;
    let helm = helm["id"].as_str().unwrap().to_string();
    let (_, glasses) = root
        .post(
            "/admin/shop/products",
            json!({ "name": "Shades", "items": [{ "nameid": 19504, "amount": 1 }], "currency": "credits", "price": 1 }),
        )
        .await;
    let glasses = glasses["id"].as_str().unwrap().to_string();
    let mut anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    anna.post(
        "/me/realms/hr/game-accounts/link",
        json!({ "userid": "annagame", "password": "gamepass1" }),
    )
    .await;
    let bob = env
        .signup("bob@cp.test", "Bob", "bob password 12", true)
        .await;
    let (_, shop) = anna.get("/shop").await;
    let slots = |id: &str| {
        shop["products"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()["slots"]
            .clone()
    };
    assert_eq!(
        (slots(&helm), slots(&glasses)),
        (json!(["top", "low"]), json!(["mid"]))
    );

    // On her own Assassin Cross: the helm (top and lower slot) replaces her hat and empties the lower slot.
    let (s, ct, _) = anna
        .get_bytes(&format!(
            "/me/shop/preview?products={helm}&realm=hr&char=150001"
        ))
        .await;
    assert_eq!((s, ct.as_str()), (StatusCode::OK, "image/png"));
    let req = seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (
            &req["job"],
            &req["gender"],
            &req["headgear"],
            &req["garment"],
            &req["head"]
        ),
        (
            &json!(["4012"]),
            &json!(0),
            &json!([137]),
            &json!(1),
            &json!(18)
        ),
        "{req}"
    );
    // Not hers: as if it did not exist.
    assert_eq!(
        bob.get_bytes(&format!(
            "/me/shop/preview?products={helm}&realm=hr&char=150001"
        ))
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    // Visitors see it on a Novice; a whole outfit at once, the glasses in the middle slot.
    let (s, _, _) = env
        .client()
        .get_bytes(&format!("/shop/preview?products={helm},{glasses}&gender=f"))
        .await;
    assert_eq!(s, StatusCode::OK);
    let req = seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (&req["job"], &req["gender"], &req["headgear"]),
        (&json!(["0"]), &json!(0), &json!([137, 12]))
    );
    // Turned around and walking: the game's action for that direction, every frame; the outfit stays on.
    let (s, _, _) = env
        .client()
        .get_bytes(&format!(
            "/shop/preview?products={helm},{glasses}&gender=f&dir=5&pose=walk"
        ))
        .await;
    assert_eq!(s, StatusCode::OK);
    let req = seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (&req["action"], &req["frame"], &req["headgear"]),
        (&json!(13), &json!(-1), &json!([137, 12]))
    );
    let (s, _, _) = anna
        .get_bytes(&format!(
            "/me/shop/preview?products={helm}&realm=hr&char=150001&dir=4&pose=sit"
        ))
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(seen.lock().unwrap().last().unwrap()["action"], 20);
    for bad in ["dir=8", "pose=dance"] {
        assert_eq!(
            env.client()
                .get_bytes(&format!("/shop/preview?products={helm}&{bad}"))
                .await
                .0,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}"
        );
    }
    assert_eq!(
        env.client().get_bytes("/shop/preview?products=").await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let cache = |uri: String| {
        let mut req = Request::builder().uri(uri).body(Body::empty()).unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
            "10.9.9.9".parse().unwrap(),
            40000,
        )));
        let app = env.app.clone();
        async move { app.oneshot(req).await.unwrap().headers()[header::CACHE_CONTROL].clone() }
    };
    assert_eq!(
        cache(format!("/api/v1/shop/preview?products={helm}&gender=m")).await,
        "public, max-age=300",
        "the API guard keeps a handler's own caching"
    );
    assert_eq!(cache("/api/v1/shop".into()).await, "no-store");
    let nine = (0..9)
        .map(|_| uuid::Uuid::new_v4().to_string())
        .collect::<Vec<_>>()
        .join(",");
    assert_eq!(
        env.client()
            .get_bytes(&format!("/shop/preview?products={nine}"))
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // Nothing to wear: no picture.
    root.send(
        Method::PUT,
        "/admin/shop/settings",
        Some(json!({ "policy": "any" })),
        &[("x-csrf-token", &csrf)],
    )
    .await;
    let (_, potion) = root
        .post(
            "/admin/shop/products",
            json!({ "name": "Potions", "items": [{ "nameid": 501, "amount": 5 }], "currency": "credits", "price": 1 }),
        )
        .await;
    let potion = potion["id"].as_str().unwrap();
    let (_, shop) = anna.get("/shop").await;
    assert!(
        shop["products"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == potion && p["wearable"] == false)
    );
    assert_eq!(
        env.client()
            .get_bytes(&format!("/shop/preview?products={potion}"))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    env.drop().await;
}

/// A raw request to the whole app (pages outside `/api/v1`): status, `Location`, `Set-Cookie` pairs and body.
async fn raw(
    env: &Env,
    method: Method,
    uri: &str,
    cookie: &str,
    headers: &[(&str, &str)],
    form: Option<&str>,
) -> (StatusCode, String, Vec<String>, Value) {
    let mut req = Request::builder().method(method).uri(uri);
    if !cookie.is_empty() {
        req = req.header(header::COOKIE, cookie);
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let body = match form {
        Some(f) => {
            req = req.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
            Body::from(f.to_owned())
        }
        None => Body::empty(),
    };
    let mut req = req.body(body).unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "10.8.8.8".parse().unwrap(),
        4000,
    )));
    let res = env.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let location = res
        .headers()
        .get(header::LOCATION)
        .map(|l| l.to_str().unwrap().to_string())
        .unwrap_or_default();
    let cookies = res
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
        .collect();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, location, cookies, json)
}

/// Like [`raw`] with a JSON body (and the header the API wants from pages without a CSRF token).
async fn raw_json(
    env: &Env,
    method: Method,
    uri: &str,
    cookie: &str,
    body: &str,
) -> (StatusCode, String, Vec<String>, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-midgardcp", "1");
    if !cookie.is_empty() {
        req = req.header(header::COOKIE, cookie);
    }
    let mut req = req.body(Body::from(body.to_owned())).unwrap();
    req.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        "10.8.8.9".parse().unwrap(),
        4000,
    )));
    let res = env.app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let location = res
        .headers()
        .get(header::LOCATION)
        .map(|l| l.to_str().unwrap().to_string())
        .unwrap_or_default();
    let cookies = res
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string())
        .collect();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        location,
        cookies,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn query_param(url: &str, key: &str) -> String {
    let q = url.split_once('?').map(|(_, q)| q).unwrap_or_default();
    q.split('&')
        .find_map(|p| p.strip_prefix(&format!("{key}=")))
        .unwrap_or_default()
        .to_string()
}

#[tokio::test]
async fn forum_sign_up_goes_to_the_registration_and_back_to_the_forum() {
    let secret = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(secret.path(), "forum-secret-for-tests\n").unwrap();
    let sso = format!(
        "[[sso.client]]\nid = \"forum\"\nredirect_uris = [\"https://board.test/auth/generic\"]\nstart_url = \"https://board.test/auth/generic\"\nsecret_file = \"{}\"\n[[sso.client]]\nid = \"other\"\nredirect_uris = [\"https://other.test/cb\"]\nsecret_file = \"{}\"\n",
        secret.path().display(),
        secret.path().display()
    );
    let Some(env) = Env::with_realm(&sso).await else {
        return;
    };
    // Unknown client, or one without a start_url: an error page.
    for bad in [
        "/sso/signup",
        "/sso/signup?client=nope",
        "/sso/signup?client=other",
    ] {
        let (s, loc, _, _) = raw(&env, Method::GET, bad, "", &[], None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
        assert!(loc.is_empty());
    }
    // The site's own "Forum" link starts the client's sign-in.
    let (s, loc, _, _) = raw(&env, Method::GET, "/sso/go", "", &[], None).await;
    assert_eq!(
        (s, loc.as_str()),
        (StatusCode::SEE_OTHER, "https://board.test/auth/generic")
    );
    let (s, _, _, _) = raw(&env, Method::GET, "/sso/go?client=other", "", &[], None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // The registration opens, the way back waits in a cookie.
    let (s, loc, cookies, _) =
        raw(&env, Method::GET, "/sso/signup?client=forum", "", &[], None).await;
    assert_eq!((s, loc.as_str()), (StatusCode::SEE_OTHER, "/register"));
    let pending = cookies
        .iter()
        .find(|c| c.starts_with("midgard_sso="))
        .expect("pending cookie")
        .clone();
    // Once signed in, /me leads back to the forum's own sign-in (not to /sso/authorize).
    let anna = env
        .signup("anna@cp.test", "Anna Beispiel", "anna password 1", true)
        .await;
    let with_pending = format!(
        "{}={}; {pending}",
        anna.cookie_name,
        anna.cookie.clone().unwrap()
    );
    let (s, loc, cookies, _) = raw(&env, Method::GET, "/me", &with_pending, &[], None).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert_eq!(loc, "https://board.test/auth/generic");
    assert!(
        cookies.iter().any(|c| c == "midgard_sso="),
        "cookie cleared"
    );
    env.drop().await;
}

#[tokio::test]
async fn magic_link_by_user_name_or_address() {
    let Some(env) = Env::with_toml("", "").await else {
        return;
    };
    let _ = env
        .signup("kai@cp.test", "Kai Sert", "kai password 12", true)
        .await;
    let mut c = env.client();
    let username = username_for("Kai Sert");
    for who in [
        username.as_str(),
        username.to_uppercase().as_str(),
        "kai@cp.test",
    ] {
        let (s, _) = c
            .post("/auth/login-code/request", json!({ "email": who }))
            .await;
        assert_eq!(s, StatusCode::ACCEPTED, "{who}");
    }
    assert_eq!(
        env.mails
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.0 == "kai@cp.test" && m.1 == "Sign in")
            .count(),
        3
    );
    // A name nobody has: the same answer, no mail.
    let before = env.mails.lock().unwrap().len();
    let (s, _) = c
        .post(
            "/auth/login-code/request",
            json!({ "email": "nobody here" }),
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED);
    assert_eq!(env.mails.lock().unwrap().len(), before);
    // The code from that mail signs in when the user name is given instead of the address.
    let (_, code) = link_and_code(&env, "kai@cp.test");
    let (s, b) = c
        .post(
            "/auth/login-code",
            json!({ "email": username, "code": code }),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    env.drop().await;
}

#[tokio::test]
async fn sso_provider_signs_people_in_to_the_forum() {
    let secret = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(secret.path(), "forum-secret-for-tests\n").unwrap();
    let sso = format!(
        "[[sso.client]]\nid = \"forum\"\nredirect_uris = [\"https://board.test/auth/generic\"]\nsecret_file = \"{}\"\n",
        secret.path().display()
    );
    let Some(env) = Env::with_realm(&sso).await else {
        return;
    };
    let cb = "https%3A%2F%2Fboard.test%2Fauth%2Fgeneric";
    let authorize =
        format!("/sso/authorize?response_type=code&client_id=forum&redirect_uri={cb}&state=xyz");

    // Unknown client or redirect URI: an error page, never a redirect.
    for bad in [
        "/sso/authorize?response_type=code&client_id=nope&redirect_uri=https%3A%2F%2Fboard.test%2Fauth%2Fgeneric",
        "/sso/authorize?response_type=code&client_id=forum&redirect_uri=https%3A%2F%2Fevil.test%2Fcb",
        "/sso/authorize?response_type=code&client_id=forum&redirect_uri=https%3A%2F%2Fboard.test%2Fauth%2Fgeneric%2Fx",
    ] {
        let (s, loc, _, _) = raw(&env, Method::GET, bad, "", &[], None).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{bad}");
        assert!(loc.is_empty());
    }

    // Not signed in: to the sign-in page, the request waits in a cookie.
    let (s, loc, cookies, _) = raw(&env, Method::GET, &authorize, "", &[], None).await;
    assert_eq!((s, loc.as_str()), (StatusCode::SEE_OTHER, "/login"));
    let pending = cookies
        .iter()
        .find(|c| c.starts_with("midgard_sso="))
        .expect("pending cookie")
        .clone();

    // An address that is not confirmed yet: no code.
    let unconfirmed = env
        .signup("new@cp.test", "Newbie", "new password 12345", false)
        .await;
    let session = |c: &Client| format!("{}={}", c.cookie_name, c.cookie.clone().unwrap());
    let (s, _, _, _) = raw(
        &env,
        Method::GET,
        &authorize,
        &session(&unconfirmed),
        &[],
        None,
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // Signed in (after the sign-in page): /me carries on with the waiting request, then a code arrives.
    let anna = env
        .signup("anna@cp.test", "Anna Beispiel", "anna password 1", true)
        .await;
    let with_pending = format!("{}; {pending}", session(&anna));
    let (s, loc, _, _) = raw(&env, Method::GET, "/me", &with_pending, &[], None).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert!(loc.starts_with("/sso/authorize?"), "{loc}");
    let (s, loc, cookies, _) = raw(&env, Method::GET, &loc, &with_pending, &[], None).await;
    assert_eq!(s, StatusCode::SEE_OTHER);
    assert!(
        loc.starts_with("https://board.test/auth/generic?code="),
        "{loc}"
    );
    assert_eq!(query_param(&loc, "state"), "xyz");
    assert!(
        cookies.iter().any(|c| c == "midgard_sso="),
        "pending cookie is cleared"
    );
    let code = query_param(&loc, "code");

    // Without a waiting request /me is just the web app.
    let (s, _, _, _) = raw(&env, Method::GET, "/me", &session(&anna), &[], None).await;
    assert_ne!(s, StatusCode::SEE_OTHER);

    let form = |code: &str, extra: &str| {
        format!("grant_type=authorization_code&code={code}&redirect_uri={cb}{extra}")
    };
    let basic = "Basic Zm9ydW06Zm9ydW0tc2VjcmV0LWZvci10ZXN0cw=="; // forum:forum-secret-for-tests
    let wrong = "Basic Zm9ydW06bm9wZQ=="; // forum:nope

    // The client must prove itself, and the redirect URI must match.
    let (s, _, _, b) = raw(
        &env,
        Method::POST,
        "/sso/token",
        "",
        &[("authorization", wrong)],
        Some(&form(&code, "")),
    )
    .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("invalid_client"))
    );
    let (s, _, _, b) = raw(
        &env,
        Method::POST,
        "/sso/token",
        "",
        &[("authorization", basic)],
        Some(&format!(
            "grant_type=authorization_code&code={code}&redirect_uri=https%3A%2F%2Fevil.test%2Fcb"
        )),
    )
    .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_grant"))
    );

    // The code works once.
    let (s, _, _, b) = raw(
        &env,
        Method::POST,
        "/sso/token",
        "",
        &[("authorization", basic)],
        Some(&form(&code, "")),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    assert_eq!(b["token_type"], "Bearer");
    let access = b["access_token"].as_str().unwrap().to_string();
    let (s, _, _, b) = raw(
        &env,
        Method::POST,
        "/sso/token",
        "",
        &[("authorization", basic)],
        Some(&form(&code, "")),
    )
    .await;
    assert_eq!(
        (s, b["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_grant"))
    );

    // Who is it?
    let bearer = format!("Bearer {access}");
    let (s, _, _, u) = raw(
        &env,
        Method::GET,
        "/sso/userinfo",
        "",
        &[("authorization", &bearer)],
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{u}");
    assert_eq!(u["email"], "anna@cp.test");
    assert_eq!(u["name"], "AnnaBeispiel");
    assert_eq!(u["email_verified"], true);
    let handle = u["handle"].as_str().unwrap();
    assert!(handle.starts_with("bro-") && handle.len() == 16, "{handle}");
    let id = u["sub"].as_str().unwrap();
    assert_eq!(
        handle[4..],
        id.replace('-', "")[20..],
        "the random end of the id, not its time"
    );
    for auth in ["Bearer nonsense", ""] {
        let h: &[(&str, &str)] = if auth.is_empty() {
            &[]
        } else {
            &[("authorization", auth)]
        };
        let (s, _, _, _) = raw(&env, Method::GET, "/sso/userinfo", "", h, None).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
    }
    // A token is not a code and a code is not a token.
    let (s, _, _, _) = raw(
        &env,
        Method::POST,
        "/sso/token",
        "",
        &[("authorization", basic)],
        Some(&form(&access, "")),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _, _) = raw(
        &env,
        Method::GET,
        "/sso/userinfo",
        "",
        &[("authorization", &format!("Bearer {code}"))],
        None,
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // PKCE: the verifier has to match the challenge (RFC 7636 appendix B).
    let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let pkce = format!("{authorize}&code_challenge={challenge}&code_challenge_method=S256");
    let get_code = || async {
        let (_, loc, _, _) = raw(&env, Method::GET, &pkce, &session(&anna), &[], None).await;
        query_param(&loc, "code")
    };
    let c1 = get_code().await;
    let (s, _, _, _) = raw(
        &env,
        Method::POST,
        "/sso/token",
        "",
        &[("authorization", basic)],
        Some(&form(&c1, "")),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "missing verifier");
    let c2 = get_code().await;
    let (s, _, _, _) = raw(
        &env,
        Method::POST,
        "/sso/token",
        "",
        &[("authorization", basic)],
        Some(&form(
            &c2,
            "&code_verifier=dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXl",
        )),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "wrong verifier");
    let c3 = get_code().await;
    let (s, _, _, _) = raw(
        &env,
        Method::POST,
        "/sso/token",
        "",
        &[("authorization", basic)],
        Some(&form(&c3, &format!("&code_verifier={verifier}"))),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (_, loc, _, _) = raw(
        &env,
        Method::GET,
        &format!("{authorize}&code_challenge={challenge}&code_challenge_method=plain"),
        &session(&anna),
        &[],
        None,
    )
    .await;
    assert_eq!(query_param(&loc, "error"), "invalid_request");
    env.drop().await;
}

#[tokio::test]
async fn a_game_account_made_by_hand_is_taken_over_with_its_password() {
    let Some(env) = Env::new().await else { return };
    let md5 = midgard_rathena::password::hash(midgard_core::PasswordScheme::Md5, "oldpass1");
    sqlx::query(
        "INSERT INTO login (userid, user_pass, sex, email, group_id) VALUES ('Oldtimer', ?, 'M', '', 99)",
    )
    .bind(&md5)
    .execute(&env.my)
    .await
    .unwrap();
    let mut c = env.client();
    for (pw, game_pw) in [
        ("new-master-pass-1", None),
        ("new-master-pass-1", Some("wrong-pass")),
    ] {
        let mut body = json!({ "email": "old@cp.test", "username": "Oldtimer", "password": pw });
        if let Some(g) = game_pw {
            body["game_password"] = json!(g);
        }
        let (s, b) = c.post("/auth/register", body).await;
        assert_eq!(
            (s, b["code"].as_str()),
            (StatusCode::CONFLICT, Some("username_taken")),
            "without its password the name stays taken"
        );
    }
    let (s, b) = c.post("/auth/register", json!({ "email": "old@cp.test", "username": "Oldtimer", "password": "new-master-pass-1", "game_password": "oldpass1" })).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = 'old@cp.test'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    let t = midgard_store::accounts::email_token(&env.pg, id, "verify", 1)
        .await
        .unwrap();
    assert_eq!(
        c.post("/auth/verify-email", json!({ "token": t })).await.0,
        StatusCode::OK
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM login WHERE userid = 'Oldtimer'")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(n, 1, "no second game account");
    let (pass, group): (String, i32) =
        sqlx::query_as("SELECT user_pass, group_id FROM login WHERE userid = 'Oldtimer'")
            .fetch_one(&env.my)
            .await
            .unwrap();
    assert_eq!(
        (pass, group),
        (md5, 99),
        "the game account is left as it was"
    );
    let linked: Vec<(String, bool)> =
        sqlx::query_as("SELECT userid, created_by_cp FROM game_account_link WHERE account_id = $1")
            .bind(id)
            .fetch_all(&env.pg)
            .await
            .unwrap();
    assert_eq!(linked, vec![("Oldtimer".to_string(), false)]);
    let (s, b) = env
        .client()
        .post("/auth/register", json!({ "email": "thief@cp.test", "username": "Another One", "password": "thief-pass-123", "game_username": "Oldtimer", "game_password": "oldpass1" }))
        .await;
    assert_eq!(
        (s, b["code"].as_str()),
        (StatusCode::CONFLICT, Some("game_username_taken")),
        "a game account that is linked already cannot be taken over: {b}"
    );
    env.drop().await;
}

#[tokio::test]
async fn a_realm_can_skip_the_game_account_at_sign_up() {
    let Some(env) = Env::with_realm("signup_game_account = false").await else {
        return;
    };
    let long = "a master password that is far too long for the game";
    let (s, b) = env
        .client()
        .post(
            "/auth/register",
            json!({ "email": "solo@cp.test", "username": "Solo_one", "password": long }),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::ACCEPTED,
        "no game password needed without game accounts: {b}"
    );
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = 'solo@cp.test'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    let waiting: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT signup_secret FROM account WHERE id = $1")
            .bind(id)
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert!(waiting.is_none(), "nothing to wait for");
    let t = midgard_store::accounts::email_token(&env.pg, id, "verify", 1)
        .await
        .unwrap();
    assert_eq!(
        env.client()
            .post("/auth/verify-email", json!({ "token": t }))
            .await
            .0,
        StatusCode::OK
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM login WHERE userid = 'Solo_one'")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(n, 0);
    env.drop().await;
}

#[tokio::test]
async fn a_realm_that_is_down_neither_blocks_sign_up_nor_loses_its_game_account() {
    let Some(env) = Env::with_realm(
        r#"
        [[realm]]
        id = "gone"
        name = "Gone"
        password_scheme = "md5"
        db = { url = "mysql://x:y@127.0.0.1:9/none", write_url = "mysql://x:y@127.0.0.1:9/none" }
        "#,
    )
    .await
    else {
        return;
    };
    let (s, b) = env
        .client()
        .post(
            "/auth/register",
            json!({ "email": "wait@cp.test", "username": "Waiting_one", "password": "waiting-pw-1" }),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::ACCEPTED,
        "an unreachable realm is not a reason to refuse: {b}"
    );
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = 'wait@cp.test'")
        .fetch_one(&env.pg)
        .await
        .unwrap();
    let t = midgard_store::accounts::email_token(&env.pg, id, "verify", 1)
        .await
        .unwrap();
    let (s, _) = env
        .client()
        .post("/auth/verify-email", json!({ "token": t }))
        .await;
    assert_eq!(s, StatusCode::OK);
    let made: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM login WHERE userid = 'Waiting_one'")
        .fetch_one(&env.my)
        .await
        .unwrap();
    assert_eq!(made, 1, "the reachable realm got its game account");
    let waiting: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT signup_secret FROM account WHERE id = $1")
            .bind(id)
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert!(
        waiting.is_some(),
        "the data stays for the realm that was down"
    );
    // A later pass does not make a second account where there is one already
    crate::signup::retry_waiting(&env.state).await;
    let links: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM game_account_link WHERE account_id = $1")
            .bind(id)
            .fetch_one(&env.pg)
            .await
            .unwrap();
    assert_eq!(links, 1);
    env.drop().await;
}

#[tokio::test]
async fn a_provider_address_can_sign_in_to_the_account_with_that_address() {
    let (base, idp) = mock_idp().await;
    let dir = tempfile::tempdir().unwrap();
    let google = dir.path().join("g");
    std::fs::write(&google, "g00gle").unwrap();
    let extra = format!(
        "[oauth]\nlink_verified_email = true\n\
         [oauth.google]\nclient_id = \"g1\"\nclient_secret_file = \"{}\"\nendpoint_base = \"{base}\"\n",
        google.display()
    );
    let Some(env) = Env::with_toml(&extra, "").await else {
        return;
    };
    let set = |email: &str, verified: bool, sub: &str| {
        idp.lock().unwrap().claims = json!({ "iss": "https://accounts.google.com", "aud": "g1", "sub": sub, "email": email, "email_verified": verified, "name": "G", "exp": 4102444800u64 });
    };
    let _anna = env
        .signup("anna@cp.test", "Anna", "anna password 1", true)
        .await;
    let _bob = env
        .signup("bob@cp.test", "Bob_x", "bob password 1", false)
        .await;

    // The provider does not vouch for the address: nothing is linked.
    set("anna@cp.test", false, "g-1");
    let to = Browser::new().sign_in(&env, &idp, "google", "login").await;
    assert!(
        !to.starts_with("/me"),
        "an unconfirmed provider address does not sign in: {to}"
    );

    // An address the provider confirmed signs in to the account that has it, and the identity is linked.
    set("anna@cp.test", true, "g-1");
    let mut b = Browser::new();
    assert_eq!(b.sign_in(&env, &idp, "google", "login").await, "/me");
    assert_eq!(b.session(&env).await["account"]["email"], "anna@cp.test");
    assert_eq!(
        Browser::new().sign_in(&env, &idp, "google", "login").await,
        "/me",
        "the next time the identity itself is found"
    );
    let linked: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM account_identity WHERE provider = 'google' AND subject = 'g-1'",
    )
    .fetch_one(&env.pg)
    .await
    .unwrap();
    assert_eq!(linked, 1);

    // Another Google identity with Anna's address: she has Google linked already, so she decides under Security.
    set("anna@cp.test", true, "g-2");
    assert_eq!(
        Browser::new().sign_in(&env, &idp, "google", "login").await,
        "/login?oauth_error=account_exists&provider=google"
    );
    // An account whose own address is unconfirmed is never taken over this way.
    set("bob@cp.test", true, "g-3");
    assert_eq!(
        Browser::new().sign_in(&env, &idp, "google", "login").await,
        "/login?oauth_error=account_exists&provider=google"
    );
    env.drop().await;
}
