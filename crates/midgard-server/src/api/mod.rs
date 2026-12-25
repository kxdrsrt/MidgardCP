//! `/api/v1`: JSON API. Errors use RFC 9457 problem details with a stable `code`.
//!
//! Every state-changing request passes [`guard`]: the `Origin` must be our own, and with a session the
//! `X-CSRF-Token` header must match the session's token; without one the custom header `X-MidgardCP: 1` is required
//! (a cross-site form or image cannot send it, and a cross-site script needs a CORS preflight we never allow).

pub mod admin;
pub mod api_keys;
pub mod asset_upload;
pub mod attendance;
pub mod auth;
pub mod avatar;
pub mod characters;
pub mod content;
pub mod database;
pub mod discord;
pub mod donations;
pub mod donor_roles;
pub mod features;
pub mod fluxcp;
pub mod game_accounts;
pub mod identity;
pub mod inbox;
pub mod ipbans;
pub mod logs;
pub mod market;
pub mod news;
pub mod odinguard;
pub mod passkeys;
pub mod privacy;
pub mod public;
pub mod roles;
pub mod seasons;
pub mod shop;
pub mod site;
#[cfg(test)]
mod tests_http;
pub mod theme;
pub mod tickets;
pub mod vote;
pub mod wallet;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU32;
use std::time::Duration;

use axum::Json;
use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use governor::{DefaultKeyedRateLimiter, Quota, RateLimiter};
use midgard_core::Config;
use midgard_core::net::IpNet;
use midgard_core::secret::SecretKey;
use midgard_rathena::RealmPools;
use midgard_store::accounts::{self, Account, SessionRow};
use serde::Serialize;
use subtle::ConstantTimeEq;

use crate::app::AppState;
use crate::mail::Mailer;

// ---------- errors ----------

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str) -> Self {
        Self { status, code }
    }
    pub fn bad(code: &'static str) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code)
    }
    pub fn unauthorized(code: &'static str) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, code)
    }
    pub fn forbidden(code: &'static str) -> Self {
        Self::new(StatusCode::FORBIDDEN, code)
    }
    pub fn conflict(code: &'static str) -> Self {
        Self::new(StatusCode::CONFLICT, code)
    }
    /// The stable machine-readable code (`not_found`, `type_invalid`, …).
    pub fn code(&self) -> &'static str {
        self.code
    }
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found")
    }
    pub fn too_many() -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited")
    }
    fn internal(e: impl std::fmt::Display) -> Self {
        tracing::error!("internal error: {e}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    }
}

/// Error body (RFC 9457 problem details) with a stable machine-readable `code`.
#[derive(Serialize, utoipa::ToSchema)]
pub struct Problem {
    #[serde(rename = "type")]
    kind: &'static str,
    title: &'static str,
    status: u16,
    /// For example `invalid_credentials`, `csrf`, `too_many_requests`.
    code: &'static str,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Problem {
            kind: "about:blank",
            title: self.status.canonical_reason().unwrap_or(""),
            status: self.status.as_u16(),
            code: self.code,
        };
        let mut res = (self.status, Json(body)).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            "application/problem+json".parse().unwrap(),
        );
        if self.status == StatusCode::TOO_MANY_REQUESTS {
            res.headers_mut()
                .insert(header::RETRY_AFTER, "60".parse().unwrap());
        }
        res
    }
}

impl From<midgard_store::StoreError> for ApiError {
    fn from(e: midgard_store::StoreError) -> Self {
        Self::internal(e)
    }
}

