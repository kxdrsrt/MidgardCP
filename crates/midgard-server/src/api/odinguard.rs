//! Staff → Anti-Cheat (docs/07-ecosystem.md §2): OdinGuard's flags, machines and machine bans for realms that run
//! it. OdinGuard has no HTTP API; this reads and writes its `og_*` tables in the realm database as its
//! `docs/INTEGRATION.md` §9a allows. Module `odinguard`; reads need `accounts.view`, writes `game.ban`.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use midgard_rathena::odinguard as og;
use midgard_store::staff;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};

use super::admin::{Staff, audit, reason, write_pool};
use super::game_accounts::realm;
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
const PER_PAGE: u32 = 50;

fn unavailable<E>(_: E) -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
}

/// The realm's read pool, if the module is on and the realm has OdinGuard's tables.
async fn og_realm<'a>(st: &'a AppState, realm_id: &str) -> ApiResult<&'a sqlx::MySqlPool> {
    super::features::need(st, |f| f.odinguard).await?;
    let (_, pools) = realm(st, realm_id)?;
    if !og::present(&pools.read).await.map_err(unavailable)? {
        return Err(ApiError::conflict("odinguard_missing"));
    }
    Ok(&pools.read)
}

#[derive(Serialize, ToSchema)]
pub struct OgFlag {
    id: u64,
    /// Game server time, `YYYY-MM-DDTHH:MM:SS`.
    time: String,
    /// Machine id (64 hex characters).
    unique_id: String,
    account_id: u32,
    char_name: String,
    rule: String,
    score: i32,
    /// The rule asks for a ban; OdinGuard's ban wave turns it into one.
    ban: bool,
    detail: String,
    /// `open`, `banned`, `cleared`.
    state: String,
}

