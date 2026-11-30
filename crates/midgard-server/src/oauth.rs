//! Sign-in and sign-up with Discord, Google, Apple and Steam (docs/04-security.md §2).
//!
//! `/oauth/{provider}/start` sends the browser to the provider; `/oauth/{provider}/callback` takes it back. Both live
//! outside `/api/v1`: they are page navigations (Apple even posts the answer from its own site), not API calls. The
//! flow (`state`, PKCE verifier, `nonce`, purpose, where to go back) is kept in a cookie sealed with the server key and
//! bound to this browser, so a callback from another browser or a replay does nothing.
//!
//! Accounts are matched by the provider's account id only. An unknown identity whose confirmed e-mail address belongs
//! to an existing web account is **not** linked by itself: the owner signs in and links it under Security (a provider
//! with weak address checks could otherwise take over accounts). Steam shares no address; sign-up asks for one.

use std::time::Duration;

use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use midgard_store::{accounts, identity};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::api::{ClientIp, Limits};
use crate::app::AppState;

pub const PROVIDERS: &[&str] = &["discord", "google", "apple", "steam"];
const FLOW_COOKIE: &str = "midgard_oauth";
pub const PENDING_COOKIE: &str = "midgard_oauth_pending";
const FLOW_LABEL: &str = "oauth-flow";
pub const PENDING_LABEL: &str = "oauth-pending";
const FLOW_SECS: u64 = 600;
pub const PENDING_SECS: u64 = 900;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

