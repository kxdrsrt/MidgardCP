//! IP bans per realm (permission `ip.ban`), written to rAthena's `ipbanlist`.
//!
//! Guards: only rAthena's four pattern shapes; nobody bans a range that contains their own current address (or
//! every address); a reason is required and everything lands in the audit log.

use std::net::IpAddr;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use midgard_rathena::ipban::{self, IpPattern};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::admin::{Staff, audit, reason};
use super::game_accounts::realm;
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";

#[derive(Serialize, ToSchema)]
pub struct IpBanView {
    /// rAthena form, e.g. `203.0.113.*`.
    pattern: String,
    /// `YYYY-MM-DD HH:MM:SS`, time zone of the realm database.
    since: String,
    /// `null` = permanent.
    until: Option<String>,
    reason: String,
}

#[derive(Deserialize, ToSchema)]
pub struct IpBanBody {
    /// `203.0.113.7`, `203.0.113.*`, `203.0.*`, `203.*` or `/8`, `/16`, `/24`, `/32`.
    pattern: String,
    /// 1–3650; `null` = permanent.
    days: Option<u32>,
    reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct IpBanResult {
    /// The pattern as stored.
    pattern: String,
    /// Addresses covered.
    addresses: u64,
}

#[derive(Deserialize, ToSchema)]
pub struct IpUnbanBody {
    pattern: String,
    reason: String,
}

fn unavailable(_: sqlx::Error) -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
}

fn write_pool<'a>(st: &'a AppState, realm_id: &str) -> ApiResult<&'a sqlx::MySqlPool> {
    let (_, pools) = realm(st, realm_id)?;
    pools.write.as_ref().ok_or(ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "realm_read_only",
    ))
}

/// IP bans in force on a realm, newest first.
#[utoipa::path(get, path = "/admin/realms/{realm}/ip-bans", tag = "admin", operation_id = "ip_ban_list",
    params(("realm" = String, Path, description = "Realm id")),
    responses((status = OK, body = Vec<IpBanView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown realm"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn list(
    State(st): State<AppState>,
    s: Staff,
    Path(realm_id): Path<String>,
) -> ApiResult<Json<Vec<IpBanView>>> {
    s.need("ip.ban")?;
    let (_, pools) = realm(&st, &realm_id)?;
    let bans = ipban::list(&pools.read).await.map_err(unavailable)?;
    Ok(Json(
        bans.into_iter()
            .map(|b| IpBanView {
                pattern: b.pattern,
                since: b.since,
                until: b.until,
                reason: b.reason,
            })
            .collect(),
    ))
}

/// Bans an address or range from the realm's login server.
#[utoipa::path(post, path = "/admin/realms/{realm}/ip-bans", tag = "admin", operation_id = "ip_ban",
    params(("realm" = String, Path, description = "Realm id")), request_body = IpBanBody,
    responses((status = CREATED, body = IpBanResult, description = "Banned"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission, or the range contains your own address"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown realm"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "Just banned (same pattern, same second)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Pattern, days or reason invalid"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable or read-only")))]
pub async fn ban(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(realm_id): Path<String>,
    Json(b): Json<IpBanBody>,
) -> ApiResult<(StatusCode, Json<IpBanResult>)> {
    s.need("ip.ban")?;
    let why = reason(&b.reason)?;
    let pattern =
        IpPattern::parse(&b.pattern).ok_or_else(|| ApiError::bad("ip_pattern_invalid"))?;
    if b.days.is_some_and(|d| !(1..=3650).contains(&d)) {
        return Err(ApiError::bad("days_invalid"));
    }
    if let Some(IpAddr::V4(own)) = ip.0
        && pattern.contains(own)
    {
        return Err(ApiError::forbidden("ip_is_yours"));
    }
    let w = write_pool(&st, &realm_id)?;
    let note = format!("MidgardCP, {}: {why}", s.auth.account.display_name);
    if !ipban::ban(w, pattern, b.days, &note)
        .await
        .map_err(unavailable)?
    {
        return Err(ApiError::conflict("already_banned"));
    }
    audit(
        &st,
        &s,
        "admin.ip_banned",
        &pattern.to_string(),
        Some(&realm_id),
        ip,
        json!({ "reason": why, "days": b.days }),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(IpBanResult {
            pattern: pattern.to_string(),
            addresses: pattern.size(),
        }),
    ))
}

/// Lifts every ban of a pattern.
#[utoipa::path(post, path = "/admin/realms/{realm}/ip-bans/unban", tag = "admin", operation_id = "ip_unban",
    params(("realm" = String, Path, description = "Realm id")), request_body = IpUnbanBody,
    responses((status = NO_CONTENT, description = "Lifted"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown realm or no such ban"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Pattern or reason invalid"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable or read-only")))]
pub async fn unban(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(realm_id): Path<String>,
    Json(b): Json<IpUnbanBody>,
) -> ApiResult<StatusCode> {
    s.need("ip.ban")?;
    let why = reason(&b.reason)?;
    let pattern =
        IpPattern::parse(&b.pattern).ok_or_else(|| ApiError::bad("ip_pattern_invalid"))?;
    let w = write_pool(&st, &realm_id)?;
    if !ipban::unban(w, &pattern.to_string())
        .await
        .map_err(unavailable)?
    {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "admin.ip_unbanned",
        &pattern.to_string(),
        Some(&realm_id),
        ip,
        json!({ "reason": why }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