impl From<og::Flag> for OgFlag {
    fn from(f: og::Flag) -> Self {
        Self {
            id: f.id,
            time: f.time,
            unique_id: f.unique_id,
            account_id: f.account_id,
            char_name: f.char_name,
            rule: f.rule,
            score: f.score,
            ban: f.ban,
            detail: f.detail,
            state: f.state,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct OgFlagPage {
    total: u64,
    page: u32,
    per_page: u32,
    flags: Vec<OgFlag>,
}

#[derive(Deserialize, IntoParams)]
pub struct FlagQuery {
    /// `open` (default), `banned`, `cleared` or `all`.
    state: Option<String>,
    account_id: Option<u32>,
    /// From 1.
    page: Option<u32>,
}

/// OdinGuard's flags, newest first (permission `accounts.view`).
#[utoipa::path(get, path = "/admin/realms/{realm}/odinguard/flags", tag = "admin", operation_id = "odinguard_flags",
    params(("realm" = String, Path, description = "Realm id"), FlagQuery),
    responses((status = OK, body = OgFlagPage, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off or no such realm"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "The realm does not run OdinGuard (`odinguard_missing`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Unknown state"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn flags(
    State(st): State<AppState>,
    s: Staff,
    Path(realm_id): Path<String>,
    Query(q): Query<FlagQuery>,
) -> ApiResult<Json<OgFlagPage>> {
    s.need("accounts.view")?;
    let state = match q.state.as_deref().unwrap_or("open") {
        "all" => None,
        x @ ("open" | "banned" | "cleared") => Some(x),
        _ => return Err(ApiError::bad("state_invalid")),
    };
    let read = og_realm(&st, &realm_id).await?;
    let page = q.page.unwrap_or(1).clamp(1, 10_000);
    let (total, list) = og::flags(read, state, q.account_id, PER_PAGE, (page - 1) * PER_PAGE)
        .await
        .map_err(unavailable)?;
    Ok(Json(OgFlagPage {
        total,
        page,
        per_page: PER_PAGE,
        flags: list.into_iter().map(Into::into).collect(),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct OgReason {
    /// 3–500 characters, kept in the audit log (OdinGuard keeps the first 255 for bans).
    reason: String,
}

/// Marks an open flag as a false positive (permission `game.ban`); the ban wave skips it.
#[utoipa::path(post, path = "/admin/realms/{realm}/odinguard/flags/{id}/clear", tag = "admin", operation_id = "odinguard_clear_flag",
    params(("realm" = String, Path, description = "Realm id"), ("id" = u64, Path, description = "Flag id")),
    request_body = OgReason,
    responses((status = NO_CONTENT, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No open flag with this id"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "The realm does not run OdinGuard"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Reason missing"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable or read-only")))]
pub async fn clear_flag(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path((realm_id, id)): Path<(String, u64)>,
    Json(b): Json<OgReason>,
) -> ApiResult<StatusCode> {
    s.need("game.ban")?;
    let why = reason(&b.reason)?;
    og_realm(&st, &realm_id).await?;
    let w = write_pool(&st, &realm_id)?;
    if !og::clear_flag(w, id).await.map_err(unavailable)? {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "odinguard.flag_cleared",
        &id.to_string(),
        Some(&realm_id),
        ip,
        json!({ "reason": why }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct OgBan {
    id: u32,
    unique_id: String,
    reason: String,
    banned_by: String,
    created: String,
    /// `null` = permanent.
    expires: Option<String>,
}

impl From<og::Ban> for OgBan {
    fn from(b: og::Ban) -> Self {
        Self {
            id: b.id,
            unique_id: b.unique_id,
            reason: b.reason,
            banned_by: b.banned_by,
            created: b.created,
            expires: b.expires,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct OgMachine {
    unique_id: String,
    first_seen: String,
    last_seen: String,
    last_ip: String,
    /// Client build OdinGuard reported.
    build: String,
    /// Bans in force.
    bans: Vec<OgBan>,
    /// One of the machines the account is locked to.
    locked: bool,
}

#[derive(Serialize, ToSchema)]
pub struct OgEvent {
    id: u64,
    time: String,
    unique_id: String,
    char_name: String,
    /// What OdinGuard saw, e.g. `tool_found`, `alive_timeout`.
    kind: String,
    detail: String,
    /// What it did, e.g. `kick`, `ban`, or empty.
    action: String,
}

#[derive(Serialize, ToSchema)]
pub struct OgRelated {
    account_id: u32,
    /// `null` if the account no longer exists.
    userid: Option<String>,
    /// `machine` (same machine id) or `hardware` (same disks/board, e.g. after a reinstall).
    why: String,
    gm: bool,
}

#[derive(Serialize, ToSchema)]
pub struct OgAccount {
    account_id: u32,
    /// `null` if there is no such game account (OdinGuard keeps its rows).
    userid: Option<String>,
    gm: bool,
    open_flags: u64,
    machines: Vec<OgMachine>,
    events: Vec<OgEvent>,
    related: Vec<OgRelated>,
}

/// Hardware hashes two machines must share to count as the same hardware.
const SAME_HARDWARE: u32 = 3;

/// An account as OdinGuard sees it: machines, bans, events and related accounts (permission `accounts.view`).
#[utoipa::path(get, path = "/admin/realms/{realm}/odinguard/accounts/{account_id}", tag = "admin", operation_id = "odinguard_account",
    params(("realm" = String, Path, description = "Realm id"), ("account_id" = u32, Path, description = "Game account id")),
    responses((status = OK, body = OgAccount, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off or no such realm"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "The realm does not run OdinGuard"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn account(
    State(st): State<AppState>,
    s: Staff,
    Path((realm_id, account_id)): Path<(String, u32)>,
) -> ApiResult<Json<OgAccount>> {
    s.need("accounts.view")?;
    let read = og_realm(&st, &realm_id).await?;
    let (cfg, _) = realm(&st, &realm_id)?;
    let machines = og::machines(read, account_id).await.map_err(unavailable)?;
    let events = og::events(read, account_id, 100)
        .await
        .map_err(unavailable)?;
    let related = og::related(read, account_id, SAME_HARDWARE)
        .await
        .map_err(unavailable)?;
    let (open_flags, _) = og::flags(read, Some("open"), Some(account_id), 0, 0)
        .await
        .map_err(unavailable)?;
    let mut ids: Vec<u32> = related.iter().map(|(a, _)| *a).collect();
    ids.push(account_id);
    let names = og::account_names(read, &ids).await.map_err(unavailable)?;
    let find = |id: u32| names.iter().find(|(a, _, _)| *a == id);
    let me = find(account_id);
    Ok(Json(OgAccount {
        account_id,
        userid: me.map(|(_, u, _)| u.clone()),
        gm: me.is_some_and(|(_, _, g)| *g >= cfg.gm_group_min),
        open_flags,
        machines: machines
            .into_iter()
            .map(|m| OgMachine {
                unique_id: m.unique_id,
                first_seen: m.first_seen,
                last_seen: m.last_seen,
                last_ip: m.last_ip,
                build: m.build,
                bans: m.bans.into_iter().map(Into::into).collect(),
                locked: m.locked,
            })
            .collect(),
        events: events
            .into_iter()
            .map(|e| OgEvent {
                id: e.id,
                time: e.time,
                unique_id: e.unique_id,
                char_name: e.char_name,
                kind: e.kind,
                detail: e.detail,
                action: e.action,
            })
            .collect(),
        related: related
            .into_iter()
            .map(|(a, why)| {
                let n = find(a);
                OgRelated {
                    account_id: a,
                    userid: n.map(|(_, u, _)| u.clone()),
                    why,
                    gm: n.is_some_and(|(_, _, g)| *g >= cfg.gm_group_min),
                }
            })
            .collect(),
    }))
}

/// Machine bans in force, newest first (permission `accounts.view`).
#[utoipa::path(get, path = "/admin/realms/{realm}/odinguard/bans", tag = "admin", operation_id = "odinguard_bans",
    params(("realm" = String, Path, description = "Realm id")),
    responses((status = OK, body = Vec<OgBan>, description = "Success, at most 200"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off or no such realm"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "The realm does not run OdinGuard"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn bans(
    State(st): State<AppState>,
    s: Staff,
    Path(realm_id): Path<String>,
) -> ApiResult<Json<Vec<OgBan>>> {
    s.need("accounts.view")?;
    let read = og_realm(&st, &realm_id).await?;
    let list = og::active_bans(read, None, 200)
        .await
        .map_err(unavailable)?;
    Ok(Json(list.into_iter().map(Into::into).collect()))
}

#[derive(Deserialize, ToSchema)]
pub struct OgBanBody {
    reason: String,
    /// 1–3650; leave out for good.
    days: Option<u32>,
    /// Kick whoever plays on this machine now.
    #[serde(default)]
    kick: bool,
}

#[derive(Serialize, ToSchema)]
pub struct OgBanResult {
    ban_id: u64,
    /// `true` if a kick was queued.
    kicked: bool,
}

/// Bans a machine (permission `game.ban`): every account on it is locked out at the next login. Machines a GM account
/// used need an administrator, as do machines of web accounts that rank at or above the caller's.
#[utoipa::path(post, path = "/admin/realms/{realm}/odinguard/machines/{unique_id}/ban", tag = "admin", operation_id = "odinguard_ban_machine",
    params(("realm" = String, Path, description = "Realm id"), ("unique_id" = String, Path, description = "Machine id (64 hex characters)")),
    request_body = OgBanBody,
    responses((status = OK, body = OgBanResult, description = "Banned"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission or rank (a GM account used this machine)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "OdinGuard has not seen this machine"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "The realm does not run OdinGuard"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Reason missing, days out of range or not a machine id"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable or read-only")))]
pub async fn ban_machine(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path((realm_id, unique_id)): Path<(String, String)>,
    Json(b): Json<OgBanBody>,
) -> ApiResult<Json<OgBanResult>> {
    s.need("game.ban")?;
    let why = reason(&b.reason)?;
    if b.days.is_some_and(|d| !(1..=3650).contains(&d)) {
        return Err(ApiError::bad("days_invalid"));
    }
    if !og::machine_id_ok(&unique_id) {
        return Err(ApiError::bad("machine_invalid"));
    }
    let unique_id = unique_id.to_ascii_lowercase();
    let read = og_realm(&st, &realm_id).await?;
    let (cfg, _) = realm(&st, &realm_id)?;
    let accounts = og::accounts_on(read, &unique_id)
        .await
        .map_err(unavailable)?;
    if accounts.is_empty() {
        return Err(ApiError::not_found());
    }
    let names = og::account_names(read, &accounts)
        .await
        .map_err(unavailable)?;
    if !s.is_super() && names.iter().any(|(_, _, g)| *g >= cfg.gm_group_min) {
        return Err(ApiError::forbidden("rank_too_low"));
    }
    for a in &accounts {
        if let Some(owner) = staff::owner_of(&st.pg, &realm_id, *a as i32).await? {
            s.may_act_on(&st, owner).await?;
        }
    }
    let w = write_pool(&st, &realm_id)?;
    let ban_id = og::ban_machine(w, &unique_id, &why, s.name(), b.days)
        .await
        .map_err(unavailable)?;
    let kicked = b.kick
        && og::kick_machine(w, &unique_id, &why, s.name())
            .await
            .is_ok();
    audit(
        &st,
        &s,
        "odinguard.machine_banned",
        &unique_id,
        Some(&realm_id),
        ip,
        json!({ "reason": why, "days": b.days, "kicked": kicked, "ban_id": ban_id, "accounts": accounts }),
    )
    .await?;
    Ok(Json(OgBanResult { ban_id, kicked }))
}

/// Lifts a machine ban (permission `game.ban`).
#[utoipa::path(post, path = "/admin/realms/{realm}/odinguard/bans/{id}/lift", tag = "admin", operation_id = "odinguard_lift_ban",
    params(("realm" = String, Path, description = "Realm id"), ("id" = u32, Path, description = "Ban id")),
    request_body = OgReason,
    responses((status = NO_CONTENT, description = "Done"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such ban"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "The realm does not run OdinGuard"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Reason missing"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable or read-only")))]
pub async fn lift_ban(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path((realm_id, id)): Path<(String, u32)>,
    Json(b): Json<OgReason>,
) -> ApiResult<StatusCode> {
    s.need("game.ban")?;
    let why = reason(&b.reason)?;
    og_realm(&st, &realm_id).await?;
    let w = write_pool(&st, &realm_id)?;
    let Some(machine) = og::lift_ban(w, id).await.map_err(unavailable)? else {
        return Err(ApiError::not_found());
    };
    audit(
        &st,
        &s,
        "odinguard.ban_lifted",
        &machine,
        Some(&realm_id),
        ip,
        json!({ "reason": why, "ban_id": id }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