/// Providers with a config table, in display order.
pub fn enabled(st: &AppState) -> Vec<&'static str> {
    let o = &st.api.config.oauth;
    PROVIDERS
        .iter()
        .copied()
        .filter(|p| match *p {
            "discord" => o.discord.is_some(),
            "google" => o.google.is_some(),
            "apple" => o.apple.is_some(),
            "steam" => o.steam.is_some(),
            _ => false,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Purpose {
    /// Sign in, or sign up if the identity is new.
    Login,
    /// Add the identity to the signed-in account.
    Link,
    /// Confirm the signed-in person again (accounts without a password).
    Reauth,
}

#[derive(Debug, Serialize, Deserialize)]
struct Flow {
    provider: String,
    state: String,
    verifier: String,
    nonce: String,
    purpose: Purpose,
    account: Option<Uuid>,
    back: String,
    exp: u64,
}

/// A sign-up that still needs an e-mail address (Steam, or a provider address that is not confirmed).
#[derive(Debug, Serialize, Deserialize)]
pub struct Pending {
    pub provider: String,
    pub subject: String,
    pub name: Option<String>,
    /// The provider's confirmed address (the sign-up then needs no mail), if it gave one.
    #[serde(default)]
    pub email: Option<String>,
    /// The provider's own address as it was given (kept on the identity).
    #[serde(default)]
    pub provider_email: Option<String>,
    /// The provider's profile picture (URL), offered as the account's picture on the sign-up page.
    #[serde(default)]
    pub picture: Option<String>,
    pub exp: u64,
}

/// What a provider says about the person.
#[derive(Debug)]
struct Identity {
    provider: &'static str,
    subject: String,
    email: Option<String>,
    email_verified: bool,
    name: Option<String>,
    /// Profile picture URL, if the provider has one.
    picture: Option<String>,
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn random(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

pub fn seal<T: Serialize>(st: &AppState, label: &str, value: &T) -> String {
    let json = serde_json::to_vec(value).unwrap_or_default();
    URL_SAFE_NO_PAD.encode(st.api.key.seal(label, &json))
}

pub fn unseal<T: for<'de> Deserialize<'de>>(st: &AppState, label: &str, s: &str) -> Option<T> {
    let bytes = URL_SAFE_NO_PAD.decode(s).ok()?;
    serde_json::from_slice(&st.api.key.open(label, &bytes).ok()?).ok()
}

pub fn cookie(
    st: &AppState,
    name: &'static str,
    value: String,
    path: &'static str,
    secs: u64,
    cross_site_post: bool,
) -> Cookie<'static> {
    let secure = st.api.secure_cookies();
    // Apple posts the answer from its own site: only `SameSite=None` (which needs `Secure`) sends the cookie along.
    let same_site = if cross_site_post && secure {
        SameSite::None
    } else {
        SameSite::Lax
    };
    Cookie::build((name, value))
        .path(path)
        .http_only(true)
        .secure(secure)
        .same_site(same_site)
        .max_age(time::Duration::seconds(secs as i64))
        .build()
}

pub fn removal(name: &'static str, path: &'static str) -> Cookie<'static> {
    Cookie::build((name, ""))
        .path(path)
        .max_age(time::Duration::ZERO)
        .build()
}

fn callback_url(st: &AppState, provider: &str) -> String {
    format!(
        "{}/oauth/{provider}/callback",
        st.api.public_url().trim_end_matches('/')
    )
}

/// Paths on this site only: no `//host`, no backslashes, and no spaces or control characters (browsers drop tabs and
/// line breaks from URLs, so `/\t/evil.example` would become `//evil.example`).
fn safe_back(b: Option<&str>, default: &str) -> String {
    match b {
        Some(p)
            if p.starts_with('/')
                && !p.starts_with("//")
                && !p.contains('\\')
                && p.bytes().all(|c| c > b' ' && c != 0x7f)
                && p.len() <= 200 =>
        {
            p.to_owned()
        }
        _ => default.to_owned(),
    }
}

fn go(to: &str) -> Response {
    let mut r = Redirect::to(to).into_response();
    r.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().expect("static"));
    r
}

/// Back to a page of the SPA with `?oauth_error=code&provider=name` (the name only if it is one of ours).
fn fail(page: &str, code: &str, provider: &str) -> Response {
    let sep = if page.contains('?') { '&' } else { '?' };
    if PROVIDERS.contains(&provider) {
        go(&format!(
            "{page}{sep}oauth_error={code}&provider={provider}"
        ))
    } else {
        go(&format!("{page}{sep}oauth_error={code}"))
    }
}

/// The signed-in session, as the API's `Authed` sees it: a session still waiting for the second factor does not count.
async fn current_session(st: &AppState, jar: &CookieJar) -> Option<accounts::SessionRow> {
    let token = jar.get(st.api.cookie_name())?.value().to_owned();
    accounts::session(&st.pg, &token, st.api.config.security.idle_days)
        .await
        .ok()
        .flatten()
        .filter(|s| s.mfa_passed)
}

#[derive(Deserialize)]
pub struct StartQuery {
    purpose: Option<String>,
    back: Option<String>,
}

/// Providers are linked only to accounts with a confirmed address (see `auth::need_verified`).
async fn verified(st: &AppState, account: Uuid) -> bool {
    matches!(accounts::by_id(&st.pg, account).await, Ok(Some(a)) if a.email_verified)
}

/// `GET /oauth/{provider}/start?purpose=login|link|reauth&back=/path`
pub async fn start(
    State(st): State<AppState>,
    Path(provider): Path<String>,
    Query(q): Query<StartQuery>,
    jar: CookieJar,
) -> Response {
    let Some(provider) = enabled(&st).into_iter().find(|p| *p == provider) else {
        return fail("/login", "provider_off", "");
    };
    let purpose = match q.purpose.as_deref() {
        None | Some("login") => Purpose::Login,
        Some("link") => Purpose::Link,
        Some("reauth") => Purpose::Reauth,
        Some(_) => return fail("/login", "oauth_invalid", provider),
    };
    let default_back = match purpose {
        Purpose::Login => "/me",
        Purpose::Link => "/me/security",
        Purpose::Reauth => "/me",
    };
    let back = safe_back(q.back.as_deref(), default_back);
    let mut account = None;
    if purpose != Purpose::Login {
        let Some(s) = current_session(&st, &jar).await else {
            return fail("/login", "not_signed_in", provider);
        };
        // Adding a way to sign in is as sensitive as changing the password.
        if purpose == Purpose::Link && !s.reauth_fresh {
            return fail(&back, "reauth_required", provider);
        }
        if purpose == Purpose::Link && !verified(&st, s.account_id).await {
            return fail(&back, "email_not_verified", provider);
        }
        account = Some(s.account_id);
    }
    let flow = Flow {
        provider: provider.to_owned(),
        state: random(24),
        verifier: random(32),
        nonce: random(16),
        purpose,
        account,
        back,
        exp: now() + FLOW_SECS,
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(flow.verifier.as_bytes()));
    let redirect_uri = callback_url(&st, provider);
    let o = &st.api.config.oauth;
    let url = match provider {
        "discord" => {
            let c = o.discord.as_ref().expect("enabled");
            let base = c.endpoint_base.as_deref().unwrap_or("https://discord.com");
            let scope = if c.guild_id.is_some() {
                "identify email guilds.members.read"
            } else {
                "identify email"
            };
            url::Url::parse_with_params(
                &format!("{base}/oauth2/authorize"),
                &[
                    ("response_type", "code"),
                    ("client_id", c.client_id.as_str()),
                    ("scope", scope),
                    ("redirect_uri", redirect_uri.as_str()),
                    ("state", flow.state.as_str()),
                    ("code_challenge", challenge.as_str()),
                    ("code_challenge_method", "S256"),
                ],
            )
        }
        "google" => {
            let c = o.google.as_ref().expect("enabled");
            let auth = c.endpoint_base.as_deref().map_or_else(
                || "https://accounts.google.com/o/oauth2/v2/auth".to_owned(),
                |b| format!("{b}/o/oauth2/v2/auth"),
            );
            url::Url::parse_with_params(
                &auth,
                &[
                    ("response_type", "code"),
                    ("client_id", c.client_id.as_str()),
                    ("scope", "openid email profile"),
                    ("redirect_uri", redirect_uri.as_str()),
                    ("state", flow.state.as_str()),
                    ("nonce", flow.nonce.as_str()),
                    ("code_challenge", challenge.as_str()),
                    ("code_challenge_method", "S256"),
                    ("prompt", "select_account"),
                ],
            )
        }
        "apple" => {
            let c = o.apple.as_ref().expect("enabled");
            let base = c
                .endpoint_base
                .as_deref()
                .unwrap_or("https://appleid.apple.com");
            url::Url::parse_with_params(
                &format!("{base}/auth/authorize"),
                &[
                    ("response_type", "code"),
                    ("response_mode", "form_post"),
                    ("client_id", c.client_id.as_str()),
                    ("scope", "name email"),
                    ("redirect_uri", redirect_uri.as_str()),
                    ("state", flow.state.as_str()),
                    ("nonce", flow.nonce.as_str()),
                ],
            )
        }
        _ => {
            let c = o.steam.as_ref().expect("enabled");
            let base = c
                .endpoint_base
                .as_deref()
                .unwrap_or("https://steamcommunity.com");
            let return_to = format!("{redirect_uri}?state={}", flow.state);
            let realm = st.api.public_url().trim_end_matches('/').to_owned();
            url::Url::parse_with_params(
                &format!("{base}/openid/login"),
                &[
                    ("openid.ns", "http://specs.openid.net/auth/2.0"),
                    ("openid.mode", "checkid_setup"),
                    ("openid.return_to", return_to.as_str()),
                    ("openid.realm", realm.as_str()),
                    (
                        "openid.identity",
                        "http://specs.openid.net/auth/2.0/identifier_select",
                    ),
                    (
                        "openid.claimed_id",
                        "http://specs.openid.net/auth/2.0/identifier_select",
                    ),
                ],
            )
        }
    };
    let Ok(url) = url else {
        return fail("/login", "provider_misconfigured", provider);
    };
    let value = seal(&st, FLOW_LABEL, &flow);
    let jar = jar.add(cookie(
        &st,
        FLOW_COOKIE,
        value,
        "/oauth",
        FLOW_SECS,
        provider == "apple",
    ));
    (jar, go(url.as_str())).into_response()
}

/// `GET|POST /oauth/{provider}/callback`: the provider's answer.
pub async fn callback(
    State(st): State<AppState>,
    Path(provider): Path<String>,
    jar: CookieJar,
    req: Request,
) -> Response {
    let ip = crate::api::client_ip(req.extensions(), req.headers(), &st.api.trusted);
    let headers = req.headers().clone();
    if Limits::check(&st.api.limits.auth_ip, ClientIp(ip).key()).is_err() {
        return fail("/login", "too_many_requests", &provider);
    }
    let mut params: std::collections::HashMap<String, String> = req
        .uri()
        .query()
        .and_then(|q| serde_urlencoded::from_str(q).ok())
        .unwrap_or_default();
    if let Ok(body) = axum::body::to_bytes(req.into_body(), 64 * 1024).await
        && !body.is_empty()
        && let Ok(form) =
            serde_urlencoded::from_bytes::<std::collections::HashMap<String, String>>(&body)
    {
        params.extend(form);
    }
    let jar = jar.remove(removal(FLOW_COOKIE, "/oauth"));
    let flow: Option<Flow> =
        jar_value(&headers, FLOW_COOKIE).and_then(|v| unseal(&st, FLOW_LABEL, &v));
    let Some(flow) = flow.filter(|f| f.exp >= now() && f.provider == provider) else {
        return (jar, fail("/login", "oauth_expired", &provider)).into_response();
    };
    let page = if flow.purpose == Purpose::Login {
        "/login".to_owned()
    } else {
        flow.back.clone()
    };
    if params.contains_key("error") {
        return (jar, fail(&page, "oauth_cancelled", &provider)).into_response();
    }
    let state_ok = params
        .get("state")
        .is_some_and(|s| bool::from(s.as_bytes().ct_eq(flow.state.as_bytes())));
    if !state_ok {
        return (jar, fail(&page, "oauth_invalid", &provider)).into_response();
    }
    let identity = match provider.as_str() {
        "discord" => discord(&st, &params, &flow).await,
        "google" => google(&st, &params, &flow).await,
        "apple" => apple(&st, &params, &flow).await,
        "steam" => steam(&st, &params, &flow).await,
        _ => Err("provider_off"),
    };
    let identity = match identity {
        Ok(i) => i,
        Err(code) => {
            tracing::warn!(provider = %provider, code, "sign-in with a provider failed");
            return (jar, fail(&page, code, &provider)).into_response();
        }
    };
    match finish(&st, jar, ClientIp(ip), flow, identity).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(provider = %provider, "sign-in with a provider: {}", e.code());
            fail(&page, "oauth_failed", &provider)
        }
    }
}

