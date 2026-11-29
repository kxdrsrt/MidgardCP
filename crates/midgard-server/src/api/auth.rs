//! Setup, registration, sign-in (with second factor), sign-out, e-mail confirmation, password reset and change,
//! TOTP enrolment. Rules: docs/04-security.md §2–3.
//!
//! Lockout rule: only *failed* attempts count, per (target, client network) and with a larger budget per target,
//! so somebody else cannot lock an account by sending requests for it.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum_extra::extract::cookie::CookieJar;
use blake2::{Blake2b, Digest, digest::consts::U32};
use midgard_core::{password, totp};
use midgard_store::accounts::{self, Account};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{
    ApiError, ApiResult, Authed, ClientIp, Limits, MaybeSession, PendingMfa, Problem, SessionToken,
    check_display_name, check_email, locale,
};
use crate::app::AppState;
use crate::mail;

const TOTP_LABEL: &str = "totp-secret";
/// Failed attempts per (target, client network) and per target in one window (`api::FAIL_WINDOW`).
const FAIL_PAIR: u32 = 5;
const FAIL_TARGET: u32 = 50;
/// The same per hour: a guesser who stays under the short limits is stopped after this many.
const FAIL_PAIR_HOUR: u32 = 15;
const FAIL_TARGET_HOUR: u32 = 100;

