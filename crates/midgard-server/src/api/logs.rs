//! Staff log viewer (permission `logs.view`; the chat log needs `logs.chat`, and every look at it is audited):
//! rAthena's log tables, newest first, a page at a time.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use midgard_rathena::logs::{self, LogFilter, LogKind};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::{IntoParams, ToSchema};

use super::admin::{Staff, audit};
use super::game_accounts::realm;
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;
use crate::gamedata::game_data;

const ERR: &str = "application/problem+json";

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LogQuery {
    char_id: Option<u32>,
    account_id: Option<u32>,
    /// Item id (`pick`, `feeding`) or monster id (`mvp`).
    item_id: Option<u32>,
    map: Option<String>,
    /// `login` only: user name, exact.
    user: Option<String>,
    /// `login` only: IP address, exact.
    ip: Option<String>,
    /// `next` of the previous page.
    cursor: Option<String>,
    /// 1–200 (default 50).
    limit: Option<u32>,
}

#[derive(Serialize, ToSchema)]
pub struct LogEntry {
    id: i64,
    /// `YYYY-MM-DDTHH:MM:SS`, the game server's local time.
    time: String,
    char_id: Option<u32>,
    /// From the log row if it has one, else the character's current name.
    char_name: Option<String>,
    account_id: Option<u32>,
    map: Option<String>,
    /// rAthena's type letter, e.g. `M` (monster drop) in the pick log; `cash`: type + cash type.
    code: Option<String>,
    /// Item (`pick`, `feeding`) or monster (`mvp`).
    item_id: Option<u32>,
    item_name: Option<String>,
    amount: Option<i64>,
    refine: Option<u32>,
    cards: Vec<LogCard>,
    /// Zeny source character, chat channel/party/guild id, MVP prize item, fed target.
    other_id: Option<i64>,
    /// Command, NPC message, chat message (whispers: `<target>\t<message>`), login log text.
    text: Option<String>,
    ip: Option<String>,
    /// `login`: rAthena's result code (100 = accepted).
    result: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct LogCard {
    item_id: u32,
    name: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct LogPage {
    kind: String,
    entries: Vec<LogEntry>,
    /// Pass as `cursor` for older entries; `null` at the end.
    next: Option<String>,
}

fn short(v: Option<String>, max: usize) -> ApiResult<Option<String>> {
    let v = v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if v.as_ref().is_some_and(|s| s.chars().count() > max) {
        return Err(ApiError::bad("filter_too_long"));
    }
    Ok(v)
}

/// One page of a realm's log table (`pick`, `zeny`, `cash`, `mvp`, `command`, `npc`, `branch`, `chat`, `login`,
/// `feeding`), newest first. Filters without an index on big tables can be slow: every query stops after 5 s.
#[utoipa::path(get, path = "/admin/realms/{realm}/logs/{kind}", tag = "admin", operation_id = "realm_logs",
    params(("realm" = String, Path, description = "Realm id"), ("kind" = String, Path, description = "pick, zeny, cash, mvp, command, npc, branch, chat, login or feeding"), LogQuery),
    responses((status = OK, body = LogPage, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`logs.view`, chat: `logs.chat`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown realm or log"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "The log table does not exist (logging off in log_athena.conf?)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Invalid filter"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Log database not reachable, or the query took longer than 5 s")))]
pub async fn logs(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path((realm_id, kind_name)): Path<(String, String)>,
    Query(qs): Query<LogQuery>,
) -> ApiResult<Json<LogPage>> {
    let kind = LogKind::parse(&kind_name).ok_or_else(ApiError::not_found)?;
    s.need(if kind == LogKind::Chat {
        "logs.chat"
    } else {
        "logs.view"
    })?;
    let (cfg, pools) = realm(&st, &realm_id)?;
    let filter = LogFilter {
        char_id: qs.char_id,
        account_id: qs.account_id,
        item_id: qs.item_id,
        map: short(qs.map, 11)?,
        user: short(qs.user, 23)?,
        ip: short(qs.ip, 15)?,
        cursor: short(qs.cursor, 20)?,
        limit: qs.limit.unwrap_or(50),
    };
    let page = logs::page(pools.logs(), kind, &filter).await.map_err(|e| {
        let msg = e.to_string();
        if msg.contains("doesn't exist") {
            ApiError::conflict("log_table_missing")
        } else if msg.contains("max_statement_time")
            || msg.contains("maximum statement execution time")
        {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "log_query_slow")
        } else {
            tracing::warn!(realm = %realm_id, "log query failed: {msg}");
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
        }
    })?;
    if kind == LogKind::Chat {
        // Reading other people's messages is visible in the audit log, with what was looked for.
        audit(
            &st,
            &s,
            "admin.chat_log_viewed",
            &filter.char_id.map_or_else(|| "all".to_string(), |c| c.to_string()),
            Some(&realm_id),
            ip,
            json!({ "char_id": filter.char_id, "account_id": filter.account_id, "map": filter.map, "cursor": filter.cursor }),
        )
        .await?;
    }
    let mut missing: Vec<u32> = page
        .rows
        .iter()
        .filter(|r| r.char_name.is_none())
        .filter_map(|r| r.char_id)
        .collect();
    missing.sort_unstable();
    missing.dedup();
    let names = logs::char_names(&pools.read, &missing)
        .await
        .unwrap_or_default();
    let data = game_data(&st, cfg).await;
    let item_name = |id: u32| -> Option<String> {
        let d = data.as_ref()?;
        if kind == LogKind::Mvp {
            d.mobs.get(id).map(|m| m.name.clone())
        } else {
            d.items.get(id).map(|i| i.name.clone())
        }
    };
    Ok(Json(LogPage {
        kind: kind_name,
        next: page.next,
        entries: page
            .rows
            .into_iter()
            .map(|r| LogEntry {
                char_name: r.char_name.or_else(|| {
                    r.char_id.and_then(|c| {
                        names
                            .iter()
                            .find(|(id, _)| *id == c)
                            .map(|(_, n)| n.clone())
                    })
                }),
                item_name: r.item_id.and_then(item_name),
                id: r.id,
                time: r.time,
                char_id: r.char_id,
                account_id: r.account_id,
                map: r.map,
                code: r.code,
                item_id: r.item_id,
                amount: r.amount,
                refine: r.refine,
                cards: r
                    .cards
                    .iter()
                    .map(|&c| LogCard {
                        item_id: c,
                        name: data
                            .as_ref()
                            .and_then(|d| d.items.get(c))
                            .map(|i| i.name.clone()),
                    })
                    .collect(),
                other_id: r.other_id,
                text: r.text,
                ip: r.ip,
                result: r.result,
            })
            .collect(),
    }))
}