/// The raw value of a cookie from the request headers (the jar is consumed for the response).
fn jar_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_owned())
}

async fn finish(
    st: &AppState,
    jar: CookieJar,
    ip: ClientIp,
    flow: Flow,
    id: Identity,
) -> crate::api::ApiResult<Response> {
    let mut owner = identity::account_for(
        &st.pg,
        id.provider,
        &id.subject,
        id.email.as_deref(),
        id.name.as_deref(),
    )
    .await?;
    if owner.is_none() && flow.purpose == Purpose::Login {
        owner = link_by_verified_email(st, ip, &id).await?;
    }
    match flow.purpose {
        Purpose::Reauth => {
            let Some(s) = current_session(st, &jar).await else {
                return Ok((jar, fail("/login", "not_signed_in", id.provider)).into_response());
            };
            if owner != Some(s.account_id) || flow.account != Some(s.account_id) {
                return Ok(
                    (jar, fail(&flow.back, "identity_mismatch", id.provider)).into_response()
                );
            }
            accounts::mark_reauth(&st.pg, s.id).await?;
            Ok((jar, go(&flow.back)).into_response())
        }
        Purpose::Link => {
            let Some(s) = current_session(st, &jar)
                .await
                .filter(|s| Some(s.account_id) == flow.account)
            else {
                return Ok((jar, fail("/login", "not_signed_in", id.provider)).into_response());
            };
            if !verified(st, s.account_id).await {
                return Ok(
                    (jar, fail(&flow.back, "email_not_verified", id.provider)).into_response()
                );
            }
            let code = match identity::link(
                &st.pg,
                s.account_id,
                id.provider,
                &id.subject,
                id.email.as_deref(),
                id.name.as_deref(),
            )
            .await?
            {
                identity::Linked::Done => {
                    accounts::audit(
                        &st.pg,
                        Some(s.account_id),
                        "account.identity_linked",
                        Some(&s.account_id.to_string()),
                        None,
                        ip.0,
                        json!({ "provider": id.provider }),
                    )
                    .await?;
                    if id.provider == "discord" {
                        crate::api::donor_roles::nudge(st);
                    }
                    return Ok((jar, go(&flow.back)).into_response());
                }
                identity::Linked::TakenElsewhere => "identity_taken",
                identity::Linked::ProviderLinked => "provider_linked",
            };
            Ok((jar, fail(&flow.back, code, id.provider)).into_response())
        }
        Purpose::Login => {
            if let Some(account_id) = owner {
                let Some(account) = accounts::by_id(&st.pg, account_id).await? else {
                    return Ok((jar, fail("/login", "oauth_failed", id.provider)).into_response());
                };
                if account.status != "active" {
                    return Ok((jar, fail("/login", "account_locked", id.provider)).into_response());
                }
                crate::api::auth::audit_bg(
                    st,
                    Some(account.id),
                    "auth.login",
                    ip,
                    json!({ "via": id.provider, "mfa": account.has_totp }),
                );
                let mfa = account.has_totp;
                let (jar, _) = crate::api::auth::start_session(st, jar, &account, !mfa, ip).await?;
                // With 2FA the sign-in page asks for the code next.
                return Ok((jar, go(if mfa { "/login" } else { &flow.back })).into_response());
            }
            if !st.api.config.security.open_registration {
                return Ok(
                    (jar, fail("/login", "registration_closed", id.provider)).into_response()
                );
            }
            // A new person: the master account needs a user name and a password first (the sign-up page asks for them).
            let email = id
                .email
                .as_deref()
                .filter(|_| id.email_verified)
                .and_then(|e| crate::api::check_email(e).ok())
                .map(|e| e.to_ascii_lowercase());
            if let Some(email) = &email
                && accounts::by_email(&st.pg, email).await?.is_some()
            {
                return Ok((jar, fail("/login", "account_exists", id.provider)).into_response());
            }
            let pending = Pending {
                provider: id.provider.to_owned(),
                subject: id.subject.clone(),
                name: id.name.clone(),
                email,
                provider_email: id.email.clone(),
                picture: id.picture.clone(),
                exp: now() + PENDING_SECS,
            };
            let value = seal(st, PENDING_LABEL, &pending);
            let jar = jar.add(cookie(st, PENDING_COOKIE, value, "/", PENDING_SECS, false));
            Ok((
                jar,
                go(&format!("/oauth/complete?provider={}", id.provider)),
            )
                .into_response())
        }
    }
}

