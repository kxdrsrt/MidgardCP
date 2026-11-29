//! Sign in to other sites of yours (the forum) with a MidgardCP account: OAuth 2.0 authorization code flow with PKCE,
//! first-party clients only (`[[sso.client]]` in the config, docs/09-deployment.md).
//!
//! - `GET /sso/authorize`: the browser arrives from the client site. A signed-in person (second factor passed, e-mail
//!   confirmed) gets a short code back at the client's redirect URI; anybody else is sent to `/login` and brought back
//!   after signing in. The authorize request waits in a sealed cookie for that, so it also survives the e-mail link.
//! - `POST /sso/token`: the client's server swaps the code for an access token (client id and secret, PKCE verifier).
//! - `GET /sso/userinfo`: name, address and a stable handle for the access token.
//!
//! Codes and tokens are sealed with the server key (nothing is stored): a code is valid for 60 seconds and once, a token
//! for 10 minutes. The redirect URI must match a configured one exactly; an unknown client or URI is never redirected to.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use axum::Form;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::cookie::CookieJar;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use midgard_core::config::SsoClient;
use midgard_store::accounts;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::app::AppState;
use crate::oauth::{cookie, now, removal, seal, unseal};

const CODE_SECS: u64 = 60;
const TOKEN_SECS: u64 = 600;
/// The authorize request waits this long for the person to sign in.
const PENDING_SECS: u64 = 900;
const PENDING_COOKIE: &str = "midgard_sso";

#[derive(Debug, Serialize, Deserialize)]
struct Code {
    sub: Uuid,
    client: String,
    redirect: String,
    /// PKCE S256 challenge, if the client sent one.
    challenge: Option<String>,
    jti: String,
    exp: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Access {
    sub: Uuid,
    client: String,
    exp: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    query: String,
    exp: u64,
}

/// Codes already redeemed (id → expiry). A code lives 60 seconds, so this stays tiny.
static USED: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

/// `true` the first time a code id is seen.
fn first_use(jti: &str, exp: u64) -> bool {
    let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
    let t = now();
    used.retain(|_, e| *e > t);
    used.insert(jti.to_owned(), exp).is_none()
}

/// A stable, forum-safe account name (`bro-` and 12 hex digits, 16 characters, a-z 0-9 -): the forum uses it as the
/// user name, the display name travels separately. The digits are the last 48 bits of the account id, the random
/// part of a UUIDv7 (its first 48 bits are the creation time in milliseconds: guessable, and the same for two
/// accounts made in the same millisecond).
pub fn handle(id: Uuid) -> String {
    let b = id.as_bytes();
    let mut s = String::from("bro-");
    for byte in &b[10..] {
        s.push_str(&format!("{byte:02x}"));
    }
    s
}

fn pkce_ok(challenge: &str, verifier: &str) -> bool {
    let want = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    want.as_bytes().ct_eq(challenge.as_bytes()).into()
}

fn valid_verifier(v: &str) -> bool {
    (43..=128).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

fn client<'a>(st: &'a AppState, id: &str) -> Option<&'a SsoClient> {
    st.api.config.sso.clients.iter().find(|c| c.id == id)
}

fn secret_matches(c: &SsoClient, given: &str) -> bool {
    match c.secret().resolve() {
        Ok(Some(s)) if !s.is_empty() => s.as_bytes().ct_eq(given.as_bytes()).into(),
        _ => false,
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().expect("static"));
    r.headers_mut()
        .insert(header::PRAGMA, "no-cache".parse().expect("static"));
    r
}