#[derive(Serialize, utoipa::ToSchema)]
pub struct SessionView {
    authenticated: bool,
    mfa_required: bool,
    must_enroll_2fa: bool,
    csrf_token: Option<String>,
    account: Option<AccountView>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct AccountView {
    id: String,
    email: String,
    display_name: String,
    /// Login name of the master account (also the name of its game accounts); `null` for accounts made before.
    username: Option<String>,
    email_verified: bool,
    is_admin: bool,
    /// Has a staff role (shows the staff pages; 2FA is required).
    is_staff: bool,
    has_totp: bool,
    /// Can confirm with a password (accounts made through Discord, Google, Apple or Steam may have none).
    has_password: bool,
    locale: String,
    /// Realm id the pages show first (`null`: the first realm); set with `PUT /me/preferences`.
    preferred_realm: Option<String>,
    /// Path of the profile picture (`/media/avatar/<file>`), `null` without one.
    avatar_url: Option<String>,
}

pub(crate) fn view(st: &AppState, a: Option<(&Account, bool, &str)>) -> SessionView {
    match a {
        None => SessionView {
            authenticated: false,
            mfa_required: false,
            must_enroll_2fa: false,
            csrf_token: None,
            account: None,
        },
        Some((a, mfa_passed, csrf)) => SessionView {
            authenticated: !a.has_totp || mfa_passed,
            mfa_required: a.has_totp && !mfa_passed,
            must_enroll_2fa: a.is_staff
                && !a.has_totp
                && st.api.config.security.require_2fa_for_admins,
            csrf_token: Some(csrf.to_string()),
            account: Some(AccountView {
                id: a.id.to_string(),
                email: a.email.clone(),
                display_name: a.display_name.clone(),
                username: a.username.clone(),
                email_verified: a.email_verified,
                is_admin: a.is_admin,
                is_staff: a.is_staff,
                has_totp: a.has_totp,
                has_password: a.password_hash.is_some(),
                locale: a.locale.clone(),
                preferred_realm: a.preferred_realm.clone(),
                avatar_url: a.avatar.as_deref().map(super::avatar::path),
            }),
        },
    }
}

/// Always a new token (session rotation on every change of the authentication level).
pub(crate) async fn start_session(
    st: &AppState,
    jar: CookieJar,
    account: &Account,
    mfa_passed: bool,
    ip: ClientIp,
) -> ApiResult<(CookieJar, Json<SessionView>)> {
    let s = accounts::create_session(
        &st.pg,
        account,
        mfa_passed,
        st.api.config.security.session_days,
        ip.0,
        None,
    )
    .await?;
    let jar = jar.add(st.api.session_cookie(s.token));
    Ok((
        jar,
        Json(view(st, Some((account, mfa_passed, &s.csrf_token)))),
    ))
}

pub(crate) async fn reload(st: &AppState, id: uuid::Uuid) -> ApiResult<Account> {
    accounts::by_id(&st.pg, id)
        .await?
        .ok_or(ApiError::unauthorized("not_signed_in"))
}

pub(crate) fn audit_bg(
    st: &AppState,
    actor: Option<uuid::Uuid>,
    action: &'static str,
    ip: ClientIp,
    details: serde_json::Value,
) {
    let pg = st.pg.clone();
    tokio::spawn(async move {
        if let Err(e) = accounts::audit(&pg, actor, action, None, None, ip.0, details).await {
            tracing::warn!("audit {action}: {e}");
        }
    });
}

/// Limits for mails to one address: per (address, client network) and per address.
pub(crate) fn mail_allowed(st: &AppState, email: &str, ip: &ClientIp) -> bool {
    let key = email.to_ascii_lowercase();
    Limits::check(&st.api.limits.mail_pair, format!("{key}|{}", ip.key())).is_ok()
        && Limits::check(&st.api.limits.mail_target, key).is_ok()
}

pub(crate) async fn send_verification(st: &AppState, a: &Account) -> ApiResult<()> {
    let token = accounts::email_token(&st.pg, a.id, "verify", 48).await?;
    let link = format!("{}/verify?token={token}", st.api.public_url());
    let m = mail::verify_mail(&a.locale, &a.display_name, &link);
    st.api.mailer.send(&a.email, m);
    Ok(())
}

/// Refuses early if the target is locked by failed attempts from this network or from everywhere.
fn fail_check(st: &AppState, target: &str, ip: &ClientIp) -> ApiResult<()> {
    let f = &st.api.limits.failures;
    let pair = format!("{target}|{}", ip.key());
    if f.blocked(&pair, FAIL_PAIR)
        || f.blocked(target, FAIL_TARGET)
        || f.blocked_long(&pair, FAIL_PAIR_HOUR)
        || f.blocked_long(target, FAIL_TARGET_HOUR)
    {
        return Err(ApiError::too_many());
    }
    Ok(())
}

fn fail_record(st: &AppState, target: &str, ip: &ClientIp) {
    let f = &st.api.limits.failures;
    f.record(&format!("{target}|{}", ip.key()));
    f.record(target);
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct SetupStatus {
    setup_required: bool,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct CheckMail {
    /// Always `check_mail`.
    status: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct Ended {
    ended: u64,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct TotpSetup {
    /// Base32, for manual entry.
    secret: String,
    otpauth_url: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct TotpConfirmed {
    #[serde(flatten)]
    session: SessionView,
    /// Shown once; each works once.
    recovery_codes: Vec<String>,
}

// ---------- setup ----------

/// Whether the first-boot setup is still open.
#[utoipa::path(get, path = "/setup/status", tag = "setup", responses((status = OK, body = SetupStatus, description = "Success")))]
pub async fn setup_status(State(st): State<AppState>) -> ApiResult<Json<SetupStatus>> {
    let open = !midgard_store::setup::admin_exists(&st.pg).await?;
    Ok(Json(SetupStatus {
        setup_required: open,
    }))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct SetupBody {
    token: String,
    email: String,
    display_name: String,
    password: String,
    locale: Option<String>,
}

/// Creates the first administrator with the setup token from the server log.
#[utoipa::path(post, path = "/setup", tag = "setup", request_body = SetupBody, responses((status = OK, body = SessionView, description = "Success"), (status = FORBIDDEN, body = Problem, content_type = "application/problem+json", description = "Not allowed (see `code`)"), (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found"), (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`")))]
pub async fn setup(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    Json(b): Json<SetupBody>,
) -> ApiResult<impl IntoResponse> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    // After the first administrator the route does not exist any more.
    if midgard_store::setup::admin_exists(&st.pg).await? {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "not_found"));
    }
    let email = check_email(&b.email)?;
    let name = check_display_name(&b.display_name)?;
    password::check_policy(&b.password).map_err(ApiError::bad)?;
    let hash = password::hash(&b.password);
    let id = midgard_store::setup::complete(
        &st.pg,
        b.token.trim(),
        &email,
        &name,
        &hash,
        locale(b.locale.as_deref()),
    )
    .await?
    .ok_or(ApiError::forbidden("setup_closed_or_bad_token"))?;
    audit_bg(
        &st,
        Some(id),
        "setup.admin_created",
        ip,
        json!({ "email": email }),
    );
    let account = reload(&st, id).await?;
    start_session(&st, jar, &account, true, ip).await
}

// ---------- session ----------

/// The current session (also when signed out), with the CSRF token for later writes.
#[utoipa::path(get, path = "/auth/session", tag = "auth", responses((status = OK, body = SessionView, description = "Success")))]
pub async fn session(
    State(st): State<AppState>,
    MaybeSession(s): MaybeSession,
) -> Json<SessionView> {
    Json(view(
        &st,
        s.as_ref()
            .map(|(a, s)| (a, s.mfa_passed, s.csrf_token.as_str())),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct RegisterBody {
    email: String,
    /// Login name of the master account, also the forum name (3–30 characters: letters, digits, spaces, `_ . -`).
    /// The game accounts get the same name if it fits the game (4–23 of `A-Z a-z 0-9 _`).
    username: String,
    password: String,
    /// Character gender of the game accounts, `M` (default) or `F`.
    #[serde(default)]
    sex: Option<String>,
    /// Name of the game accounts: needed only if the user name does not fit the game's limits, or should differ.
    #[serde(default)]
    game_username: Option<String>,
    /// Only if the master password does not fit the game's limits (4–23 printable ASCII, no spaces) or should differ.
    #[serde(default)]
    game_password: Option<String>,
    /// Profile picture, base64 or `data:` URL (PNG, JPEG, WebP or GIF); optional.
    #[serde(default)]
    avatar: Option<String>,
    locale: Option<String>,
}

/// Same answer whether the address is new or taken (no account probing): 202 and a mail. A new account gets a
/// confirmation link (the game accounts follow once it is used), an existing one a note with a link to the password
/// reset. A taken user name or an address of a throw-away mail service is refused.
#[utoipa::path(post, path = "/auth/register", tag = "auth", request_body = RegisterBody, responses((status = ACCEPTED, body = CheckMail, description = "Accepted"), (status = FORBIDDEN, body = Problem, content_type = "application/problem+json", description = "`registration_closed`"), (status = CONFLICT, body = Problem, content_type = "application/problem+json", description = "`username_taken`"), (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "`email_invalid`, `email_disposable`, `username_invalid`, `username_reserved`, `sex_invalid`, `game_username_required`, `game_username_invalid`, `game_username_taken`, `game_password_required`, `game_password_invalid`, `image_invalid` or a password policy code"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit")))]
pub async fn register(
    State(st): State<AppState>,
    ip: ClientIp,
    Json(b): Json<RegisterBody>,
) -> ApiResult<(StatusCode, Json<CheckMail>)> {
    if !st.api.config.security.open_registration {
        return Err(ApiError::forbidden("registration_closed"));
    }
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    let email = check_email(&b.email)?;
    crate::signup::check_signup_email(&st, &email)?;
    let name = crate::signup::check_username(&st, &b.username).await?;
    password::check_policy(&b.password).map_err(ApiError::bad)?;
    let secret = crate::signup::prepare(
        &st,
        &name,
        &b.password,
        b.game_username.as_deref(),
        b.game_password.as_deref(),
        b.sex.as_deref(),
    )
    .await?;
    let picture = super::avatar::prepare(b.avatar.as_deref())?;
    let loc = locale(b.locale.as_deref());
    let hash = password::hash(&b.password);
    match accounts::create_master(&st.pg, &email, &name, &hash, loc, secret.as_deref(), false)
        .await?
    {
        accounts::CreateMaster::Created(id) => {
            if let Some(p) = picture {
                let _ = super::avatar::save(&st, id, p).await;
            }
            let account = reload(&st, id).await?;
            send_verification(&st, &account).await?;
            audit_bg(&st, Some(id), "account.registered", ip, json!({}));
            crate::oauth::notify_registration(&st, id, &name);
        }
        accounts::CreateMaster::UsernameTaken => return Err(ApiError::conflict("username_taken")),
        accounts::CreateMaster::EmailTaken => {
            if mail_allowed(&st, &email, &ip)
                && let Some(existing) = accounts::by_email(&st.pg, &email).await?
            {
                let link = format!("{}/reset", st.api.public_url());
                let m =
                    mail::already_registered_mail(&existing.locale, &existing.display_name, &link);
                st.api.mailer.send(&existing.email, m);
            }
        }
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(CheckMail {
            status: "check_mail".into(),
        }),
    ))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct LoginBody {
    /// The e-mail address or the user name.
    email: String,
    password: String,
}

/// Signs in with e-mail and password; accounts with 2FA get a session that still needs `/auth/totp`.
#[utoipa::path(post, path = "/auth/login", tag = "auth", request_body = LoginBody, responses((status = OK, body = SessionView, description = "Signed in, or `mfa_required` when the second factor is missing"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = FORBIDDEN, body = Problem, content_type = "application/problem+json", description = "Not allowed (see `code`)"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`")))]
pub async fn login(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    Json(b): Json<LoginBody>,
) -> ApiResult<impl IntoResponse> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    // `email` takes the address or the user name of the master account.
    let ident = b.email.trim().to_ascii_lowercase();
    let valid = if ident.contains('@') {
        check_email(&ident).is_ok()
    } else {
        crate::signup::valid_master_name(b.email.trim())
    };
    if !valid {
        password::verify(&b.password, password::dummy_hash());
        return Err(ApiError::unauthorized("invalid_credentials"));
    }
    let email = ident;
    let target = format!("login:{email}");
    fail_check(&st, &target, &ip)?;
    let account = accounts::by_login(&st.pg, &email).await?;
    let stored = account.as_ref().and_then(|a| a.password_hash.clone());
    let ok = password::verify(
        &b.password,
        stored.as_deref().unwrap_or(password::dummy_hash()),
    );
    let Some(account) = account.filter(|_| ok && stored.is_some()) else {
        fail_record(&st, &target, &ip);
        audit_bg(
            &st,
            None,
            "auth.login_failed",
            ip,
            json!({ "email": email }),
        );
        return Err(ApiError::unauthorized("invalid_credentials"));
    };
    if account.status != "active" {
        return Err(ApiError::forbidden("account_locked"));
    }
    audit_bg(
        &st,
        Some(account.id),
        "auth.login",
        ip,
        json!({ "mfa": account.has_totp }),
    );
    start_session(&st, jar, &account, !account.has_totp, ip).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct CodeBody {
    code: String,
}

const RECOVERY_ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";

/// 80 random bits as 16 base32 characters, `xxxx-xxxx-xxxx-xxxx` (no 0/1/l/o to avoid misreading).
fn new_recovery_code() -> String {
    let mut bytes = [0u8; 10];
    rand::rng().fill_bytes(&mut bytes);
    let mut bits: u128 = 0;
    for b in bytes {
        bits = (bits << 8) | u128::from(b);
    }
    let chars: Vec<u8> = (0..16)
        .map(|i| RECOVERY_ALPHABET[((bits >> (75 - 5 * i)) & 31) as usize])
        .collect();
    let s = String::from_utf8(chars).expect("ASCII");
    format!("{}-{}-{}-{}", &s[0..4], &s[4..8], &s[8..12], &s[12..16])
}

/// Keyed with the server secret and salted with the account, so a database dump alone does not reveal codes.
fn recovery_hash(st: &AppState, account: uuid::Uuid, code: &str) -> String {
    let norm: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    let mut h = Blake2b::<U32>::new();
    h.update(st.api.key.derive("recovery-codes"));
    h.update(account.as_bytes());
    h.update(norm.as_bytes());
    h.finalize().iter().map(|x| format!("{x:02x}")).collect()
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Wrong second-factor codes per account in 24 h. Three codes are valid at a time (±1 step), so a guesser gets at most
/// 3 × 20 / 1 000 000 per day.
const MFA_FAILS_PER_DAY: i64 = 20;

/// Checks a TOTP code (each step once) or consumes a recovery code, within the daily cap (429 beyond it).
async fn second_factor_ok(st: &AppState, account: &Account, code: &str) -> ApiResult<bool> {
    let (attempt, recent) = accounts::mfa_attempt(&st.pg, account.id).await?;
    if recent > MFA_FAILS_PER_DAY {
        return Err(ApiError::too_many());
    }
    let ok = check_second_factor(st, account, code).await?;
    if ok {
        accounts::mfa_attempt_ok(&st.pg, attempt).await?;
    }
    Ok(ok)
}

async fn check_second_factor(st: &AppState, account: &Account, code: &str) -> ApiResult<bool> {
    let Some(row) = accounts::totp(&st.pg, account.id).await? else {
        return Ok(false);
    };
    if !row.confirmed {
        return Ok(false);
    }
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit()) {
        let secret =
            st.api.key.open(TOTP_LABEL, &row.secret_enc).map_err(|_| {
                ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "secret_key_changed")
            })?;
        if let Some(step) = totp::check(&secret, &digits, now_unix(), row.last_step.max(0) as u64) {
            return Ok(accounts::totp_use_step(&st.pg, account.id, step as i64).await?);
        }
        return Ok(false);
    }
    Ok(
        accounts::totp_use_recovery(&st.pg, account.id, &recovery_hash(st, account.id, code))
            .await?,
    )
}

/// Second step of the sign-in. The pending session is replaced by a new one (no session fixation).
#[utoipa::path(post, path = "/auth/totp", tag = "auth", request_body = CodeBody, responses((status = OK, body = SessionView, description = "Success"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`")))]
pub async fn login_totp(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    pending: PendingMfa,
    Json(b): Json<CodeBody>,
) -> ApiResult<impl IntoResponse> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    let target = format!("mfa:{}", pending.account.id);
    fail_check(&st, &target, &ip)?;
    if !second_factor_ok(&st, &pending.account, &b.code).await? {
        fail_record(&st, &target, &ip);
        audit_bg(
            &st,
            Some(pending.account.id),
            "auth.mfa_failed",
            ip,
            json!({}),
        );
        return Err(ApiError::unauthorized("invalid_code"));
    }
    accounts::delete_session_id(&st.pg, pending.session.id).await?;
    audit_bg(&st, Some(pending.account.id), "auth.mfa", ip, json!({}));
    start_session(&st, jar, &pending.account, true, ip).await
}

// ---------- sign-in with an e-mail code ----------

pub(crate) const CODE_MINUTES: i32 = 15;
/// Tries per code, and failed tries per account in 24 h over all codes. 6 digits leave a guesser at most
/// 20 / 1 000 000 per day.
const CODE_TRIES: i32 = 5;
const CODE_FAILS_PER_DAY: i64 = 20;

fn code_hash(st: &AppState, account: uuid::Uuid, code: &str) -> Vec<u8> {
    let digits: String = code.chars().filter(char::is_ascii_digit).collect();
    let mut h = Blake2b::<U32>::new();
    h.update(st.api.key.derive("login-codes"));
    h.update(account.as_bytes());
    h.update(digits.as_bytes());
    h.finalize().to_vec()
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct CodeRequest {
    /// The e-mail address or the user name.
    email: String,
}

/// Keyed hash of an e-mail link token (the link itself is never stored).
fn link_hash(st: &AppState, token: &str) -> Vec<u8> {
    let mut h = Blake2b::<U32>::new();
    h.update(st.api.key.derive("login-links"));
    h.update(token.trim().as_bytes());
    h.finalize().to_vec()
}

/// Sign-up codes are keyed with the address (there is no account yet).
fn signup_code_hash(st: &AppState, email: &str, code: &str) -> Vec<u8> {
    let digits: String = code.chars().filter(char::is_ascii_digit).collect();
    let mut h = Blake2b::<U32>::new();
    h.update(st.api.key.derive("signup-codes"));
    h.update(email.to_ascii_lowercase().as_bytes());
    h.update(digits.as_bytes());
    h.finalize().to_vec()
}

/// A 6-digit code ("123 456" for the mail) and a link token.
fn new_code_and_link() -> (String, String, String) {
    let n = rand::rng().next_u32() % 1_000_000;
    let code = format!("{n:06}");
    let shown = format!("{} {}", &code[..3], &code[3..]);
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    let token = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, b);
    (code, shown, token)
}

/// The link opens `/magic#<token>`: a fragment never reaches a server, and the page signs in only after a click, so
/// mail scanners that open links do not use them up.
fn magic_url(st: &AppState, token: &str) -> String {
    format!(
        "{}/magic#{token}",
        st.api.public_url().trim_end_matches('/')
    )
}

async fn send_login_link(st: &AppState, a: &Account) -> ApiResult<()> {
    let (code, shown, token) = new_code_and_link();
    midgard_store::login_code::create(
        &st.pg,
        a.id,
        &code_hash(st, a.id, &code),
        &link_hash(st, &token),
        CODE_MINUTES,
    )
    .await?;
    let m = mail::login_link_mail(
        &a.locale,
        &a.display_name,
        &magic_url(st, &token),
        &shown,
        CODE_MINUTES,
    );
    st.api.mailer.send(&a.email, m);
    Ok(())
}

/// Sends a sign-in link and code to a confirmed address. Always 202 (no account probing).
#[utoipa::path(post, path = "/auth/login-code/request", tag = "auth", request_body = CodeRequest,
    responses((status = ACCEPTED, description = "Accepted"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Turned off"),
        (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit")))]
pub async fn request_login_code(
    State(st): State<AppState>,
    ip: ClientIp,
    Json(b): Json<CodeRequest>,
) -> ApiResult<StatusCode> {
    if !st.api.config.security.login_by_email_code {
        return Err(ApiError::not_found());
    }
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    // The e-mail address or the user name; the answer is the same for both, known or not.
    let ident = b.email.trim();
    let account = if ident.contains('@') {
        match check_email(ident).map(|e| e.to_ascii_lowercase()) {
            Ok(email) => accounts::by_email(&st.pg, &email).await?,
            Err(_) => None,
        }
    } else if !ident.is_empty() && ident.chars().count() <= 64 {
        accounts::by_login(&st.pg, ident).await?
    } else {
        None
    };
    if let Some(a) = account
        && mail_allowed(&st, &a.email, &ip)
        && a.status == "active"
        && a.email_verified
    {
        send_login_link(&st, &a).await?;
    }
    Ok(StatusCode::ACCEPTED)
}

/// Mails a sign-up link and code; the account (with `identity` linked, if any) is made when one of them is used. An
/// address with an account gets a sign-in link (or, unconfirmed, the "already registered" mail) instead, so the
/// answer never tells whether an address is taken.
pub(crate) async fn signup_by_mail(
    st: &AppState,
    email: &str,
    name: &str,
    loc: &str,
    identity: Option<(&str, &str, &[u8])>,
    master: Option<midgard_store::login_code::SignupMaster<'_>>,
) -> ApiResult<()> {
    match accounts::by_email(&st.pg, email).await? {
        Some(a) if a.status == "active" && a.email_verified => send_login_link(st, &a).await?,
        Some(a) => {
            let link = format!("{}/reset", st.api.public_url());
            let m = mail::already_registered_mail(&a.locale, &a.display_name, &link);
            st.api.mailer.send(&a.email, m);
        }
        None => {
            let (code, shown, token) = new_code_and_link();
            midgard_store::login_code::create_signup(
                &st.pg,
                email,
                name,
                loc,
                identity,
                master,
                &link_hash(st, &token),
                &signup_code_hash(st, email, &code),
                CODE_MINUTES,
            )
            .await?;
            let m = mail::signup_link_mail(loc, name, &magic_url(st, &token), &shown, CODE_MINUTES);
            st.api.mailer.send(email, m);
        }
    }
    Ok(())
}

/// Cookie that ties a sign-up after Steam to the browser that started it.
pub(crate) const SIGNUP_BIND_COOKIE: &str = "midgard_signup_bind";

/// Keyed hash of the value in [`SIGNUP_BIND_COOKIE`].
pub(crate) fn signup_bind_hash(st: &AppState, value: &str) -> Vec<u8> {
    let mut h = Blake2b::<U32>::new();
    h.update(st.api.key.derive("signup-bind"));
    h.update(value.as_bytes());
    h.finalize().to_vec()
}

/// A new random value for [`SIGNUP_BIND_COOKIE`] and its hash.
pub(crate) fn new_signup_bind(st: &AppState) -> (String, Vec<u8>) {
    let mut b = [0u8; 32];
    rand::rng().fill_bytes(&mut b);
    let value = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, b);
    let hash = signup_bind_hash(st, &value);
    (value, hash)
}

/// Makes the account of a used sign-up and signs it in. A provider identity waiting with it is linked only in the
/// browser that started the sign-up; elsewhere the account is made without it (the mail proves the address, not who
/// brought the provider account).
async fn finish_signup(
    st: &AppState,
    jar: CookieJar,
    ip: ClientIp,
    s: midgard_store::login_code::Signup,
) -> ApiResult<(CookieJar, Json<SessionView>)> {
    let same_browser = match (&s.bind_hash, jar.get(SIGNUP_BIND_COOKIE)) {
        (Some(expected), Some(c)) => bool::from(subtle::ConstantTimeEq::ct_eq(
            expected.as_slice(),
            signup_bind_hash(st, c.value()).as_slice(),
        )),
        _ => false,
    };
    let jar = jar.remove(crate::oauth::removal(SIGNUP_BIND_COOKIE, "/"));
    let master = s.username.as_deref().zip(s.password_hash.as_deref());
    let id = match (&s.provider, &s.subject) {
        (Some(provider), Some(subject)) if same_browser => {
            midgard_store::identity::create_account(
                &st.pg,
                &s.email,
                true,
                &s.display_name,
                &s.locale,
                provider,
                subject,
                None,
                master,
            )
            .await?
        }
        _ => match master {
            Some((username, hash)) => match accounts::create_master(
                &st.pg, &s.email, username, hash, &s.locale, None, true,
            )
            .await?
            {
                accounts::CreateMaster::Created(id) => Some(id),
                _ => None,
            },
            None => {
                accounts::create_passwordless(&st.pg, &s.email, &s.display_name, &s.locale).await?
            }
        },
    }
    .ok_or(ApiError::unauthorized("invalid_link"))?;
    if let (Some(username), Some(secret)) = (s.username.as_deref(), s.secret.as_deref()) {
        crate::signup::provision(st, id, username, &s.email, secret).await;
    }
    let via = match &s.provider {
        Some(p) if same_browser => p.as_str(),
        _ => "email",
    };
    audit_bg(
        st,
        Some(id),
        "account.registered",
        ip,
        json!({ "via": via, "provider_dropped": s.provider.is_some() && !same_browser }),
    );
    crate::oauth::notify_registration(st, id, &s.display_name);
    let account = reload(st, id).await?;
    start_session(st, jar, &account, true, ip).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct MagicBody {
    /// The part after `#` in the link.
    token: String,
}

/// Signs in (or finishes a sign-up) with the link from the mail. Accounts with 2FA still need `/auth/totp`.
#[utoipa::path(post, path = "/auth/magic", tag = "auth", request_body = MagicBody,
    responses((status = OK, body = SessionView, description = "Signed in, or `mfa_required`"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "`invalid_link` (used, expired or unknown)"),
        (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit")))]
pub async fn magic(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    Json(b): Json<MagicBody>,
) -> ApiResult<impl IntoResponse> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    let hash = link_hash(&st, &b.token);
    if let Some(id) = midgard_store::login_code::use_link(&st.pg, &hash).await? {
        let account = reload(&st, id).await?;
        if account.status != "active" {
            return Err(ApiError::forbidden("account_locked"));
        }
        audit_bg(
            &st,
            Some(id),
            "auth.login_link",
            ip,
            json!({ "mfa": account.has_totp }),
        );
        return start_session(&st, jar, &account, !account.has_totp, ip).await;
    }
    if !st.api.config.security.open_registration {
        return Err(ApiError::unauthorized("invalid_link"));
    }
    match midgard_store::login_code::use_signup_link(&st.pg, &hash).await? {
        Some(s) => finish_signup(&st, jar, ip, s).await,
        None => Err(ApiError::unauthorized("invalid_link")),
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct CodeLogin {
    /// The e-mail address or the user name.
    email: String,
    code: String,
}

/// Signs in with the code from the mail. Accounts with 2FA still need `/auth/totp`.
#[utoipa::path(post, path = "/auth/login-code", tag = "auth", request_body = CodeLogin,
    responses((status = OK, body = SessionView, description = "Signed in, or `mfa_required`"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Wrong or expired code"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Turned off"),
        (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit")))]
pub async fn login_with_code(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    Json(b): Json<CodeLogin>,
) -> ApiResult<impl IntoResponse> {
    if !st.api.config.security.login_by_email_code {
        return Err(ApiError::not_found());
    }
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    // The e-mail address or the user name.
    let ident = b.email.trim();
    let email = if ident.contains('@') {
        let Ok(e) = check_email(ident).map(|e| e.to_ascii_lowercase()) else {
            return Err(ApiError::unauthorized("invalid_code"));
        };
        Some(e)
    } else if ident.is_empty() || ident.chars().count() > 64 {
        return Err(ApiError::unauthorized("invalid_code"));
    } else {
        None
    };
    let target = format!("code:{}", ident.to_ascii_lowercase());
    fail_check(&st, &target, &ip)?;
    let account = match &email {
        Some(e) => accounts::by_email(&st.pg, e).await?,
        None => accounts::by_login(&st.pg, ident).await?,
    };
    let exists = account.is_some();
    let Some(account) = account.filter(|a| a.status == "active") else {
        // No account yet: maybe the code of a sign-up by e-mail.
        if !exists
            && let Some(email) = &email
            && st.api.config.security.open_registration
        {
            let hash = signup_code_hash(&st, email, &b.code);
            if let (midgard_store::login_code::CodeCheck::Ok, Some(s)) =
                midgard_store::login_code::use_signup_code(&st.pg, email, &hash, CODE_TRIES).await?
            {
                return finish_signup(&st, jar, ip, s).await;
            }
        }
        fail_record(&st, &target, &ip);
        return Err(ApiError::unauthorized("invalid_code"));
    };
    if midgard_store::login_code::failures_today(&st.pg, account.id).await? >= CODE_FAILS_PER_DAY {
        return Err(ApiError::too_many());
    }
    let hash = code_hash(&st, account.id, &b.code);
    match midgard_store::login_code::check(&st.pg, account.id, &hash, CODE_TRIES).await? {
        midgard_store::login_code::CodeCheck::Ok => {
            audit_bg(
                &st,
                Some(account.id),
                "auth.login_code",
                ip,
                json!({ "mfa": account.has_totp }),
            );
            start_session(&st, jar, &account, !account.has_totp, ip).await
        }
        _ => {
            fail_record(&st, &target, &ip);
            audit_bg(
                &st,
                Some(account.id),
                "auth.login_code_failed",
                ip,
                json!({}),
            );
            Err(ApiError::unauthorized("invalid_code"))
        }
    }
}

/// Ends this session.
#[utoipa::path(post, path = "/auth/logout", tag = "auth", responses((status = NO_CONTENT, description = "Done")))]
pub async fn logout(
    State(st): State<AppState>,
    SessionToken(token): SessionToken,
    jar: CookieJar,
) -> ApiResult<impl IntoResponse> {
    if let Some(t) = token {
        accounts::delete_session(&st.pg, &t).await?;
    }
    Ok((jar.add(st.api.clear_cookie()), StatusCode::NO_CONTENT))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ReauthBody {
    password: Option<String>,
    /// TOTP or recovery code.
    code: Option<String>,
    /// Code from `POST /auth/reauth/mail`.
    mail_code: Option<String>,
}

/// Mails a confirmation code to the account's confirmed address, for accounts that sign in without a password.
#[utoipa::path(post, path = "/auth/reauth/mail", tag = "auth", operation_id = "reauth_mail",
    responses((status = ACCEPTED, description = "Sent"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"),
        (status = CONFLICT, body = Problem, content_type = "application/problem+json", description = "`email_unverified`"),
        (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`")))]
pub async fn reauth_mail(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
) -> ApiResult<StatusCode> {
    let a = &auth.account;
    if !a.email_verified {
        return Err(ApiError::conflict("email_unverified"));
    }
    if !mail_allowed(&st, &a.email, &ip) {
        return Err(ApiError::too_many());
    }
    let (code, shown, token) = new_code_and_link();
    // The row also holds a link hash; that link is never sent, so only the code works.
    midgard_store::login_code::create(
        &st.pg,
        a.id,
        &code_hash(&st, a.id, &code),
        &link_hash(&st, &token),
        CODE_MINUTES,
    )
    .await?;
    let m = mail::confirm_code_mail(&a.locale, &a.display_name, &shown, CODE_MINUTES);
    st.api.mailer.send(&a.email, m);
    Ok(StatusCode::ACCEPTED)
}

/// Fresh proof with a factor the account already has (password, TOTP, or a code by e-mail), valid 10 minutes.
#[utoipa::path(post, path = "/auth/reauth", tag = "auth", request_body = ReauthBody, responses((status = NO_CONTENT, description = "Done"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`")))]
pub async fn reauth(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
    Json(b): Json<ReauthBody>,
) -> ApiResult<StatusCode> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    let target = format!("reauth:{}", auth.account.id);
    fail_check(&st, &target, &ip)?;
    let ok = match (&b.password, &b.code, &b.mail_code) {
        (Some(pw), _, _) => auth
            .account
            .password_hash
            .as_deref()
            .is_some_and(|h| password::verify(pw, h)),
        (None, Some(code), _) => second_factor_ok(&st, &auth.account, code).await?,
        (None, None, Some(code)) => {
            midgard_store::login_code::failures_today(&st.pg, auth.account.id).await?
                < CODE_FAILS_PER_DAY
                && midgard_store::login_code::check(
                    &st.pg,
                    auth.account.id,
                    &code_hash(&st, auth.account.id, code),
                    CODE_TRIES,
                )
                .await?
                    == midgard_store::login_code::CodeCheck::Ok
        }
        (None, None, None) => false,
    };
    if !ok {
        fail_record(&st, &target, &ip);
        return Err(ApiError::unauthorized("invalid_credentials"));
    }
    accounts::mark_reauth(&st.pg, auth.session.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn require_reauth(auth: &Authed) -> ApiResult<()> {
    if auth.session.reauth_fresh {
        Ok(())
    } else {
        Err(ApiError::forbidden("reauth_required"))
    }
}

// ---------- e-mail ----------

#[derive(Deserialize, utoipa::ToSchema)]
pub struct TokenBody {
    token: String,
}

/// Confirms the e-mail address with the token from the mail and signs the person in (the link proves the mailbox, as
/// the sign-in link does). Accounts with 2FA still need `/auth/totp`.
#[utoipa::path(post, path = "/auth/verify-email", tag = "auth", request_body = TokenBody, responses((status = OK, body = SessionView, description = "Confirmed and signed in, or `mfa_required`"), (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)")))]
pub async fn verify_email(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    Json(b): Json<TokenBody>,
) -> ApiResult<impl IntoResponse> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    let id = accounts::use_email_token(&st.pg, b.token.trim(), "verify")
        .await?
        .ok_or(ApiError::bad("token_invalid"))?;
    accounts::mark_email_verified(&st.pg, id).await?;
    crate::signup::after_verification(&st, id).await;
    let account = reload(&st, id).await?;
    if account.status != "active" {
        return Err(ApiError::forbidden("account_locked"));
    }
    audit_bg(
        &st,
        Some(id),
        "auth.verify_email_login",
        ip,
        json!({ "mfa": account.has_totp }),
    );
    start_session(&st, jar, &account, !account.has_totp, ip).await
}

/// Sends the confirmation mail again.
#[utoipa::path(post, path = "/auth/resend-verification", tag = "auth", responses((status = ACCEPTED, description = "Accepted"), (status = NO_CONTENT, description = "Already confirmed"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`")))]
pub async fn resend_verification(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
) -> ApiResult<StatusCode> {
    if auth.account.email_verified {
        return Ok(StatusCode::NO_CONTENT);
    }
    if !mail_allowed(&st, &auth.account.email, &ip) {
        return Err(ApiError::too_many());
    }
    send_verification(&st, &auth.account).await?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ResetRequest {
    email: String,
}

/// Always 202, whether the address exists or not.
#[utoipa::path(post, path = "/auth/password-reset", tag = "auth", request_body = ResetRequest, responses((status = ACCEPTED, description = "Accepted"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`")))]
pub async fn reset_request(
    State(st): State<AppState>,
    ip: ClientIp,
    Json(b): Json<ResetRequest>,
) -> ApiResult<StatusCode> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    let Ok(email) = check_email(&b.email).map(|e| e.to_ascii_lowercase()) else {
        return Ok(StatusCode::ACCEPTED);
    };
    if mail_allowed(&st, &email, &ip)
        && let Some(a) = accounts::by_email(&st.pg, &email).await?
        && a.status == "active"
    {
        let token = accounts::email_token(&st.pg, a.id, "reset", 1).await?;
        let link = format!("{}/reset?token={token}", st.api.public_url());
        let m = mail::reset_mail(&a.locale, &a.display_name, &link);
        st.api.mailer.send(&a.email, m);
    }
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ResetConfirm {
    token: String,
    password: String,
}

/// New password; every session of the account ends (auth epoch).
#[utoipa::path(post, path = "/auth/password-reset/confirm", tag = "auth", request_body = ResetConfirm, responses((status = NO_CONTENT, description = "Done"), (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)")))]
pub async fn reset_confirm(
    State(st): State<AppState>,
    ip: ClientIp,
    Json(b): Json<ResetConfirm>,
) -> ApiResult<StatusCode> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    password::check_policy(&b.password).map_err(ApiError::bad)?;
    let id = accounts::use_email_token(&st.pg, b.token.trim(), "reset")
        .await?
        .ok_or(ApiError::bad("token_invalid"))?;
    let unclaimed = accounts::by_id(&st.pg, id)
        .await?
        .is_some_and(|a| !a.email_verified);
    if unclaimed {
        accounts::forget_unclaimed_sign_ins(&st.pg, id).await?;
    }
    accounts::set_password(&st.pg, id, &password::hash(&b.password)).await?;
    accounts::mark_email_verified(&st.pg, id).await?;
    // Game accounts that still wait for the address carry the old password: drop them (the player makes them by hand).
    let _ = accounts::take_signup_secret(&st.pg, id).await;
    audit_bg(&st, Some(id), "auth.password_reset", ip, json!({}));
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct ChangePassword {
    /// Not needed for the first password of an account without one (that needs a fresh confirmation instead).
    #[serde(default)]
    current: String,
    new: String,
}

/// Changes (or sets the first) password, ends every other session and gives this browser a new one.
#[utoipa::path(post, path = "/me/password", tag = "me", request_body = ChangePassword, responses((status = OK, body = SessionView, description = "Success"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = FORBIDDEN, body = Problem, content_type = "application/problem+json", description = "`reauth_required` (first password)"), (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)"), (status = TOO_MANY_REQUESTS, body = Problem, content_type = "application/problem+json", description = "Rate limit, see `Retry-After`")))]
pub async fn change_password(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    auth: Authed,
    Json(b): Json<ChangePassword>,
) -> ApiResult<impl IntoResponse> {
    let target = format!("reauth:{}", auth.account.id);
    fail_check(&st, &target, &ip)?;
    match auth.account.password_hash.as_deref() {
        Some(h) if password::verify(&b.current, h) => {}
        Some(_) => {
            fail_record(&st, &target, &ip);
            return Err(ApiError::unauthorized("invalid_credentials"));
        }
        None => require_reauth(&auth)?,
    }
    password::check_policy(&b.new).map_err(ApiError::bad)?;
    accounts::set_password(&st.pg, auth.account.id, &password::hash(&b.new)).await?;
    audit_bg(
        &st,
        Some(auth.account.id),
        "auth.password_changed",
        ip,
        json!({}),
    );
    let account = reload(&st, auth.account.id).await?;
    start_session(&st, jar, &account, true, ip).await
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct Preferences {
    /// Realm id to show first, or `null`/`""` for the first realm.
    #[serde(default)]
    preferred_realm: Option<String>,
}

/// Saves display preferences of the signed-in account (the realm the pages show first).
#[utoipa::path(put, path = "/me/preferences", tag = "me", request_body = Preferences, responses((status = OK, body = SessionView, description = "Success"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"), (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "`realm_unknown`")))]
pub async fn set_preferences(
    State(st): State<AppState>,
    auth: Authed,
    Json(b): Json<Preferences>,
) -> ApiResult<Json<SessionView>> {
    let realm = match b.preferred_realm.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(id) if st.api.config.realm(id).is_some_and(|r| r.enabled) => Some(id),
        Some(_) => return Err(ApiError::bad("realm_unknown")),
    };
    accounts::set_preferred_realm(&st.pg, auth.account.id, realm).await?;
    let account = reload(&st, auth.account.id).await?;
    Ok(Json(view(
        &st,
        Some((&account, true, &auth.session.csrf_token)),
    )))
}

/// Signs out every other session of this account.
#[utoipa::path(delete, path = "/me/sessions/others", tag = "me", responses((status = OK, body = Ended, description = "Success"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials")))]
pub async fn end_other_sessions(
    State(st): State<AppState>,
    auth: Authed,
) -> ApiResult<Json<Ended>> {
    let n = accounts::delete_other_sessions(&st.pg, auth.account.id, auth.session.id).await?;
    Ok(Json(Ended { ended: n }))
}

// ---------- TOTP ----------

/// Extra sign-in ways (2FA, passkeys, providers) only once the address is confirmed, so nobody can plant one in an
/// account registered with someone else's address.
pub(crate) fn need_verified(auth: &Authed) -> ApiResult<()> {
    if auth.account.email_verified {
        Ok(())
    } else {
        Err(ApiError::forbidden("email_not_verified"))
    }
}

/// Issuer shown in the authenticator app: the host of the public URL. A port or path makes the issuer invalid, and the
/// enrolment would come without a QR code.
fn totp_issuer(public_url: Option<&str>) -> &str {
    public_url
        .map(|u| {
            let host = u
                .trim_start_matches("https://")
                .trim_start_matches("http://");
            host.split(['/', ':']).next().unwrap_or(host)
        })
        .filter(|h| !h.is_empty())
        .unwrap_or("MidgardCP")
}

/// Starts 2FA enrolment (needs a fresh re-authentication): secret and `otpauth://` URL.
#[utoipa::path(post, path = "/me/totp/setup", tag = "me", responses((status = OK, body = TotpSetup, description = "Success"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = FORBIDDEN, body = Problem, content_type = "application/problem+json", description = "Not allowed (see `code`)"), (status = CONFLICT, body = Problem, content_type = "application/problem+json", description = "Conflict (see `code`)")))]
pub async fn totp_setup(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<TotpSetup>> {
    require_reauth(&auth)?;
    need_verified(&auth)?;
    if auth.account.has_totp {
        return Err(ApiError::conflict("totp_already_enabled"));
    }
    let secret = totp::new_secret();
    accounts::totp_begin(
        &st.pg,
        auth.account.id,
        &st.api.key.seal(TOTP_LABEL, &secret),
    )
    .await?;
    let issuer = totp_issuer(st.api.config.server.public_url.as_deref());
    Ok(Json(TotpSetup {
        secret: totp::base32(&secret),
        otpauth_url: totp::url(&secret, &auth.account.email, issuer),
    }))
}

/// Turns 2FA on. Every existing session ends (they were made without the second factor); this browser gets a new
/// session and the recovery codes, shown once.
#[utoipa::path(post, path = "/me/totp/confirm", tag = "me", request_body = CodeBody, responses((status = OK, body = TotpConfirmed, description = "Success"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = CONFLICT, body = Problem, content_type = "application/problem+json", description = "Conflict (see `code`)"), (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)")))]
pub async fn totp_confirm(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    auth: Authed,
    Json(b): Json<CodeBody>,
) -> ApiResult<impl IntoResponse> {
    let row = accounts::totp(&st.pg, auth.account.id)
        .await?
        .ok_or(ApiError::bad("totp_not_started"))?;
    if row.confirmed {
        return Err(ApiError::conflict("totp_already_enabled"));
    }
    let secret = st
        .api
        .key
        .open(TOTP_LABEL, &row.secret_enc)
        .map_err(|_| ApiError::bad("totp_not_started"))?;
    let step = totp::check(&secret, &b.code, now_unix(), 0)
        .ok_or(ApiError::unauthorized("invalid_code"))?;
    let codes: Vec<String> = (0..10).map(|_| new_recovery_code()).collect();
    let hashes: Vec<String> = codes
        .iter()
        .map(|c| recovery_hash(&st, auth.account.id, c))
        .collect();
    accounts::totp_confirm(&st.pg, auth.account.id, &hashes).await?;
    accounts::totp_use_step(&st.pg, auth.account.id, step as i64).await?;
    accounts::bump_epoch(&st.pg, auth.account.id).await?;
    audit_bg(
        &st,
        Some(auth.account.id),
        "auth.totp_enabled",
        ip,
        json!({}),
    );
    let account = reload(&st, auth.account.id).await?;
    let (jar, Json(session)) = start_session(&st, jar, &account, true, ip).await?;
    Ok((
        jar,
        Json(TotpConfirmed {
            session,
            recovery_codes: codes,
        }),
    ))
}

/// Removes the second factor (fresh re-authentication needed); every session ends, this browser gets a new one.
#[utoipa::path(delete, path = "/me/totp", tag = "me", responses((status = OK, body = SessionView, description = "Success"), (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in or wrong credentials"), (status = FORBIDDEN, body = Problem, content_type = "application/problem+json", description = "Not allowed (see `code`)")))]
pub async fn totp_remove(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    auth: Authed,
) -> ApiResult<impl IntoResponse> {
    require_reauth(&auth)?;
    accounts::totp_remove(&st.pg, auth.account.id).await?;
    audit_bg(
        &st,
        Some(auth.account.id),
        "auth.totp_removed",
        ip,
        json!({}),
    );
    let account = reload(&st, auth.account.id).await?;
    start_session(&st, jar, &account, true, ip).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totp_issuer_is_the_bare_host() {
        assert_eq!(
            totp_issuer(Some("https://cp.example.org")),
            "cp.example.org"
        );
        assert_eq!(totp_issuer(Some("http://127.0.0.1:8080")), "127.0.0.1");
        assert_eq!(
            totp_issuer(Some("https://example.org:8443/cp")),
            "example.org"
        );
        assert_eq!(totp_issuer(None), "MidgardCP");
        let url = midgard_core::totp::url(
            &[7u8; 20],
            "a@b.test",
            totp_issuer(Some("http://127.0.0.1:8080")),
        );
        assert!(
            url.is_some(),
            "an issuer from a URL with a port still makes an otpauth URL"
        );
    }

    #[test]
    fn recovery_codes_have_80_bits_in_a_readable_form() {
        let c = new_recovery_code();
        assert_eq!(c.len(), 19);
        assert!(
            c.split('-')
                .all(|g| g.len() == 4 && g.bytes().all(|b| RECOVERY_ALPHABET.contains(&b)))
        );
        assert_ne!(c, new_recovery_code());
    }
}