/// `[oauth] link_verified_email`: the provider vouches for an address that belongs to an existing, confirmed web
/// account, so the identity is linked to it. Never for an account whose own address is unconfirmed (somebody could have
/// made it with another person's address and planted a way in), a locked one, or one that has an identity of this
/// provider already (then the person must decide in the account's security page).
async fn link_by_verified_email(
    st: &AppState,
    ip: ClientIp,
    id: &Identity,
) -> crate::api::ApiResult<Option<Uuid>> {
    if !st.api.config.oauth.link_verified_email || !id.email_verified {
        return Ok(None);
    }
    let Some(email) = id
        .email
        .as_deref()
        .and_then(|e| crate::api::check_email(e).ok())
        .map(|e| e.to_ascii_lowercase())
    else {
        return Ok(None);
    };
    let Some(account) = accounts::by_email(&st.pg, &email).await? else {
        return Ok(None);
    };
    if !account.email_verified || account.status != "active" {
        return Ok(None);
    }
    if !matches!(
        identity::link(
            &st.pg,
            account.id,
            id.provider,
            &id.subject,
            id.email.as_deref(),
            id.name.as_deref(),
        )
        .await?,
        identity::Linked::Done
    ) {
        return Ok(None);
    }
    crate::api::auth::audit_bg(
        st,
        Some(account.id),
        "account.identity_linked",
        ip,
        json!({ "provider": id.provider, "via": "verified_email" }),
    );
    if id.provider == "discord" {
        crate::api::donor_roles::nudge(st);
    }
    Ok(Some(account.id))
}