fn page_error(status: StatusCode, text: &'static str) -> Response {
    no_store((status, text).into_response())
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn back_to_client(redirect: &str, params: &[(&str, &str)]) -> Response {
    let sep = if redirect.contains('?') { '&' } else { '?' };
    let q: Vec<String> = params
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{k}={}", url_encode(v)))
        .collect();
    no_store(Redirect::to(&format!("{redirect}{sep}{}", q.join("&"))).into_response())
}

#[derive(Deserialize)]
pub struct AuthorizeQuery {
    response_type: Option<String>,
    client_id: Option<String>,
    redirect_uri: Option<String>,
    state: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
}

/// The query as the client sent it, for the way through `/login` (re-validated when it comes back).
fn raw_query(uri: &Uri) -> String {
    uri.query().unwrap_or_default().to_owned()
}

/// `GET /sso/authorize`
pub async fn authorize(
    State(st): State<AppState>,
    Query(q): Query<AuthorizeQuery>,
    uri: Uri,
    jar: CookieJar,
) -> Response {
    let Some(c) = q.client_id.as_deref().and_then(|id| client(&st, id)) else {
        return page_error(StatusCode::BAD_REQUEST, "invalid_client");
    };
    let Some(redirect) = q.redirect_uri.as_deref().filter(|u| c.allows_redirect(u)) else {
        return page_error(StatusCode::BAD_REQUEST, "invalid_redirect_uri");
    };
    let state = q.state.clone().unwrap_or_default();
    if q.response_type.as_deref() != Some("code") {
        return back_to_client(
            redirect,
            &[("error", "unsupported_response_type"), ("state", &state)],
        );
    }
    let challenge = match (
        q.code_challenge.as_deref(),
        q.code_challenge_method.as_deref(),
    ) {
        (None, _) => None,
        (Some(ch), Some("S256")) if (43..=128).contains(&ch.len()) => Some(ch.to_owned()),
        _ => {
            return back_to_client(redirect, &[("error", "invalid_request"), ("state", &state)]);
        }
    };

    let session = match jar.get(st.api.cookie_name()) {
        Some(t) => accounts::session(&st.pg, t.value(), st.api.config.security.idle_days)
            .await
            .ok()
            .flatten()
            .filter(|s| s.mfa_passed),
        None => None,
    };
    let Some(session) = session else {
        // Sign in first; `/me` (where every sign-in ends) picks the request up again.
        let pending = seal(
            &st,
            "sso-pending",
            &Pending {
                query: raw_query(&uri),
                exp: now() + PENDING_SECS,
            },
        );
        let jar = jar.add(cookie(
            &st,
            PENDING_COOKIE,
            pending,
            "/",
            PENDING_SECS,
            false,
        ));
        return no_store((jar, Redirect::to("/login")).into_response());
    };
    let account = match accounts::by_id(&st.pg, session.account_id).await {
        Ok(Some(a)) if a.status == "active" => a,
        _ => return back_to_client(redirect, &[("error", "access_denied"), ("state", &state)]),
    };
    if !account.email_verified {
        return page_error(
            StatusCode::FORBIDDEN,
            "Confirm your e-mail address in your MidgardCP account first, then try again.",
        );
    }
    let mut jti = [0u8; 16];
    rand::rng().fill_bytes(&mut jti);
    let code = seal(
        &st,
        "sso-code",
        &Code {
            sub: account.id,
            client: c.id.clone(),
            redirect: redirect.to_owned(),
            challenge,
            jti: URL_SAFE_NO_PAD.encode(jti),
            exp: now() + CODE_SECS,
        },
    );
    let jar = jar.add(removal(PENDING_COOKIE, "/"));
    let mut r = back_to_client(redirect, &[("code", &code), ("state", &state)]);
    r.headers_mut().insert(
        header::REFERRER_POLICY,
        "no-referrer".parse().expect("static"),
    );
    (jar, r).into_response()
}

#[derive(Deserialize)]
pub struct SignupQuery {
    client: Option<String>,
}

/// `GET /sso/signup?client=<id>`: for the "Sign Up" button of a site. Opens the registration here; once the person
/// is registered and signed in, `/me` leads back to the site's `start_url` (which starts its sign-in again).
pub async fn signup(
    State(st): State<AppState>,
    Query(q): Query<SignupQuery>,
    jar: CookieJar,
) -> Response {
    let Some(c) = q
        .client
        .as_deref()
        .and_then(|id| client(&st, id))
        .filter(|c| c.start_url.is_some())
    else {
        return page_error(StatusCode::BAD_REQUEST, "invalid_client");
    };
    let pending = seal(
        &st,
        "sso-pending",
        &Pending {
            query: format!("start={}", c.id),
            exp: now() + PENDING_SECS,
        },
    );
    let jar = jar.add(cookie(
        &st,
        PENDING_COOKIE,
        pending,
        "/",
        PENDING_SECS,
        false,
    ));
    no_store((jar, Redirect::to("/register")).into_response())
}

/// `GET /sso/go[?client=<id>]`: the site's "Forum" link for someone who is signed in here: it starts the client's
/// sign-in (`start_url`), which comes straight back with a code, so the person is signed in there as well without
/// another login. Without a session the client's sign-in sends the person to `/login` first, as usual.
pub async fn go(State(st): State<AppState>, Query(q): Query<SignupQuery>) -> Response {
    let target = st
        .api
        .config
        .sso
        .clients
        .iter()
        .filter(|c| q.client.as_deref().is_none_or(|id| id == c.id))
        .find_map(|c| c.start_url.clone());
    match target {
        Some(url) => no_store(Redirect::to(&url).into_response()),
        None => page_error(StatusCode::NOT_FOUND, "no_sso_client"),
    }
}

/// `GET /me`: after signing in, continue a waiting authorize request; otherwise the normal page of the web app.
pub async fn me(
    State(st): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    jar: CookieJar,
) -> Response {
    let waiting: Option<Pending> = jar
        .get(PENDING_COOKIE)
        .and_then(|c| unseal(&st, "sso-pending", c.value()))
        .filter(|p: &Pending| p.exp > now());
    if let Some(p) = waiting {
        let signed_in = match jar.get(st.api.cookie_name()) {
            Some(t) => accounts::session(&st.pg, t.value(), st.api.config.security.idle_days)
                .await
                .ok()
                .flatten()
                .is_some_and(|s| s.mfa_passed),
            None => false,
        };
        if signed_in {
            // A sign-up that started at the site itself (`/sso/signup`): send the person back to the site's own
            // sign-in, which now finds the session; otherwise continue the authorize request.
            if let Some(id) = p.query.strip_prefix("start=")
                && let Some(url) = client(&st, id).and_then(|c| c.start_url.as_deref())
            {
                let jar = jar.add(removal(PENDING_COOKIE, "/"));
                return no_store((jar, Redirect::to(url)).into_response());
            }
            return no_store(Redirect::to(&format!("/sso/authorize?{}", p.query)).into_response());
        }
    }
    crate::spa::serve(State(st), method, uri, headers).await
}

#[derive(Deserialize)]
pub struct TokenForm {
    grant_type: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    code_verifier: Option<String>,
}

fn token_error(status: StatusCode, code: &'static str) -> Response {
    no_store((status, axum::Json(json!({ "error": code }))).into_response())
}

/// Client id and secret from `Authorization: Basic` or from the form.
fn client_credentials(headers: &HeaderMap, f: &TokenForm) -> Option<(String, String)> {
    if let Some(v) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
    {
        let raw = String::from_utf8(STANDARD.decode(v.trim()).ok()?).ok()?;
        let (id, secret) = raw.split_once(':')?;
        return Some((id.to_owned(), secret.to_owned()));
    }
    Some((f.client_id.clone()?, f.client_secret.clone()?))
}

/// `POST /sso/token`
pub async fn token(
    State(st): State<AppState>,
    headers: HeaderMap,
    Form(f): Form<TokenForm>,
) -> Response {
    let Some((id, secret)) = client_credentials(&headers, &f) else {
        return token_error(StatusCode::UNAUTHORIZED, "invalid_client");
    };
    let Some(c) = client(&st, &id).filter(|c| secret_matches(c, &secret)) else {
        return token_error(StatusCode::UNAUTHORIZED, "invalid_client");
    };
    if f.grant_type.as_deref() != Some("authorization_code") {
        return token_error(StatusCode::BAD_REQUEST, "unsupported_grant_type");
    }
    let Some(code) = f
        .code
        .as_deref()
        .and_then(|c| unseal::<Code>(&st, "sso-code", c))
        .filter(|c| c.exp > now() && c.client == id)
    else {
        return token_error(StatusCode::BAD_REQUEST, "invalid_grant");
    };
    if f.redirect_uri.as_deref() != Some(code.redirect.as_str())
        || !c.allows_redirect(&code.redirect)
    {
        return token_error(StatusCode::BAD_REQUEST, "invalid_grant");
    }
    if let Some(ch) = &code.challenge {
        let ok = f
            .code_verifier
            .as_deref()
            .is_some_and(|v| valid_verifier(v) && pkce_ok(ch, v));
        if !ok {
            return token_error(StatusCode::BAD_REQUEST, "invalid_grant");
        }
    }
    if !first_use(&code.jti, code.exp) {
        return token_error(StatusCode::BAD_REQUEST, "invalid_grant");
    }
    let access = seal(
        &st,
        "sso-access",
        &Access {
            sub: code.sub,
            client: code.client,
            exp: now() + TOKEN_SECS,
        },
    );
    no_store(
        axum::Json(json!({
            "access_token": access,
            "token_type": "Bearer",
            "expires_in": TOKEN_SECS,
        }))
        .into_response(),
    )
}

/// `GET /sso/userinfo` with `Authorization: Bearer <access token>`
pub async fn userinfo(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let unauthorized = || {
        let mut r = token_error(StatusCode::UNAUTHORIZED, "invalid_token");
        r.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            "Bearer error=\"invalid_token\"".parse().expect("static"),
        );
        r
    };
    let Some(access) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .and_then(|t| unseal::<Access>(&st, "sso-access", t.trim()))
        .filter(|a| a.exp > now() && client(&st, &a.client).is_some())
    else {
        return unauthorized();
    };
    match accounts::by_id(&st.pg, access.sub).await {
        Ok(Some(a)) if a.status == "active" && a.email_verified => no_store(
            axum::Json(json!({
                "sub": a.id,
                "handle": handle(a.id),
                "name": a.display_name,
                "email": a.email,
                "email_verified": true,
                "locale": a.locale,
                // absolute: the forum fetches it
                "picture": a.avatar.as_deref().map(|f| format!("{}{}", st.api.public_url().trim_end_matches('/'), crate::api::avatar::path(f))),
            }))
            .into_response(),
        ),
        _ => unauthorized(),
    }
}

