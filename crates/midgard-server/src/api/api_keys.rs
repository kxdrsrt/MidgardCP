//! API keys for tools (docs/04-security.md §6, docs/11-api.md): `mcp_<8-char prefix>_<43-char secret>`, shown once,
//! stored as prefix + BLAKE2b. Sent as `Authorization: Bearer …`, never with cookies; a key is not a user, so it
//! only opens what its scopes name (today the remote MCP endpoint, `POST /mcp`). Staff with `api_keys.manage` creates
//! (after re-entering the password) and revokes them; every key has a rate tier.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use midgard_store::api_key::{self, ApiKey, NewKey};
use rand::Rng;
use rand::distr::Alphanumeric;
use serde::{Deserialize, Serialize};
use serde_json::json;
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use uuid::Uuid;

use super::admin::{Staff, audit};
use super::{ApiError, ApiResult, ClientIp, Limits, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
const PREFIX_LEN: usize = 8;
const SECRET_LEN: usize = 43;

/// What a key may do.
pub const SCOPES: &[&str] = &["mcp:read", "mcp:write"];
/// Requests per minute per key.
pub const TIERS: &[(&str, u32)] = &[("standard", 120), ("high", 1200)];

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

fn random(n: usize) -> String {
    rand::rng()
        .sample_iter(Alphanumeric)
        .take(n)
        .map(char::from)
        .collect()
}

/// `(prefix, key)`; the secret has ~256 bits.
fn generate() -> (String, String) {
    let prefix = random(PREFIX_LEN);
    let key = format!("mcp_{prefix}_{}", random(SECRET_LEN));
    (prefix, key)
}

/// The prefix of a well-formed key.
fn parse(key: &str) -> Option<&str> {
    let rest = key.strip_prefix("mcp_")?;
    let (prefix, secret) = rest.split_once('_')?;
    let ok = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_alphanumeric());
    (ok(prefix, PREFIX_LEN) && ok(secret, SECRET_LEN)).then_some(prefix)
}

/// A request made with a valid key, on behalf of the staff member who made it.
pub struct KeyAuth {
    pub key: ApiKey,
    /// The creator and their roles now (a key never does more than its creator may today).
    pub creator: uuid::Uuid,
    pub grants: midgard_store::roles::Grants,
}

/// The permission a scope needs from the key's creator: reading lists accounts, writing bans.
pub fn scope_permission(scope: &str) -> &'static str {
    if scope == "mcp:write" {
        "game.ban"
    } else {
        "accounts.view"
    }
}

impl KeyAuth {
    pub fn has(&self, scope: &str) -> bool {
        self.key.scopes.iter().any(|s| s == scope)
    }
}

/// Checks `Authorization: Bearer mcp_…`: 401 `api_key_missing`, 401 `api_key_invalid` (also unknown, revoked or
/// expired – one answer for all), 429 per the key's tier.
pub async fn authenticate(st: &AppState, headers: &HeaderMap) -> ApiResult<KeyAuth> {
    let value = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("api_key_missing"))?;
    let token = value
        .split_once(' ')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim())
        .ok_or_else(|| ApiError::unauthorized("api_key_missing"))?;
    let invalid = || ApiError::unauthorized("api_key_invalid");
    let prefix = parse(token).ok_or_else(invalid)?;
    let (key, stored) = api_key::by_prefix(&st.pg, prefix)
        .await?
        .ok_or_else(invalid)?;
    let matches = bool::from(api_key::hash(token).as_slice().ct_eq(stored.as_slice()));
    let now = OffsetDateTime::now_utc();
    if !matches || key.revoked_at.is_some() || key.expires_at.is_some_and(|e| e <= now) {
        return Err(invalid());
    }
    // The creator must still be an active staff member with the permissions behind every scope.
    let creator = key.created_by.ok_or_else(invalid)?;
    let active = midgard_store::accounts::by_id(&st.pg, creator)
        .await?
        .is_some_and(|a| a.status == "active");
    let grants = midgard_store::roles::grants(&st.pg, creator).await?;
    if !active || !key.scopes.iter().all(|s| grants.has(scope_permission(s))) {
        return Err(invalid());
    }
    let limiter = if key.tier == "high" {
        &st.api.limits.api_high
    } else {
        &st.api.limits.api_standard
    };
    Limits::check(limiter, key.id.to_string())?;
    if let Err(e) = api_key::touch(&st.pg, key.id).await {
        tracing::warn!("api key last use: {e}");
    }
    Ok(KeyAuth {
        key,
        creator,
        grants,
    })
}

// ---------- staff ----------

#[derive(Serialize, ToSchema)]
pub struct ApiKeyView {
    id: String,
    /// The visible part (`mcp_<prefix>_…`).
    prefix: String,
    name: String,
    scopes: Vec<String>,
    tier: String,
    /// `active`, `expired` or `revoked`.
    state: String,
    created_at: String,
    expires_at: Option<String>,
    last_used_at: Option<String>,
    revoked_at: Option<String>,
}

fn view(k: ApiKey) -> ApiKeyView {
    let now = OffsetDateTime::now_utc();
    let state = if k.revoked_at.is_some() {
        "revoked"
    } else if k.expires_at.is_some_and(|e| e <= now) {
        "expired"
    } else {
        "active"
    };
    ApiKeyView {
        id: k.id.to_string(),
        prefix: k.prefix,
        name: k.name,
        scopes: k.scopes,
        tier: k.tier,
        state: state.into(),
        created_at: rfc3339(k.created_at),
        expires_at: k.expires_at.map(rfc3339),
        last_used_at: k.last_used_at.map(rfc3339),
        revoked_at: k.revoked_at.map(rfc3339),
    }
}