pub fn notify_registration(st: &AppState, account_id: Uuid, name: &str) {
    crate::discord::notify(
        st,
        crate::discord::Event {
            kind: "registration",
            title: crate::discord::plain(name, 60),
            text: String::new(),
            path: Some(format!("/admin/accounts/{account_id}")),
            color: 0x3ba55d,
            mention: false,
        },
    );
}

// ---------- providers ----------

fn secret(src: midgard_core::config::SecretSource) -> Result<String, &'static str> {
    src.resolve()
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
        .ok_or("provider_misconfigured")
}

async fn post_form(st: &AppState, url: &str, form: &[(&str, &str)]) -> Result<Value, &'static str> {
    let res = st
        .api
        .http
        .post(url)
        .timeout(HTTP_TIMEOUT)
        .form(form)
        .send()
        .await
        .map_err(|_| "provider_unreachable")?;
    if !res.status().is_success() {
        return Err("provider_refused");
    }
    res.json().await.map_err(|_| "provider_refused")
}

/// The claims of an ID token received straight from the provider's token endpoint over TLS (OpenID Connect Core
/// §3.1.3.7: TLS validates the issuer, so the signature need not be checked); issuer, audience, expiry and nonce are.
fn id_token_claims(
    token: &str,
    issuers: &[&str],
    client_id: &str,
    nonce: &str,
) -> Result<Value, &'static str> {
    let payload = token.split('.').nth(1).ok_or("provider_refused")?;
    let bytes = URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .map_err(|_| "provider_refused")?;
    let c: Value = serde_json::from_slice(&bytes).map_err(|_| "provider_refused")?;
    let iss_ok = c["iss"].as_str().is_some_and(|i| issuers.contains(&i));
    let aud_ok = match &c["aud"] {
        Value::String(a) => a == client_id,
        Value::Array(a) => a.iter().any(|x| x.as_str() == Some(client_id)),
        _ => false,
    };
    let exp_ok = c["exp"].as_u64().is_some_and(|e| e + 60 >= now());
    let nonce_ok = c["nonce"]
        .as_str()
        .is_some_and(|n| bool::from(n.as_bytes().ct_eq(nonce.as_bytes())));
    if iss_ok && aud_ok && exp_ok && nonce_ok && c["sub"].as_str().is_some_and(|s| !s.is_empty()) {
        Ok(c)
    } else {
        Err("oauth_invalid")
    }
}

