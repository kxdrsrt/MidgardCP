//! Passkeys (docs/04-security.md, "Passkeys"): register under Security, sign in without e-mail and password, confirm
//! sensitive actions. A passkey always asks for user verification (PIN, fingerprint, face), so a sign-in with it
//! counts as two factors. Verification: `crate::webauthn`.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum_extra::extract::cookie::CookieJar;
use midgard_store::passkey::{self, NewPasskey};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::admin::rfc3339;
use super::auth::{audit_bg, reload, require_reauth, start_session};
use super::{ApiError, ApiResult, Authed, ClientIp, Limits, Problem};
use crate::app::AppState;
use crate::webauthn::{self, Rp, b64, unb64};

const ERR: &str = "application/problem+json";
const CHALLENGE_MINUTES: i32 = 5;
const TIMEOUT_MS: u32 = 300_000;
const MAX_PER_ACCOUNT: usize = 20;

pub(crate) fn rp(st: &AppState) -> Option<Rp> {
    st.api
        .config
        .server
        .public_url
        .as_deref()
        .and_then(Rp::from_public_url)
}

fn need_rp(st: &AppState) -> ApiResult<Rp> {
    rp(st).ok_or(ApiError::conflict("passkeys_unavailable"))
}

async fn new_challenge(
    st: &AppState,
    purpose: &str,
    account: Option<Uuid>,
) -> ApiResult<(Uuid, [u8; 32])> {
    let mut c = [0u8; 32];
    rand::rng().fill_bytes(&mut c);
    let id = passkey::challenge(&st.pg, purpose, account, &c, CHALLENGE_MINUTES).await?;
    Ok((id, c))
}

async fn take_challenge(
    st: &AppState,
    id: &str,
    purpose: &str,
) -> ApiResult<(Vec<u8>, Option<Uuid>)> {
    let id = Uuid::parse_str(id).map_err(|_| ApiError::bad("passkey_challenge"))?;
    passkey::take_challenge(&st.pg, id, purpose)
        .await?
        .ok_or(ApiError::bad("passkey_challenge"))
}

/// Wrong origin or signature: someone else's answer (401). Anything else is a malformed or stale answer (422).
fn bad(code: &'static str) -> ApiError {
    match code {
        "passkey_origin" | "passkey_signature" => ApiError::unauthorized(code),
        _ => ApiError::bad(code),
    }
}

#[derive(Serialize, ToSchema)]
pub struct PasskeyOptions {
    /// Send back with the answer.
    challenge_id: String,
    /// `PublicKeyCredentialCreationOptionsJSON` / `PublicKeyCredentialRequestOptionsJSON` (WebAuthn Level 3):
    /// binary fields as base64url, ready for `PublicKeyCredential.parse…OptionsFromJSON`.
    #[schema(value_type = Object)]
    public_key: serde_json::Value,
}

#[derive(Serialize, ToSchema)]
pub struct PasskeyView {
    id: String,
    name: String,
    /// Synced to other devices (iCloud Keychain, Google Password Manager, a password manager …).
    synced: bool,
    created_at: String,
    last_used_at: Option<String>,
}

impl From<passkey::Passkey> for PasskeyView {
    fn from(p: passkey::Passkey) -> Self {
        Self {
            id: p.id.to_string(),
            name: p.name,
            synced: p.backed_up,
            created_at: rfc3339(p.created_at),
            last_used_at: p.last_used_at.map(rfc3339),
        }
    }
}