impl From<midgard_rathena::accounts::GameAccountError> for ApiError {
    fn from(e: midgard_rathena::accounts::GameAccountError) -> Self {
        use midgard_rathena::accounts::GameAccountError as E;
        match e {
            E::Invalid(code) => Self::bad(code),
            E::Taken => Self::conflict("userid_taken"),
            E::Db(e) => {
                tracing::warn!("realm database: {e}");
                Self::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
            }
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

// ---------- shared state ----------

/// Request rate limits (every request counts). Keys are bounded: IP prefixes, validated names, account ids.
pub struct Limits {
    pub auth_ip: DefaultKeyedRateLimiter<String>,
    pub link_account: DefaultKeyedRateLimiter<String>,
    pub mail_pair: DefaultKeyedRateLimiter<String>,
    pub mail_target: DefaultKeyedRateLimiter<String>,
    /// Per API key, by its tier (`api_keys::TIERS`).
    pub api_standard: DefaultKeyedRateLimiter<String>,
    pub api_high: DefaultKeyedRateLimiter<String>,
    /// Failed attempts only (a correct password never counts, so nobody can lock others out cheaply).
    pub failures: Failures,
}

impl Limits {
    pub fn new() -> Self {
        let n = |v: u32| NonZeroU32::new(v).expect("non-zero");
        let per = |secs: u64, burst: u32| {
            Quota::with_period(Duration::from_secs(secs))
                .expect("non-zero")
                .allow_burst(n(burst))
        };
        Self {
            auth_ip: RateLimiter::keyed(Quota::per_minute(n(30))),
            link_account: RateLimiter::keyed(per(180, 5)),
            mail_pair: RateLimiter::keyed(per(120, 3)),
            mail_target: RateLimiter::keyed(per(360, 10)),
            api_standard: RateLimiter::keyed(Quota::per_minute(n(api_keys::TIERS[0].1))),
            api_high: RateLimiter::keyed(Quota::per_minute(n(api_keys::TIERS[1].1))),
            failures: Failures::default(),
        }
    }

    pub fn check(limiter: &DefaultKeyedRateLimiter<String>, key: String) -> ApiResult<()> {
        limiter.check_key(&key).map_err(|_| ApiError::too_many())
    }

    /// Drops idle keys so the limiters cannot grow without bound (called every minute).
    pub fn housekeeping(&self) {
        for l in [
            &self.auth_ip,
            &self.link_account,
            &self.mail_pair,
            &self.mail_target,
            &self.api_standard,
            &self.api_high,
        ] {
            l.retain_recent();
            l.shrink_to_fit();
        }
        self.failures.prune();
    }
}

/// Fixed-window counter of failed attempts per key.
#[derive(Default)]
pub struct Failures {
    map: std::sync::Mutex<HashMap<String, (std::time::Instant, u32)>>,
    /// The same failures over a longer window: slow guessing that stays under the short limits still adds up.
    long: std::sync::Mutex<HashMap<String, (std::time::Instant, u32)>>,
}

pub const FAIL_WINDOW: Duration = Duration::from_secs(180);
pub const FAIL_LONG_WINDOW: Duration = Duration::from_secs(3600);

impl Failures {
    /// `true` if `key` had `max` or more failures in the current window.
    pub fn blocked(&self, key: &str, max: u32) -> bool {
        let map = self.map.lock().expect("lock");
        map.get(key)
            .is_some_and(|(start, n)| start.elapsed() < FAIL_WINDOW && *n >= max)
    }

    /// `true` if `key` had `max` or more failures within the last hour.
    pub fn blocked_long(&self, key: &str, max: u32) -> bool {
        let map = self.long.lock().expect("lock");
        map.get(key)
            .is_some_and(|(start, n)| start.elapsed() < FAIL_LONG_WINDOW && *n >= max)
    }

    pub fn record(&self, key: &str) {
        {
            let mut map = self.long.lock().expect("lock");
            let e = map
                .entry(key.to_string())
                .or_insert((std::time::Instant::now(), 0));
            if e.0.elapsed() >= FAIL_LONG_WINDOW {
                *e = (std::time::Instant::now(), 0);
            }
            e.1 += 1;
        }
        let mut map = self.map.lock().expect("lock");
        let e = map
            .entry(key.to_string())
            .or_insert((std::time::Instant::now(), 0));
        if e.0.elapsed() >= FAIL_WINDOW {
            *e = (std::time::Instant::now(), 0);
        }
        e.1 += 1;
    }

    fn prune(&self) {
        let mut map = self.map.lock().expect("lock");
        map.retain(|_, (start, _)| start.elapsed() < FAIL_WINDOW);
        map.shrink_to_fit();
        let mut long = self.long.lock().expect("lock");
        long.retain(|_, (start, _)| start.elapsed() < FAIL_LONG_WINDOW);
        long.shrink_to_fit();
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new()
    }
}

pub struct ApiShared {
    pub config: Config,
    pub key: SecretKey,
    pub mailer: Mailer,
    pub limits: Limits,
    pub realms: HashMap<String, RealmPools>,
    pub status: crate::status::Board,
    pub cache: crate::cache::Cache,
    /// The running or last client asset import (staff upload).
    pub asset_job: std::sync::Mutex<asset_upload::AssetJob>,
    /// Outgoing HTTP (zrenderer; later OAuth and payment providers).
    pub http: reqwest::Client,
    pub(crate) trusted: Vec<IpNet>,
    /// `[assets.s3]`: which asset version the bucket holds.
    pub mirror: Option<std::sync::Arc<crate::asset_mirror::Status>>,
    /// Content security policy of the app (the bucket's origin may serve pictures).
    pub csp: axum::http::HeaderValue,
}

impl ApiShared {
    pub fn new(config: Config, key: SecretKey, mailer: Mailer, realms: &[RealmPools]) -> Self {
        // HTTPS clients (reqwest) use the same crypto as sqlx and lettre (ring); an error means one is set already.
        // rustls 0.23.48 and later deprecate the ring provider because it has no post-quantum key exchange. ring stays
        // on purpose: sqlx, lettre and the passkey code (webauthn.rs) use it too.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let trusted = config
            .security
            .trusted_proxies
            .iter()
            .filter_map(|s| IpNet::parse(s))
            .collect();
        let realms = realms.iter().map(|r| (r.id.clone(), r.clone())).collect();
        let mirror = config
            .asset_bucket()
            .map(|s3| std::sync::Arc::new(crate::asset_mirror::Status::new(&s3.public_url)));
        let csp =
            crate::spa::content_security_policy(config.asset_bucket().map(|s3| s3.public_origin()));
        Self {
            mirror,
            csp,
            status: crate::status::Board::new(&config.realms),
            cache: crate::cache::Cache::default(),
            asset_job: std::sync::Mutex::default(),
            http: reqwest::Client::builder()
                .user_agent(concat!("MidgardCP/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(std::time::Duration::from_secs(5))
                .build()
                .unwrap_or_default(),
            config,
            key,
            mailer,
            limits: Limits::new(),
            realms,
            trusted,
        }
    }

    pub fn secure_cookies(&self) -> bool {
        self.config
            .server
            .public_url
            .as_deref()
            .is_some_and(|u| u.starts_with("https://"))
    }

    pub fn cookie_name(&self) -> &'static str {
        if self.secure_cookies() {
            "__Host-midgard_session"
        } else {
            "midgard_session"
        }
    }

    pub fn public_url(&self) -> &str {
        self.config
            .server
            .public_url
            .as_deref()
            .unwrap_or("http://localhost:8080")
            .trim_end_matches('/')
    }

    pub fn session_cookie(&self, token: String) -> Cookie<'static> {
        let mut c = Cookie::new(self.cookie_name(), token);
        c.set_http_only(true);
        c.set_secure(self.secure_cookies());
        c.set_same_site(SameSite::Lax);
        c.set_path("/");
        c.set_max_age(time::Duration::days(i64::from(
            self.config.security.session_days,
        )));
        c
    }

    /// Same attributes as the session cookie (browsers ignore a `__Host-` cookie without `Secure`).
    pub fn clear_cookie(&self) -> Cookie<'static> {
        let mut c = self.session_cookie(String::new());
        c.set_max_age(time::Duration::ZERO);
        c
    }
}

// ---------- request context ----------

pub(crate) fn client_ip(
    ext: &axum::http::Extensions,
    headers: &HeaderMap,
    trusted: &[IpNet],
) -> Option<IpAddr> {
    let peer = ext
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().to_canonical())?;
    let is_proxy = |ip: &IpAddr| trusted.iter().any(|n| n.contains(*ip));
    if !is_proxy(&peer) {
        return Some(peer);
    }
    let fwd = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    // Rightmost address that is not one of our proxies.
    fwd.split(',')
        .rev()
        .filter_map(|s| s.trim().parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical())
        .find(|ip| !is_proxy(ip))
        .or(Some(peer))
}

/// What [`guard`] found out about the request; read by the extractors below.
#[derive(Clone)]
struct Loaded {
    token: Option<String>,
    session: Option<SessionRow>,
    ip: Option<IpAddr>,
}

pub(crate) fn same_origin(origin: &str, public_url: &str) -> bool {
    let o = origin.trim_end_matches('/').to_ascii_lowercase();
    let p = public_url.trim_end_matches('/').to_ascii_lowercase();
    match p.strip_prefix(&o) {
        Some(rest) => rest.is_empty() || rest.starts_with('/'),
        None => false,
    }
}

pub async fn guard(
    State(st): State<AppState>,
    jar: CookieJar,
    mut req: Request,
    next: Next,
) -> Response {
    let api = &st.api;
    let ip = client_ip(req.extensions(), req.headers(), &api.trusted);
    let token = jar
        .get(api.cookie_name())
        .map(|c| c.value().to_string())
        .filter(|t| !t.is_empty());
    let session = match &token {
        Some(t) => match accounts::session(&st.pg, t, api.config.security.idle_days).await {
            Ok(s) => s,
            Err(e) => return ApiError::from(e).into_response(),
        },
        None => None,
    };

    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        if let Some(origin) = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            && api.config.server.public_url.is_some()
            && !same_origin(origin, api.public_url())
        {
            return ApiError::forbidden("bad_origin").into_response();
        }
        let ok = match &session {
            Some(s) => req
                .headers()
                .get("x-csrf-token")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| bool::from(v.as_bytes().ct_eq(s.csrf_token.as_bytes()))),
            None => req.headers().get("x-midgardcp").is_some_and(|v| v == "1"),
        };
        if !ok {
            return ApiError::forbidden("csrf").into_response();
        }
    }
    // Other websites may read the public data from the browser (module `widgets`; no cookies, so no account data).
    let cors_from = (matches!(*req.method(), Method::GET | Method::HEAD)
        && crate::widgets::cors_path(req.uri().path()))
    .then(|| {
        req.headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    })
    .flatten();
    req.extensions_mut().insert(Loaded { token, session, ip });
    let mut res = next.run(req).await;
    if let Some(origin) = cors_from
        && features::effective(&st).await.is_ok_and(|f| f.widgets)
        && let Some(allow) =
            crate::widgets::cors_origin(&api.config.public.embed_origins, &origin, api.public_url())
        && let Ok(v) = header::HeaderValue::from_str(&allow)
    {
        let h = res.headers_mut();
        if allow != "*" {
            h.append(header::VARY, header::HeaderValue::from_static("Origin"));
        }
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, v);
    }
    // Nothing from the API is cached unless the handler says otherwise (pictures, attachments).
    res.headers_mut()
        .entry(header::CACHE_CONTROL)
        .or_insert_with(|| header::HeaderValue::from_static("no-store"));
    res
}