fn truthy(v: &Value) -> bool {
    v.as_bool().unwrap_or(false) || v.as_str() == Some("true")
}

async fn discord(
    st: &AppState,
    p: &std::collections::HashMap<String, String>,
    flow: &Flow,
) -> Result<Identity, &'static str> {
    let c = st.api.config.oauth.discord.as_ref().ok_or("provider_off")?;
    let base = c.endpoint_base.as_deref().unwrap_or("https://discord.com");
    let code = p.get("code").ok_or("oauth_invalid")?;
    let secret = secret(c.client().secret())?;
    let redirect_uri = callback_url(st, "discord");
    let token = post_form(
        st,
        &format!("{base}/api/oauth2/token"),
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &redirect_uri),
            ("client_id", &c.client_id),
            ("client_secret", &secret),
            ("code_verifier", &flow.verifier),
        ],
    )
    .await?;
    let access = token["access_token"].as_str().ok_or("provider_refused")?;
    let user: Value = st
        .api
        .http
        .get(format!("{base}/api/users/@me"))
        .bearer_auth(access)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await
        .map_err(|_| "provider_unreachable")?
        .json()
        .await
        .map_err(|_| "provider_refused")?;
    let subject = user["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("provider_refused")?
        .to_owned();
    if let Some(guild) = &c.guild_id {
        let res = st
            .api
            .http
            .get(format!("{base}/api/users/@me/guilds/{guild}/member"))
            .bearer_auth(access)
            .timeout(HTTP_TIMEOUT)
            .send()
            .await
            .map_err(|_| "provider_unreachable")?;
        if !res.status().is_success() {
            return Err("guild_required");
        }
    }
    Ok(Identity {
        provider: "discord",
        email: user["email"].as_str().map(str::to_owned),
        email_verified: truthy(&user["verified"]),
        name: user["global_name"]
            .as_str()
            .or(user["username"].as_str())
            .map(str::to_owned),
        // A stand-in (`endpoint_base`) serves the pictures too.
        picture: user["avatar"]
            .as_str()
            .filter(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
            .map(|h| {
                let cdn = c
                    .endpoint_base
                    .as_deref()
                    .unwrap_or("https://cdn.discordapp.com");
                format!("{cdn}/avatars/{subject}/{h}.png?size=256")
            }),
        subject,
    })
}

async fn google(
    st: &AppState,
    p: &std::collections::HashMap<String, String>,
    flow: &Flow,
) -> Result<Identity, &'static str> {
    let c = st.api.config.oauth.google.as_ref().ok_or("provider_off")?;
    let token_url = c.endpoint_base.as_deref().map_or_else(
        || "https://oauth2.googleapis.com/token".to_owned(),
        |b| format!("{b}/token"),
    );
    let code = p.get("code").ok_or("oauth_invalid")?;
    let secret = secret(c.secret())?;
    let redirect_uri = callback_url(st, "google");
    let token = post_form(
        st,
        &token_url,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &redirect_uri),
            ("client_id", &c.client_id),
            ("client_secret", &secret),
            ("code_verifier", &flow.verifier),
        ],
    )
    .await?;
    let claims = id_token_claims(
        token["id_token"].as_str().ok_or("provider_refused")?,
        &["https://accounts.google.com", "accounts.google.com"],
        &c.client_id,
        &flow.nonce,
    )?;
    Ok(Identity {
        provider: "google",
        subject: claims["sub"].as_str().unwrap_or_default().to_owned(),
        email: claims["email"].as_str().map(str::to_owned),
        email_verified: truthy(&claims["email_verified"]),
        name: claims["name"].as_str().map(str::to_owned),
        picture: claims["picture"].as_str().map(str::to_owned),
    })
}