/// Your passkeys.
#[utoipa::path(get, path = "/me/passkeys", tag = "me", operation_id = "passkeys",
    responses((status = OK, body = Vec<PasskeyView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in")))]
pub async fn list(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<Vec<PasskeyView>>> {
    Ok(Json(
        passkey::list(&st.pg, auth.account.id)
            .await?
            .into_iter()
            .map(Into::into)
            .collect(),
    ))
}

/// Starts adding a passkey (fresh re-authentication needed); the browser creates it with these options.
#[utoipa::path(post, path = "/me/passkeys/options", tag = "me", operation_id = "passkey_create_options",
    responses((status = OK, body = PasskeyOptions, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`reauth_required` or `email_not_verified`"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`passkeys_unavailable` (the site has no https domain) or `passkey_limit`")))]
pub async fn create_options(
    State(st): State<AppState>,
    auth: Authed,
) -> ApiResult<Json<PasskeyOptions>> {
    require_reauth(&auth)?;
    crate::api::auth::need_verified(&auth)?;
    let rp = need_rp(&st)?;
    let existing = passkey::list(&st.pg, auth.account.id).await?;
    if existing.len() >= MAX_PER_ACCOUNT {
        return Err(ApiError::conflict("passkey_limit"));
    }
    let (challenge_id, c) = new_challenge(&st, "register", Some(auth.account.id)).await?;
    let a = &auth.account;
    Ok(Json(PasskeyOptions {
        challenge_id: challenge_id.to_string(),
        public_key: json!({
            "rp": { "id": rp.id, "name": rp.id },
            "user": { "id": b64(a.id.as_bytes()), "name": a.email, "displayName": a.display_name },
            "challenge": b64(&c),
            "pubKeyCredParams": [
                { "type": "public-key", "alg": webauthn::EDDSA },
                { "type": "public-key", "alg": webauthn::ES256 },
                { "type": "public-key", "alg": webauthn::RS256 },
            ],
            "timeout": TIMEOUT_MS,
            "attestation": "none",
            "authenticatorSelection": {
                "residentKey": "required", "requireResidentKey": true, "userVerification": "required",
            },
            "excludeCredentials": existing.iter()
                .map(|p| json!({ "type": "public-key", "id": b64(&p.credential_id) }))
                .collect::<Vec<_>>(),
        }),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct AttestationResponse {
    #[serde(rename = "clientDataJSON")]
    client_data_json: String,
    #[serde(rename = "attestationObject")]
    attestation_object: String,
}

#[derive(Deserialize, ToSchema)]
pub struct NewCredentialJson {
    #[serde(rename = "rawId")]
    raw_id: String,
    response: AttestationResponse,
}

#[derive(Deserialize, ToSchema)]
pub struct PasskeyCreate {
    challenge_id: String,
    /// 1–64 characters, e.g. the device.
    name: String,
    /// `PublicKeyCredential.toJSON()` of the new credential.
    credential: NewCredentialJson,
}

/// Adds the passkey the browser created.
#[utoipa::path(post, path = "/me/passkeys", tag = "me", operation_id = "passkey_create", request_body = PasskeyCreate,
    responses((status = CREATED, body = PasskeyView, description = "Added"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in, or `passkey_origin` / `passkey_signature`"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`email_not_verified`"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`passkeys_unavailable` or `passkey_exists`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`name_invalid`, `passkey_invalid`, `passkey_algorithm`, `passkey_user_verification`, `passkey_challenge`")))]
pub async fn create(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
    Json(b): Json<PasskeyCreate>,
) -> ApiResult<(StatusCode, Json<PasskeyView>)> {
    crate::api::auth::need_verified(&auth)?;
    let rp = need_rp(&st)?;
    let name = b.name.trim();
    if !(1..=64).contains(&name.chars().count()) {
        return Err(ApiError::bad("name_invalid"));
    }
    let (challenge, owner) = take_challenge(&st, &b.challenge_id, "register").await?;
    if owner != Some(auth.account.id) {
        return Err(ApiError::bad("passkey_challenge"));
    }
    let cd = unb64(&b.credential.response.client_data_json).map_err(ApiError::bad)?;
    let att = unb64(&b.credential.response.attestation_object).map_err(ApiError::bad)?;
    let c = webauthn::register(&rp, &challenge, &cd, &att).map_err(bad)?;
    if unb64(&b.credential.raw_id).map_err(ApiError::bad)? != c.id {
        return Err(ApiError::bad("passkey_invalid"));
    }
    let id = passkey::create(
        &st.pg,
        &NewPasskey {
            account_id: auth.account.id,
            credential_id: &c.id,
            public_key: &c.public_key,
            alg: c.alg,
            sign_count: c.sign_count,
            name,
            aaguid: Uuid::from_bytes(c.aaguid),
            backup_eligible: c.backup_eligible,
            backed_up: c.backed_up,
        },
    )
    .await?
    .ok_or(ApiError::conflict("passkey_exists"))?;
    audit_bg(
        &st,
        Some(auth.account.id),
        "auth.passkey_added",
        ip,
        json!({ "name": name, "synced": c.backed_up }),
    );
    let p = passkey::list(&st.pg, auth.account.id)
        .await?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or(ApiError::not_found())?;
    Ok((StatusCode::CREATED, Json(p.into())))
}

/// Removes a passkey (fresh re-authentication needed).
#[utoipa::path(delete, path = "/me/passkeys/{id}", tag = "me", operation_id = "passkey_delete",
    params(("id" = String, Path, description = "Passkey id")),
    responses((status = NO_CONTENT, description = "Removed"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`reauth_required`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not yours or gone")))]
pub async fn delete(
    State(st): State<AppState>,
    ip: ClientIp,
    auth: Authed,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    require_reauth(&auth)?;
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::not_found())?;
    if !passkey::delete(&st.pg, auth.account.id, id).await? {
        return Err(ApiError::not_found());
    }
    audit_bg(
        &st,
        Some(auth.account.id),
        "auth.passkey_removed",
        ip,
        json!({ "id": id }),
    );
    Ok(StatusCode::NO_CONTENT)
}

/// Options to sign in with a passkey: the browser offers the passkeys it has for this site.
#[utoipa::path(post, path = "/auth/passkey/options", tag = "auth", operation_id = "passkey_login_options",
    responses((status = OK, body = PasskeyOptions, description = "Success"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`passkeys_unavailable`"),
        (status = TOO_MANY_REQUESTS, body = Problem, content_type = ERR, description = "Rate limit, see `Retry-After`")))]
pub async fn login_options(
    State(st): State<AppState>,
    ip: ClientIp,
) -> ApiResult<Json<PasskeyOptions>> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    let rp = need_rp(&st)?;
    let (challenge_id, c) = new_challenge(&st, "login", None).await?;
    Ok(Json(PasskeyOptions {
        challenge_id: challenge_id.to_string(),
        public_key: json!({
            "challenge": b64(&c), "rpId": rp.id, "timeout": TIMEOUT_MS, "userVerification": "required",
            "allowCredentials": [],
        }),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct AssertionResponse {
    #[serde(rename = "clientDataJSON")]
    client_data_json: String,
    #[serde(rename = "authenticatorData")]
    authenticator_data: String,
    signature: String,
    #[serde(rename = "userHandle", default)]
    user_handle: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct AssertionJson {
    #[serde(rename = "rawId")]
    raw_id: String,
    response: AssertionResponse,
}

#[derive(Deserialize, ToSchema)]
pub struct PasskeyAnswer {
    challenge_id: String,
    /// `PublicKeyCredential.toJSON()` of the assertion.
    credential: AssertionJson,
}

/// Checks an assertion; returns the passkey, already marked as used.
async fn check(
    st: &AppState,
    purpose: &str,
    b: &PasskeyAnswer,
) -> ApiResult<(passkey::Passkey, Option<Uuid>)> {
    let rp = need_rp(st)?;
    let (challenge, bound) = take_challenge(st, &b.challenge_id, purpose).await?;
    let raw_id = unb64(&b.credential.raw_id).map_err(ApiError::bad)?;
    let key = passkey::by_credential(&st.pg, &raw_id)
        .await?
        .ok_or(ApiError::unauthorized("passkey_unknown"))?;
    let r = &b.credential.response;
    if let Some(h) = r.user_handle.as_deref().filter(|h| !h.is_empty())
        && unb64(h).map_err(ApiError::bad)? != key.account_id.as_bytes()
    {
        return Err(ApiError::unauthorized("passkey_unknown"));
    }
    let cd = unb64(&r.client_data_json).map_err(ApiError::bad)?;
    let ad = unb64(&r.authenticator_data).map_err(ApiError::bad)?;
    let sig = unb64(&r.signature).map_err(ApiError::bad)?;
    let a =
        webauthn::authenticate(&rp, &challenge, &cd, &ad, &sig, &key.public_key).map_err(bad)?;
    if !passkey::used(&st.pg, key.id, a.sign_count, a.backed_up).await? {
        tracing::warn!(account = %key.account_id, passkey = %key.id, "passkey counter went back: possibly cloned");
        return Err(ApiError::unauthorized("passkey_counter"));
    }
    Ok((key, bound))
}

/// Signs in with a passkey: no e-mail, no password, no second code (the passkey verified the user).
#[utoipa::path(post, path = "/auth/passkey", tag = "auth", operation_id = "passkey_login", request_body = PasskeyAnswer,
    responses((status = OK, body = super::auth::SessionView, description = "Signed in"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "`passkey_unknown`, `passkey_origin`, `passkey_signature`, `passkey_counter`"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`account_locked`"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`passkeys_unavailable`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`passkey_challenge` (expired or used), `passkey_invalid`, `passkey_user_verification`"),
        (status = TOO_MANY_REQUESTS, body = Problem, content_type = ERR, description = "Rate limit, see `Retry-After`")))]
pub async fn login(
    State(st): State<AppState>,
    ip: ClientIp,
    jar: CookieJar,
    Json(b): Json<PasskeyAnswer>,
) -> ApiResult<impl IntoResponse> {
    Limits::check(&st.api.limits.auth_ip, ip.key())?;
    let (key, _) = check(&st, "login", &b).await?;
    let account = reload(&st, key.account_id).await?;
    if account.status != "active" {
        return Err(ApiError::forbidden("account_locked"));
    }
    audit_bg(
        &st,
        Some(account.id),
        "auth.login",
        ip,
        json!({ "mfa": true, "passkey": key.id }),
    );
    start_session(&st, jar, &account, true, ip).await
}

/// Options to confirm a sensitive action with one of your passkeys.
#[utoipa::path(post, path = "/auth/reauth/passkey/options", tag = "auth", operation_id = "passkey_reauth_options",
    responses((status = OK, body = PasskeyOptions, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`passkeys_unavailable` or `no_passkey`")))]
pub async fn reauth_options(
    State(st): State<AppState>,
    auth: Authed,
) -> ApiResult<Json<PasskeyOptions>> {
    let rp = need_rp(&st)?;
    let mine = passkey::list(&st.pg, auth.account.id).await?;
    if mine.is_empty() {
        return Err(ApiError::conflict("no_passkey"));
    }
    let (challenge_id, c) = new_challenge(&st, "reauth", Some(auth.account.id)).await?;
    Ok(Json(PasskeyOptions {
        challenge_id: challenge_id.to_string(),
        public_key: json!({
            "challenge": b64(&c), "rpId": rp.id, "timeout": TIMEOUT_MS, "userVerification": "required",
            "allowCredentials": mine.iter()
                .map(|p| json!({ "type": "public-key", "id": b64(&p.credential_id) }))
                .collect::<Vec<_>>(),
        }),
    }))
}

/// Fresh proof with a passkey, valid 10 minutes (like `/auth/reauth`).
#[utoipa::path(post, path = "/auth/reauth/passkey", tag = "auth", operation_id = "passkey_reauth", request_body = PasskeyAnswer,
    responses((status = NO_CONTENT, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in, or not one of your passkeys"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`passkey_challenge`, `passkey_invalid`, `passkey_user_verification`")))]
pub async fn reauth(
    State(st): State<AppState>,
    auth: Authed,
    Json(b): Json<PasskeyAnswer>,
) -> ApiResult<StatusCode> {
    let (key, bound) = check(&st, "reauth", &b).await?;
    if bound != Some(auth.account.id) || key.account_id != auth.account.id {
        return Err(ApiError::unauthorized("passkey_unknown"));
    }
    midgard_store::accounts::mark_reauth(&st.pg, auth.session.id).await?;
    Ok(StatusCode::NO_CONTENT)
}