fn loaded(parts: &Parts) -> Loaded {
    parts.extensions.get::<Loaded>().cloned().unwrap_or(Loaded {
        token: None,
        session: None,
        ip: None,
    })
}

/// Client address, honouring `X-Forwarded-For` only from `security.trusted_proxies`.
#[derive(Debug, Clone, Copy)]
pub struct ClientIp(pub Option<IpAddr>);

impl ClientIp {
    /// Rate-limit key: the address, for IPv6 its /64 (one subscriber usually owns a whole /64).
    pub fn key(&self) -> String {
        match self.0 {
            Some(IpAddr::V6(v6)) => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
            Some(ip) => ip.to_string(),
            None => "unknown".into(),
        }
    }
}

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &AppState) -> ApiResult<Self> {
        Ok(Self(loaded(parts).ip))
    }
}

/// A signed-in account (second factor passed if it has one).
pub struct Authed {
    pub account: Account,
    pub session: SessionRow,
}

/// A session waiting for its second factor.
pub struct PendingMfa {
    pub account: Account,
    pub session: SessionRow,
}

/// Any valid session (also one waiting for the second factor), or none.
pub struct MaybeSession(pub Option<(Account, SessionRow)>);

async fn session_account(parts: &Parts, st: &AppState) -> ApiResult<Option<(Account, SessionRow)>> {
    let Some(session) = loaded(parts).session else {
        return Ok(None);
    };
    let Some(account) = accounts::by_id(&st.pg, session.account_id).await? else {
        return Ok(None);
    };
    Ok(Some((account, session)))
}