/// Apple's client secret: a short-lived JWT signed with the team's private key (ES256).
fn apple_client_secret(c: &midgard_core::config::AppleOAuth) -> Result<String, &'static str> {
    use p256::ecdsa::signature::Signer;
    use p256::ecdsa::{Signature, SigningKey};
    use p256::pkcs8::DecodePrivateKey;
    let pem = std::fs::read_to_string(&c.private_key_file).map_err(|_| "provider_misconfigured")?;
    let key = SigningKey::from_pkcs8_pem(&pem).map_err(|_| "provider_misconfigured")?;
    let header = URL_SAFE_NO_PAD.encode(json!({ "alg": "ES256", "kid": c.key_id }).to_string());
    let iat = now();
    let claims = URL_SAFE_NO_PAD.encode(
        json!({ "iss": c.team_id, "iat": iat, "exp": iat + 300, "aud": "https://appleid.apple.com", "sub": c.client_id })
            .to_string(),
    );
    let input = format!("{header}.{claims}");
    let sig: Signature = key.sign(input.as_bytes());
    Ok(format!(
        "{input}.{}",
        URL_SAFE_NO_PAD.encode(sig.to_bytes())
    ))
}

async fn apple(
    st: &AppState,
    p: &std::collections::HashMap<String, String>,
    flow: &Flow,
) -> Result<Identity, &'static str> {
    let c = st.api.config.oauth.apple.as_ref().ok_or("provider_off")?;
    let base = c
        .endpoint_base
        .as_deref()
        .unwrap_or("https://appleid.apple.com");
    let code = p.get("code").ok_or("oauth_invalid")?;
    let client_secret = apple_client_secret(c)?;
    let redirect_uri = callback_url(st, "apple");
    let token = post_form(
        st,
        &format!("{base}/auth/token"),
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &redirect_uri),
            ("client_id", &c.client_id),
            ("client_secret", &client_secret),
        ],
    )
    .await?;
    let claims = id_token_claims(
        token["id_token"].as_str().ok_or("provider_refused")?,
        &["https://appleid.apple.com"],
        &c.client_id,
        &flow.nonce,
    )?;
    // The name comes only once, with the first sign-in, as form field `user`.
    let name = p
        .get("user")
        .and_then(|u| serde_json::from_str::<Value>(u).ok())
        .map(|u| {
            format!(
                "{} {}",
                u["name"]["firstName"].as_str().unwrap_or(""),
                u["name"]["lastName"].as_str().unwrap_or("")
            )
            .trim()
            .to_owned()
        })
        .filter(|n| !n.is_empty());
    Ok(Identity {
        provider: "apple",
        subject: claims["sub"].as_str().unwrap_or_default().to_owned(),
        email: claims["email"].as_str().map(str::to_owned),
        email_verified: truthy(&claims["email_verified"]),
        name,
        picture: None,
    })
}