#[derive(Serialize, ToSchema)]
pub struct TierView {
    id: String,
    per_minute: u32,
}

#[derive(Serialize, ToSchema)]
pub struct ApiKeysView {
    keys: Vec<ApiKeyView>,
    /// Scopes a key can have.
    scopes: Vec<String>,
    tiers: Vec<TierView>,
}

/// All keys (without secrets), the scopes and tiers (permission `api_keys.manage`).
#[utoipa::path(get, path = "/admin/api-keys", tag = "admin", operation_id = "admin_api_keys",
    responses((status = OK, body = ApiKeysView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`api_keys.manage`)")))]
pub async fn list(State(st): State<AppState>, s: Staff) -> ApiResult<Json<ApiKeysView>> {
    s.need("api_keys.manage")?;
    Ok(Json(ApiKeysView {
        keys: api_key::list(&st.pg).await?.into_iter().map(view).collect(),
        scopes: SCOPES.iter().map(|s| (*s).to_string()).collect(),
        tiers: TIERS
            .iter()
            .map(|(id, per_minute)| TierView {
                id: (*id).into(),
                per_minute: *per_minute,
            })
            .collect(),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct CreateKeyBody {
    /// What the key is for, 1–100 characters (e.g. "VS Code on my laptop").
    name: String,
    scopes: Vec<String>,
    /// `standard` or `high`.
    tier: String,
    /// Valid for this many days (1–3650); `null` = until revoked.
    expires_days: Option<u32>,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedKey {
    /// The whole key: shown this once, never again.
    key: String,
    api_key: ApiKeyView,
}

/// Creates a key; needs the password entered again recently (permission `api_keys.manage`).
#[utoipa::path(post, path = "/admin/api-keys", tag = "admin", operation_id = "admin_api_key_create",
    request_body = CreateKeyBody,
    responses((status = CREATED, body = CreatedKey, description = "Created; `key` is shown only now"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`api_keys.manage`), `reauth_required`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`name_invalid`, `scopes_invalid`, `tier_invalid`, `expiry_invalid`")))]
pub async fn create(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(b): Json<CreateKeyBody>,
) -> ApiResult<(StatusCode, Json<CreatedKey>)> {
    s.need("api_keys.manage")?;
    super::auth::require_reauth(&s.auth)?;
    let name = b.name.trim();
    if !(1..=100).contains(&name.chars().count()) {
        return Err(ApiError::bad("name_invalid"));
    }
    let mut scopes = b.scopes.clone();
    // Writing over MCP needs the endpoint, which reading opens.
    if scopes.iter().any(|s| s == "mcp:write") {
        scopes.push("mcp:read".into());
    }
    scopes.sort();
    scopes.dedup();
    if scopes.is_empty() || scopes.iter().any(|s| !SCOPES.contains(&s.as_str())) {
        return Err(ApiError::bad("scopes_invalid"));
    }
    // A key may not do more than its creator.
    for scope in &scopes {
        s.need(scope_permission(scope))?;
    }
    if !TIERS.iter().any(|(t, _)| *t == b.tier) {
        return Err(ApiError::bad("tier_invalid"));
    }
    let expires_at = match b.expires_days {
        None => None,
        Some(d @ 1..=3650) => Some(OffsetDateTime::now_utc() + time::Duration::days(i64::from(d))),
        Some(_) => return Err(ApiError::bad("expiry_invalid")),
    };
    let (prefix, key) = generate();
    let created = api_key::create(
        &st.pg,
        &NewKey {
            prefix: &prefix,
            key: &key,
            name,
            scopes: &scopes,
            tier: &b.tier,
            created_by: s.auth.account.id,
            expires_at,
        },
    )
    .await?;
    audit(
        &st,
        &s,
        "api_key.created",
        &created.id.to_string(),
        None,
        ip,
        json!({ "name": name, "prefix": prefix, "scopes": scopes, "tier": b.tier, "expires_at": expires_at.map(rfc3339) }),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedKey {
            key,
            api_key: view(created),
        }),
    ))
}

/// Revokes a key at once (permission `api_keys.manage`).
#[utoipa::path(delete, path = "/admin/api-keys/{id}", tag = "admin", operation_id = "admin_api_key_revoke",
    params(("id" = String, Path, description = "Key id")),
    responses((status = NO_CONTENT, description = "Revoked"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`api_keys.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such key, or revoked before")))]
pub async fn revoke(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.need("api_keys.manage")?;
    let id = Uuid::parse_str(&id).map_err(|_| ApiError::not_found())?;
    if !api_key::revoke(&st.pg, id).await? {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "api_key.revoked",
        &id.to_string(),
        None,
        ip,
        json!({}),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_the_documented_shape() {
        let (prefix, key) = generate();
        assert_eq!(parse(&key), Some(prefix.as_str()));
        assert_eq!(key.len(), 4 + PREFIX_LEN + 1 + SECRET_LEN);
        assert_ne!(generate().1, key);
        for bad in [
            "",
            "mcp_",
            "mcp_short_x",
            &key[..key.len() - 1],
            &format!("{key}x"),
            &key.replacen("mcp_", "xyz_", 1),
            &format!("mcp_{prefix}_{}", "!".repeat(SECRET_LEN)),
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