impl FromRequestParts<AppState> for MaybeSession {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> ApiResult<Self> {
        Ok(Self(session_account(parts, st).await?))
    }
}

impl FromRequestParts<AppState> for Authed {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> ApiResult<Self> {
        let (account, session) = session_account(parts, st)
            .await?
            .ok_or(ApiError::unauthorized("not_signed_in"))?;
        if account.has_totp && !session.mfa_passed {
            return Err(ApiError::unauthorized("mfa_required"));
        }
        Ok(Self { account, session })
    }
}

impl FromRequestParts<AppState> for PendingMfa {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> ApiResult<Self> {
        let (account, session) = session_account(parts, st)
            .await?
            .ok_or(ApiError::unauthorized("not_signed_in"))?;
        if !account.has_totp || session.mfa_passed {
            return Err(ApiError::bad("no_mfa_pending"));
        }
        Ok(Self { account, session })
    }
}

/// The raw session cookie value (to end this session on logout).
pub struct SessionToken(pub Option<String>);

impl FromRequestParts<AppState> for SessionToken {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, _: &AppState) -> ApiResult<Self> {
        Ok(Self(loaded(parts).token))
    }
}

#[derive(utoipa::OpenApi)]
#[openapi(
    info(
        title = "MidgardCP API",
        description = "Web API of MidgardCP. Sessions use the `midgard_session` cookie (`__Host-` prefix on https). \
Every request that changes state needs `X-CSRF-Token` (from the session answer) when it has a session, \
`X-MidgardCP: 1` when it has none, and a matching `Origin`. Errors are `application/problem+json` with a stable `code`."
    ),
    servers((url = "/api/v1")),
    components(schemas(Problem))
)]
struct ApiDoc;