/// Steam OpenID 2.0: the answer is checked by asking Steam directly (`check_authentication`).
async fn steam(
    st: &AppState,
    p: &std::collections::HashMap<String, String>,
    flow: &Flow,
) -> Result<Identity, &'static str> {
    let c = st.api.config.oauth.steam.as_ref().ok_or("provider_off")?;
    let base = c
        .endpoint_base
        .as_deref()
        .unwrap_or("https://steamcommunity.com");
    let endpoint = format!("{base}/openid/login");
    let expected_return = format!("{}?state={}", callback_url(st, "steam"), flow.state);
    if p.get("openid.mode").map(String::as_str) != Some("id_res")
        || p.get("openid.return_to") != Some(&expected_return)
        || p.get("openid.op_endpoint") != Some(&endpoint)
    {
        return Err("oauth_invalid");
    }
    let claimed = p.get("openid.claimed_id").ok_or("oauth_invalid")?;
    let id = claimed
        .strip_prefix(&format!("{base}/openid/id/"))
        .or_else(|| claimed.strip_prefix("https://steamcommunity.com/openid/id/"))
        .filter(|id| id.len() == 17 && id.bytes().all(|b| b.is_ascii_digit()))
        .ok_or("oauth_invalid")?
        .to_owned();
    if p.get("openid.identity") != Some(claimed) {
        return Err("oauth_invalid");
    }
    let mut check: Vec<(&str, &str)> = p
        .iter()
        .filter(|(k, _)| k.starts_with("openid.") && k.as_str() != "openid.mode")
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    check.push(("openid.mode", "check_authentication"));
    let answer = st
        .api
        .http
        .post(&endpoint)
        .timeout(HTTP_TIMEOUT)
        .form(&check)
        .send()
        .await
        .map_err(|_| "provider_unreachable")?
        .text()
        .await
        .map_err(|_| "provider_refused")?;
    if !answer.lines().any(|l| l.trim() == "is_valid:true") {
        return Err("oauth_invalid");
    }
    let (mut name, mut picture) = (None, None);
    if let Some(key) = c.api_key_env.as_deref().and_then(|v| std::env::var(v).ok()) {
        let api = c
            .endpoint_base
            .as_deref()
            .unwrap_or("https://api.steampowered.com");
        if let Ok(res) = st
            .api
            .http
            .get(format!("{api}/ISteamUser/GetPlayerSummaries/v2/"))
            .query(&[("key", key.as_str()), ("steamids", id.as_str())])
            .timeout(HTTP_TIMEOUT)
            .send()
            .await
            && let Ok(v) = res.json::<Value>().await
        {
            let player = &v["response"]["players"][0];
            name = player["personaname"].as_str().map(str::to_owned);
            picture = player["avatarfull"].as_str().map(str::to_owned);
        }
    }
    Ok(Identity {
        provider: "steam",
        subject: id,
        email: None,
        email_verified: false,
        name,
        picture,
    })
}