/// `GET /sso/profile/{who}`: what a site that signs in with MidgardCP keeps in step later on: the display name and the
/// profile picture (`avatar`: file name, which changes with every new picture; `avatar_url`: where to fetch it).
/// `who` is the account id or the sign-in `handle`. Public, like the forum page of that person. `410` for a deleted
/// account, `404` for a locked or unknown one.
pub async fn profile(
    State(st): State<AppState>,
    axum::extract::Path(who): axum::extract::Path<String>,
) -> Response {
    let found = find_by_who(&st, &who).await;
    // A deleted account answers `410`, so a site that keeps a copy of the person can remove it; a locked or unknown
    // one only `404` (the site may sign the person out, nothing else).
    if found.as_ref().is_some_and(|a| a.status == "deleted") {
        return no_store(
            (StatusCode::GONE, axum::Json(json!({ "status": "deleted" }))).into_response(),
        );
    }
    let Some(a) = found.filter(|a| a.status == "active") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let base = st.api.public_url().trim_end_matches('/').to_owned();
    no_store(
        axum::Json(json!({
            "name": a.display_name,
            "avatar": a.avatar,
            "avatar_url": a.avatar.as_deref().map(|f| format!("{base}{}", crate::api::avatar::path(f))),
        }))
        .into_response(),
    )
}