/// Routes and their OpenAPI description from one place, so they cannot drift apart.
fn routes() -> utoipa_axum::router::OpenApiRouter<AppState> {
    use utoipa::OpenApi as _;
    use utoipa_axum::routes;
    utoipa_axum::router::OpenApiRouter::with_openapi(ApiDoc::openapi())
        .routes(routes!(auth::setup_status))
        .routes(routes!(auth::setup))
        .routes(routes!(auth::session))
        .routes(routes!(auth::register))
        .routes(routes!(auth::login))
        .routes(routes!(auth::login_totp))
        .routes(routes!(auth::logout))
        .routes(routes!(auth::request_login_code))
        .routes(routes!(auth::login_with_code))
        .routes(routes!(auth::reauth))
        .routes(routes!(auth::reauth_mail))
        .routes(routes!(auth::verify_email))
        .routes(routes!(auth::resend_verification))
        .routes(routes!(auth::reset_request))
        .routes(routes!(auth::reset_confirm))
        .routes(routes!(auth::change_password))
        .routes(routes!(auth::set_preferences))
        .routes(routes!(avatar::set, avatar::delete))
        .routes(routes!(auth::end_other_sessions))
        .routes(routes!(auth::totp_setup))
        .routes(routes!(auth::totp_confirm))
        .routes(routes!(auth::totp_remove))
        .routes(routes!(game_accounts::realms))
        .routes(routes!(game_accounts::list, game_accounts::create))
        .routes(routes!(game_accounts::link))
        .routes(routes!(characters::list))
        .routes(routes!(characters::detail))
        .routes(routes!(characters::fix))
        .routes(routes!(characters::swap_slots))
        .routes(routes!(characters::privacy, characters::set_privacy))
        .routes(routes!(inbox::list))
        .routes(routes!(inbox::deliver))
        .routes(routes!(inbox::grant))
        .routes(routes!(inbox::admin_list))
        .routes(routes!(inbox::revoke))
        .routes(routes!(features::get, features::save))
        .routes(routes!(attendance::view))
        .routes(routes!(attendance::claim))
        .routes(routes!(attendance::admin_get, attendance::admin_save))
        .routes(routes!(wallet::wallet))
        .routes(routes!(seasons::list))
        .routes(routes!(seasons::detail))
        .routes(routes!(seasons::admin_list, seasons::create))
        .routes(routes!(
            seasons::admin_get,
            seasons::update,
            seasons::cancel
        ))
        .routes(routes!(seasons::finish))
        .routes(routes!(shop::list))
        .routes(routes!(shop::try_on_novice))
        .routes(routes!(shop::try_on_mine))
        .routes(routes!(donations::info))
        .routes(routes!(donations::mine))
        .routes(routes!(donations::checkout))
        .routes(routes!(donations::back))
        .routes(routes!(donations::admin_get, donations::admin_save))
        .routes(routes!(donations::admin_payments))
        .routes(routes!(donor_roles::standing))
        .routes(routes!(donor_roles::admin_discord))
        .routes(routes!(donor_roles::admin_sync))
        .routes(routes!(api_keys::list, api_keys::create))
        .routes(routes!(api_keys::revoke))
        .routes(routes!(shop::mine))
        .routes(routes!(shop::buy))
        .routes(routes!(shop::admin_get))
        .routes(routes!(shop::admin_settings))
        .routes(routes!(shop::create))
        .routes(routes!(shop::update, shop::delete))
        .routes(routes!(shop::admin_orders))
        .routes(routes!(shop::refund))
        .routes(routes!(vote::view))
        .routes(routes!(vote::admin_get, vote::admin_save))
        .routes(routes!(vote::admin_rotate))
        .routes(routes!(vote::admin_events))
        .routes(routes!(tickets::upload))
        .routes(routes!(tickets::delete_draft))
        .routes(routes!(tickets::attachment))
        .routes(routes!(tickets::list, tickets::open))
        .routes(routes!(tickets::get))
        .routes(routes!(tickets::reply))
        .routes(routes!(tickets::close))
        .routes(routes!(tickets::admin_queue))
        .routes(routes!(tickets::admin_get))
        .routes(routes!(tickets::admin_reply))
        .routes(routes!(tickets::admin_state))
        .routes(routes!(discord::get, discord::save))
        .routes(routes!(discord::test))
        .routes(routes!(privacy::export))
        .routes(routes!(privacy::delete_me))
        .routes(routes!(privacy::admin_delete))
        .routes(routes!(identity::options))
        .routes(routes!(auth::magic))
        .routes(routes!(identity::list))
        .routes(routes!(identity::unlink))
        .routes(routes!(identity::pending))
        .routes(routes!(identity::complete))
        .routes(routes!(characters::profile))
        .routes(routes!(characters::profile_look))
        .routes(routes!(characters::look))
        .routes(routes!(admin::my_permissions))
        .routes(routes!(admin::overview))
        .routes(routes!(admin::search))
        .routes(routes!(admin::account))
        .routes(routes!(admin::lock))
        .routes(routes!(admin::role_list, roles::create))
        .routes(routes!(roles::update, roles::delete))
        .routes(routes!(roles::permissions))
        .routes(routes!(admin::set_roles))
        .routes(routes!(admin::ban))
        .routes(routes!(admin::unban))
        .routes(routes!(admin::game_search))
        .routes(routes!(admin::set_game_group))
        .routes(routes!(odinguard::flags))
        .routes(routes!(odinguard::clear_flag))
        .routes(routes!(odinguard::account))
        .routes(routes!(odinguard::bans))
        .routes(routes!(odinguard::ban_machine))
        .routes(routes!(odinguard::lift_ban))
        .routes(routes!(fluxcp::preview, fluxcp::import))
        .routes(routes!(passkeys::list, passkeys::create))
        .routes(routes!(passkeys::create_options))
        .routes(routes!(passkeys::delete))
        .routes(routes!(passkeys::login_options))
        .routes(routes!(passkeys::login))
        .routes(routes!(passkeys::reauth_options))
        .routes(routes!(passkeys::reauth))
        .routes(routes!(ipbans::list, ipbans::ban))
        .routes(routes!(ipbans::unban))
        .routes(routes!(logs::logs))
        .routes(routes!(content::list))
        .routes(routes!(content::page))
        .routes(routes!(content::downloads))
        .routes(routes!(content::admin_list))
        .routes(routes!(content::save, content::delete))
        .routes(routes!(content::download_create))
        .routes(routes!(content::download_update, content::download_delete))
        .routes(routes!(site::site))
        .routes(routes!(site::settings, site::save_settings))
        .routes(routes!(site::upload_hero, site::delete_hero))
        .routes(routes!(asset_upload::status, asset_upload::upload))
        .routes(routes!(theme::settings, theme::save_settings))
        .routes(routes!(theme::upload_logo, theme::delete_logo))
        .routes(routes!(theme::upload_font, theme::delete_font))
        .routes(routes!(asset_upload::custom_list))
        .routes(routes!(asset_upload::client_source))
        .routes(routes!(asset_upload::client_import))
        .routes(routes!(
            asset_upload::custom_put,
            asset_upload::custom_delete
        ))
        .routes(routes!(news::list))
        .routes(routes!(news::article))
        .routes(routes!(news::admin_list, news::create))
        .routes(routes!(news::update, news::delete))
        .routes(routes!(news::preview))
        .routes(routes!(crate::assets::manifest))
        .routes(routes!(public::status))
        .routes(routes!(public::status_history))
        .routes(routes!(public::online))
        .routes(routes!(public::char_ranking))
        .routes(routes!(public::guild_ranking))
        .routes(routes!(public::castles))
        .routes(routes!(public::castle_history))
        .routes(routes!(public::classes))
        .routes(routes!(database::items))
        .routes(routes!(database::item))
        .routes(routes!(database::monsters))
        .routes(routes!(database::monster))
        .routes(routes!(database::maps))
        .routes(routes!(database::map))
        .routes(routes!(market::market))
}