/// The account an id or a sign-in handle stands for.
async fn find_by_who(st: &AppState, who: &str) -> Option<accounts::Account> {
    let found = if let Ok(id) = Uuid::parse_str(who) {
        accounts::by_id(&st.pg, id).await
    } else if let Some(hex) = who.strip_prefix("bro-").filter(|h| {
        h.len() == 12
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        accounts::by_handle_hex(&st.pg, hex).await
    } else {
        Ok(None)
    };
    found.ok().flatten()
}

/// `GET /sso/avatar/{who}`: the profile picture of an account, for sites that sign in with it (the forum takes it
/// over). `who` is the account id (`sub`) or the sign-in `handle`. `404` without a picture. Public: the picture is
/// shown in the forum anyway.
pub async fn avatar(
    State(st): State<AppState>,
    axum::extract::Path(who): axum::extract::Path<String>,
) -> Response {
    let file = find_by_who(&st, &who)
        .await
        .filter(|a| a.status == "active")
        .and_then(|a| a.avatar);
    let Some(file) = file else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(bytes) = crate::api::avatar::read(&st, &file).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut res = axum::body::Body::from(bytes).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        crate::api::avatar::content_type(&file)
            .parse()
            .expect("static"),
    );
    h.insert(header::CACHE_CONTROL, "no-cache".parse().expect("static"));
    // the forum compares this to see whether the picture changed
    if let Ok(v) = file.parse() {
        h.insert("x-avatar", v);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_is_stable_and_forum_safe() {
        let id = Uuid::parse_str("7f3a9c2e-1b4d-4e6f-8a01-23456789abcd").unwrap();
        assert_eq!(handle(id), "bro-23456789abcd");
        assert_eq!(handle(id), handle(id));
        let h = handle(Uuid::new_v4());
        assert_eq!(h.len(), 16);
        assert!(
            h.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        );
    }

    #[test]
    fn pkce_s256_is_checked() {
        // RFC 7636 appendix B
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(valid_verifier(verifier));
        assert!(pkce_ok(challenge, verifier));
        assert!(!pkce_ok(
            challenge,
            "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXl"
        ));
        assert!(!valid_verifier("short"));
        assert!(!valid_verifier(&"a ".repeat(30)));
    }

    #[test]
    fn a_code_works_once() {
        let exp = now() + 60;
        assert!(first_use("test-code-1", exp));
        assert!(!first_use("test-code-1", exp));
        assert!(first_use("test-code-2", exp));
    }

    #[test]
    fn client_redirect_back_is_encoded() {
        let r = back_to_client("https://b.example/cb", &[("code", "a b&c"), ("state", "")]);
        let loc = r.headers().get(header::LOCATION).unwrap().to_str().unwrap();
        assert_eq!(loc, "https://b.example/cb?code=a%20b%26c");
        let r = back_to_client("https://b.example/cb?x=1", &[("error", "access_denied")]);
        let loc = r.headers().get(header::LOCATION).unwrap().to_str().unwrap();
        assert_eq!(loc, "https://b.example/cb?x=1&error=access_denied");
    }

    #[test]
    fn basic_credentials_are_read() {
        let f = TokenForm {
            grant_type: None,
            code: None,
            redirect_uri: None,
            client_id: Some("form".into()),
            client_secret: Some("fs".into()),
            code_verifier: None,
        };
        let mut h = HeaderMap::new();
        assert_eq!(
            client_credentials(&h, &f),
            Some(("form".into(), "fs".into()))
        );
        h.insert(
            header::AUTHORIZATION,
            format!("Basic {}", STANDARD.encode("forum:s3cret"))
                .parse()
                .unwrap(),
        );
        assert_eq!(
            client_credentials(&h, &f),
            Some(("forum".into(), "s3cret".into()))
        );
    }
}