pub fn router(state: AppState) -> axum::Router<AppState> {
    let (router, _) = routes().split_for_parts();
    router.layer(axum::middleware::from_fn_with_state(state, guard))
}

/// The OpenAPI document (`midgardcp openapi`, committed as `docs/openapi.json`).
pub fn openapi_json() -> String {
    let mut doc = routes().split_for_parts().1;
    // The version comes from Cargo; keep the committed file stable across releases.
    doc.info.version = "v1".into();
    doc.to_pretty_json().expect("serialisable")
}

#[cfg(test)]
mod openapi_tests {
    /// utoipa keys schemas by type name: a second `ToSchema` type with the same name replaces the first without a
    /// word (the description then lies about one of the endpoints).
    #[test]
    fn schema_names_are_unique() {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    let mut derive = false;
                    for line in text.lines().map(str::trim) {
                        if line.starts_with("#[derive(") {
                            derive = line.contains("ToSchema");
                        } else if derive
                            && let Some(rest) = line
                                .strip_prefix("pub struct ")
                                .or_else(|| line.strip_prefix("pub enum "))
                                .or_else(|| line.strip_prefix("struct "))
                        {
                            let name: String = rest
                                .chars()
                                .take_while(|c| c.is_alphanumeric() || *c == '_')
                                .collect();
                            out.push((name, p.display().to_string()));
                            derive = false;
                        } else if !line.starts_with("#[") && !line.starts_with("///") {
                            derive = false;
                        }
                    }
                }
            }
        }
        let mut found = Vec::new();
        walk(
            std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")),
            &mut found,
        );
        let mut seen = std::collections::HashMap::new();
        for (name, file) in &found {
            if let Some(first) = seen.insert(name.clone(), file.clone()) {
                panic!("schema {name} is defined in {first} and {file}");
            }
        }
        assert!(found.len() > 50, "found only {} schemas", found.len());
    }

    /// The committed description must match the code; `MIDGARD_UPDATE_OPENAPI=1` rewrites it.
    #[test]
    fn committed_openapi_is_current() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/openapi.json");
        let fresh = super::openapi_json() + "\n";
        let doc: serde_json::Value = serde_json::from_str(&fresh).unwrap();
        let mut ids = std::collections::HashSet::new();
        for ops in doc["paths"].as_object().unwrap().values() {
            for op in ops.as_object().unwrap().values() {
                let id = op["operationId"].as_str().unwrap();
                assert!(
                    ids.insert(id.to_string()),
                    "operationId {id} is used twice (generated clients break)"
                );
            }
        }
        if std::env::var_os("MIDGARD_UPDATE_OPENAPI").is_some() {
            std::fs::write(path, &fresh).unwrap();
            return;
        }
        let committed = std::fs::read_to_string(path).unwrap_or_default();
        assert!(
            committed == fresh,
            "docs/openapi.json is out of date: run `MIDGARD_UPDATE_OPENAPI=1 cargo test committed_openapi` \
             and `pnpm --dir frontend gen:api`"
        );
    }
}

pub fn check_email(email: &str) -> ApiResult<String> {
    let e = email.trim().to_string();
    let ok = (3..=254).contains(&e.len())
        && e.matches('@').count() == 1
        && !e.starts_with('@')
        && !e.ends_with('@')
        && !e.chars().any(|c| c.is_whitespace() || c.is_control());
    if ok {
        Ok(e)
    } else {
        Err(ApiError::bad("email_invalid"))
    }
}

pub fn check_display_name(name: &str) -> ApiResult<String> {
    let n = name.trim().to_string();
    if (2..=32).contains(&n.chars().count()) && !n.chars().any(char::is_control) {
        Ok(n)
    } else {
        Err(ApiError::bad("display_name_invalid"))
    }
}

pub fn locale(l: Option<&str>) -> &'static str {
    match l {
        Some(s) if s.starts_with("de") => "de",
        _ => "en",
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn failures_count_over_an_hour_as_well() {
        let f = super::Failures::default();
        for _ in 0..14 {
            f.record("a|1");
        }
        assert!(!f.blocked_long("a|1", 15));
        f.record("a|1");
        assert!(f.blocked_long("a|1", 15));
        assert!(!f.blocked_long("b|1", 15), "other keys are not affected");
        assert!(f.blocked("a|1", 5), "the short window counts too");
    }

    use super::*;

    #[test]
    fn client_address_behind_a_proxy_network() {
        let trusted = [IpNet::parse("10.0.0.0/8").unwrap()];
        let ask = |peer: &str, xff: Option<&str>| {
            let mut ext = axum::http::Extensions::new();
            ext.insert(ConnectInfo(SocketAddr::new(peer.parse().unwrap(), 4000)));
            let mut h = HeaderMap::new();
            if let Some(v) = xff {
                h.insert("x-forwarded-for", v.parse().unwrap());
            }
            client_ip(&ext, &h, &trusted).unwrap().to_string()
        };
        // Traefik in the swarm network forwards; the client may prepend a fake address, the proxy appends the real one.
        assert_eq!(ask("10.0.1.7", Some("6.6.6.6, 203.0.113.9")), "203.0.113.9");
        assert_eq!(
            ask("10.0.1.7", Some("203.0.113.9, 10.0.1.2")),
            "203.0.113.9"
        );
        // Not from a proxy: the header is ignored.
        assert_eq!(ask("198.51.100.4", Some("6.6.6.6")), "198.51.100.4");
        assert_eq!(ask("::ffff:198.51.100.4", None), "198.51.100.4");
    }

    #[test]
    fn origin_matching() {
        assert!(same_origin(
            "https://cp.example.org",
            "https://cp.example.org"
        ));
        assert!(same_origin(
            "https://cp.example.org",
            "https://cp.example.org/"
        ));
        assert!(!same_origin(
            "https://cp.example.org.evil.io",
            "https://cp.example.org"
        ));
        assert!(!same_origin("https://cp.example", "https://cp.example.org"));
        assert!(!same_origin("https://evil.io", "https://cp.example.org"));
        assert!(!same_origin(
            "http://cp.example.org",
            "https://cp.example.org"
        ));
    }

    #[test]
    fn email_and_names() {
        assert!(check_email(" player@example.org ").is_ok());
        assert!(
            check_email("no-at").is_err()
                && check_email("a@b@c").is_err()
                && check_email("a b@c.d").is_err()
        );
        assert!(check_display_name("Kadir").is_ok() && check_display_name("x").is_err());
    }
}
