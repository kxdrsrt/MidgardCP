//! `midgardcp mcp`: MCP server for AI assistants (stdio, newline-delimited JSON-RPC 2.0, tools only), the same
//! protocol shape as RustyGRF's and OdinGuard's (`og-mcp`).
//!
//! Every read tool calls the web API's own handler, so validation, caching and results are identical to
//! `/api/v1`. The server is meant for the operator (`docker exec -i <container> midgardcp mcp`): it sees staff data
//! (accounts, audit) without a sign-in, like the CLI. Tools that change game data exist only with `--allow-write`,
//! need `confirm: true`, refuse GM accounts and are written to the audit log (`details.via = "mcp"`).

use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Json;
use axum::extract::{Path, Query, State};
use midgard_core::{Config, GameMode};
use midgard_rathena::RealmPools;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::api::{self, ApiResult, admin, database, market, public};
use crate::app::AppState;

const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    writes: bool,
    /// name, JSON type, description, required
    params: &'static [(&'static str, &'static str, &'static str, bool)],
}

const REALM: (&str, &str, &str, bool) = ("realm", "string", "Realm id (see cp_realms)", true);
const OFFSET: (&str, &str, &str, bool) = ("offset", "integer", "First entry (0-based)", false);
const LIMIT: (&str, &str, &str, bool) = ("limit", "integer", "Entries, 1–100 (default 50)", false);
const CONFIRM: (&str, &str, &str, bool) = (
    "confirm",
    "boolean",
    "Must be true: the tool changes game data",
    true,
);
const REASON: (&str, &str, &str, bool) = (
    "reason",
    "string",
    "Why (3–500 characters, goes to the audit log)",
    true,
);
const ACCOUNT: (&str, &str, &str, bool) = (
    "account_id",
    "integer",
    "Game account id (login.account_id)",
    true,
);

const TOOLS: &[Tool] = &[
    Tool {
        name: "cp_realms",
        title: "List realms",
        description: "Configured realms: id, name, game mode (renewal/pre-renewal), whether the game database answers, and the experience/drop rates from the realm's rAthena configuration (rAthena's unit: 100 = 1x, 100000 = 1000x).",
        writes: false,
        params: &[],
    },
    Tool {
        name: "cp_status",
        title: "Server status",
        description: "Checks every realm now: login/char/map ports, players and autotrade vendors online, 24 h and all-time peak, online since. Looks only (stores no samples).",
        writes: false,
        params: &[],
    },
    Tool {
        name: "cp_online",
        title: "Who is online",
        description: "Characters online in a realm (GMs hidden): name, class, levels, guild. Autotrade vendors are left out unless show is autotraders or all.",
        writes: false,
        params: &[
            REALM,
            (
                "show",
                "string",
                "players (default), autotraders or all",
                false,
            ),
            OFFSET,
            LIMIT,
        ],
    },
    Tool {
        name: "cp_rankings",
        title: "Rankings",
        description: "Character ranking (kind base, job, zeny, pvp, mvp) or guild ranking (kind guilds), as on the website (GMs hidden, cached).",
        writes: false,
        params: &[
            REALM,
            (
                "kind",
                "string",
                "base, job, zeny, pvp, mvp or guilds",
                true,
            ),
            (
                "class",
                "integer",
                "Only this class id (not for guilds)",
                false,
            ),
            OFFSET,
            LIMIT,
        ],
    },
    Tool {
        name: "cp_castles",
        title: "Castle owners",
        description: "War of Emperium castles of a realm, the guild that holds each and since when (since_exact false: held already when MidgardCP first looked), and the WoE schedule (sessions with the next start/end in UTC; null without Euphy's WoE controller).",
        writes: false,
        params: &[REALM],
    },
    Tool {
        name: "cp_castle_history",
        title: "Castle owner changes",
        description: "War of Emperium owner changes seen by MidgardCP (checked every status interval), newest first.",
        writes: false,
        params: &[
            REALM,
            ("castle", "integer", "Only this castle id", false),
            ("limit", "integer", "1–200 (default 50)", false),
        ],
    },
    Tool {
        name: "cp_items",
        title: "Search items",
        description: "Items of a realm by id, name or AegisName (part of it), optionally one rAthena Type (Weapon, Armor, Card, Healing, Usable, Etc, …). Best match first.",
        writes: false,
        params: &[
            REALM,
            ("q", "string", "Id, name or AegisName", false),
            ("type", "string", "rAthena item Type", false),
            OFFSET,
            LIMIT,
        ],
    },
    Tool {
        name: "cp_item",
        title: "Item details",
        description: "One item: prices, weight (in 0.1), slots, equip data, the client's description (with ^RRGGBB colour codes) and every monster that drops it with the chance at the server's rates (1/10000, before player bonuses).",
        writes: false,
        params: &[REALM, ("id", "integer", "Item id", true)],
    },
    Tool {
        name: "cp_monsters",
        title: "Search monsters",
        description: "Monsters of a realm by id, name or AegisName, optionally only MVPs or one race/element/size.",
        writes: false,
        params: &[
            REALM,
            ("q", "string", "Id, name or AegisName", false),
            ("mvp", "boolean", "Only MVPs", false),
            (
                "race",
                "string",
                "Formless, Undead, Brute, Plant, Insect, Fish, Demon, Demihuman, Angel, Dragon",
                false,
            ),
            (
                "element",
                "string",
                "Neutral, Water, Earth, Fire, Wind, Poison, Holy, Dark, Ghost, Undead",
                false,
            ),
            ("size", "string", "Small, Medium, Large", false),
            OFFSET,
            LIMIT,
        ],
    },
    Tool {
        name: "cp_monster",
        title: "Monster details",
        description: "One monster: stats, experience after the server's rates, drops and MVP rewards with chances at the server's rates (1/10000, before player bonuses).",
        writes: false,
        params: &[REALM, ("id", "integer", "Monster id", true)],
    },
    Tool {
        name: "cp_maps",
        title: "Search maps",
        description: "Maps the realm loads, by part of the name; monsters=true for maps with permanent spawns. Each with monster count, kinds and whether an MVP spawns there.",
        writes: false,
        params: &[
            REALM,
            ("q", "string", "Part of the map name", false),
            ("monsters", "boolean", "Only maps with monsters", false),
            OFFSET,
            LIMIT,
        ],
    },
    Tool {
        name: "cp_map",
        title: "Map spawns",
        description: "Permanent monster spawns of one map (from the NPC scripts, like the map server reads them): monster, amount, respawn time in ms plus random variance. cp_monster lists the maps of one monster.",
        writes: false,
        params: &[REALM, ("map", "string", "Map name, e.g. prt_fild08", true)],
    },
    Tool {
        name: "cp_market",
        title: "Vendor search",
        description: "Items in the open vending shops (side sell, cheapest first) or wanted by buying stores (side buy, best price first): item with refine/cards/options, amount, price in zeny, shop title, owner, map and position. Refreshed every 60 s.",
        writes: false,
        params: &[
            REALM,
            ("side", "string", "sell (default) or buy", false),
            ("q", "string", "Item id, name or AegisName", false),
            OFFSET,
            LIMIT,
        ],
    },
    Tool {
        name: "cp_accounts",
        title: "Search web accounts",
        description: "Web (master) accounts by part of the e-mail, display name or a linked game user id (at most 50; empty q = newest). Staff data: e-mail, status, roles, 2FA, linked game accounts.",
        writes: false,
        params: &[("q", "string", "Search text (up to 100 characters)", false)],
    },
    Tool {
        name: "cp_account",
        title: "Web account details",
        description: "One web account with its game accounts in every realm (group, ban state, last login and IP, characters) and its audit trail.",
        writes: false,
        params: &[(
            "id",
            "string",
            "Web account id (UUID from cp_accounts)",
            true,
        )],
    },
    Tool {
        name: "cp_audit",
        title: "Recent staff actions",
        description: "The latest staff actions from the audit log (bans, locks, role changes, setup), newest first.",
        writes: false,
        params: &[("limit", "integer", "Entries, 1–200 (default 50)", false)],
    },
    Tool {
        name: "cp_game_ban",
        title: "Ban a game account",
        description: "Bans a game account for some days or permanently (no days), optionally kicks it now (needs OdinGuard's command queue). GM accounts are refused. Audited.",
        writes: true,
        params: &[
            REALM,
            ACCOUNT,
            REASON,
            (
                "days",
                "integer",
                "1–3650; leave out for a permanent ban",
                false,
            ),
            ("kick", "boolean", "Also kick if online", false),
            CONFIRM,
        ],
    },
    Tool {
        name: "cp_game_unban",
        title: "Lift a game account ban",
        description: "Lifts a temporary or permanent ban of a game account. GM accounts are refused. Audited.",
        writes: true,
        params: &[REALM, ACCOUNT, REASON, CONFIRM],
    },
];

fn schema(t: &Tool) -> Value {
    let props: serde_json::Map<String, Value> = t
        .params
        .iter()
        .map(|(n, ty, d, _)| ((*n).to_string(), json!({"type": ty, "description": d})))
        .collect();
    let required: Vec<&str> = t.params.iter().filter(|p| p.3).map(|p| p.0).collect();
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

fn text(a: &Value, key: &str) -> Result<String, String> {
    a.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("missing argument {key}"))
}

fn uint(a: &Value, key: &str) -> Result<u32, String> {
    a.get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| format!("{key} must be a non-negative integer"))
}

/// Query-string arguments for a handler, from the tool arguments (path arguments are ignored by the handler's
/// query type because it does not know them).
fn query<Q: DeserializeOwned>(a: &Value) -> Result<Query<Q>, String> {
    serde_json::from_value(a.clone())
        .map(Query)
        .map_err(|e| format!("invalid arguments: {e}"))
}

fn out<T: Serialize>(r: ApiResult<Json<T>>) -> Result<Value, String> {
    match r {
        Ok(Json(v)) => serde_json::to_value(v).map_err(|e| e.to_string()),
        Err(e) => Err(e.code().to_string()),
    }
}

/// A game account an MCP write may touch: exists, the realm can be written, not a GM.
async fn writable_target<'a>(
    st: &'a AppState,
    caller: &Caller<'_>,
    realm: &str,
    account_id: u32,
) -> Result<&'a sqlx::MySqlPool, String> {
    let cfg = st
        .api
        .config
        .realm(realm)
        .filter(|r| r.enabled)
        .ok_or("unknown realm")?;
    let pools = st.api.realms.get(realm).ok_or("unknown realm")?;
    let info = midgard_rathena::admin::game_account(&pools.read, account_id)
        .await
        .map_err(|_| "realm_unavailable")?
        .ok_or("game account not found")?;
    if info.group_id >= cfg.gm_group_min {
        return Err("GM accounts cannot be changed over MCP; use the staff pages".into());
    }
    // Like the staff pages: not your own game account, not one of an equal or higher web account.
    if let Some((me, grants)) = caller.actor
        && !grants.has("*")
        && let Some(owner) = midgard_store::staff::owner_of(&st.pg, realm, account_id as i32)
            .await
            .map_err(|_| "database unavailable")?
    {
        let rank = midgard_store::staff::rank(&st.pg, owner)
            .await
            .map_err(|_| "database unavailable")?;
        if owner == me || rank >= grants.rank {
            return Err(
                "this game account belongs to you or to staff of equal or higher rank".into(),
            );
        }
    }
    pools
        .write
        .as_ref()
        .ok_or_else(|| "realm is read-only (no write_url)".into())
}

async fn mcp_audit(
    st: &AppState,
    caller: &Caller<'_>,
    action: &str,
    realm: &str,
    account_id: u32,
    mut details: Value,
) -> Result<(), String> {
    details["via"] = json!("mcp");
    if let Some(key) = caller.api_key {
        details["api_key"] = json!(key);
    }
    midgard_store::accounts::audit(
        &st.pg,
        None,
        action,
        Some(&account_id.to_string()),
        Some(realm),
        None,
        details,
    )
    .await
    .map_err(|e| e.to_string())
}

async fn realms(st: &AppState) -> Value {
    let mut out = Vec::new();
    for cfg in &st.api.config.realms {
        let reachable = match st.api.realms.get(&cfg.id) {
            Some(p) => matches!(
                tokio::time::timeout(std::time::Duration::from_secs(3), p.ping()).await,
                Ok(Ok(()))
            ),
            None => false,
        };
        let dir = cfg
            .data
            .as_ref()
            .and_then(|d| d.local_dir())
            .map(std::path::Path::to_path_buf);
        let mode = cfg
            .mode
            .or_else(|| dir.as_deref().and_then(midgard_yaml::detect_mode));
        let rates = match dir {
            Some(d) => {
                tokio::task::spawn_blocking(move || midgard_yaml::RealmSettings::read(&d).rates)
                    .await
                    .ok()
            }
            None => None,
        };
        out.push(json!({
            "id": cfg.id,
            "name": cfg.name,
            "enabled": cfg.enabled,
            "mode": mode.map(|m| match m { GameMode::Renewal => "renewal", GameMode::PreRenewal => "pre-renewal" }),
            "game_database_reachable": reachable,
            "rates": rates,
        }));
    }
    json!({ "realms": out })
}

async fn call(st: &AppState, caller: &Caller<'_>, name: &str, a: &Value) -> Result<Value, String> {
    let s = || State(st.clone());
    let realm = || text(a, "realm").map(Path);
    match name {
        "cp_realms" => Ok(realms(st).await),
        "cp_status" => {
            crate::status::Monitor::read_only().tick(st).await;
            Ok(json!({ "realms": st.api.status.snapshot() }))
        }
        "cp_online" => out(public::online(s(), realm()?, query(a)?).await),
        "cp_rankings" => {
            let kind = text(a, "kind")?;
            if kind == "guilds" {
                out(public::guild_ranking(s(), realm()?, query(a)?).await)
            } else {
                out(public::char_ranking(s(), Path((text(a, "realm")?, kind)), query(a)?).await)
            }
        }
        "cp_castles" => out(public::castles(s(), realm()?).await),
        "cp_castle_history" => out(public::castle_history(s(), realm()?, query(a)?).await),
        "cp_items" => out(database::items(s(), realm()?, query(a)?).await),
        "cp_item" => out(database::item(s(), Path((text(a, "realm")?, uint(a, "id")?))).await),
        "cp_monsters" => out(database::monsters(s(), realm()?, query(a)?).await),
        "cp_monster" => {
            out(database::monster(s(), Path((text(a, "realm")?, uint(a, "id")?))).await)
        }
        "cp_market" => out(market::market(s(), realm()?, query(a)?).await),
        "cp_maps" => out(database::maps(s(), realm()?, query(a)?).await),
        "cp_map" => out(database::map(s(), Path((text(a, "realm")?, text(a, "map")?))).await),
        "cp_accounts" => {
            let q = a.get("q").and_then(Value::as_str).unwrap_or("");
            if q.chars().count() > 100 {
                return Err("query_too_long".into());
            }
            let rows = midgard_store::staff::search(&st.pg, q, 50, None, None)
                .await
                .map_err(|e| e.to_string())?;
            let rows: Vec<admin::AccountSummary> = rows.into_iter().map(Into::into).collect();
            serde_json::to_value(rows).map_err(|e| e.to_string())
        }
        "cp_account" => {
            let id = text(a, "id")?.parse().map_err(|_| "id must be a UUID")?;
            let d = admin::account_detail(st, id)
                .await
                .map_err(|e| e.code().to_string())?;
            serde_json::to_value(d).map_err(|e| e.to_string())
        }
        "cp_audit" => {
            let limit = a
                .get("limit")
                .and_then(Value::as_i64)
                .unwrap_or(50)
                .clamp(1, 200);
            let rows = midgard_store::staff::recent_staff_actions(&st.pg, limit)
                .await
                .map_err(|e| e.to_string())?;
            let rows: Vec<admin::AuditView> = rows.into_iter().map(Into::into).collect();
            serde_json::to_value(rows).map_err(|e| e.to_string())
        }
        "cp_game_ban" | "cp_game_unban" => {
            if a.get("confirm").and_then(Value::as_bool) != Some(true) {
                return Err("confirm must be true".into());
            }
            let realm = text(a, "realm")?;
            let account_id = uint(a, "account_id")?;
            let why = admin::reason(&text(a, "reason")?).map_err(|e| e.code().to_string())?;
            let days = match a.get("days") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_u64()
                        .filter(|d| (1..=3650).contains(d))
                        .ok_or("days must be 1–3650")?,
                ),
            };
            let w = writable_target(st, caller, &realm, account_id).await?;
            let unavailable = |_| "realm_unavailable".to_string();
            if name == "cp_game_unban" {
                midgard_rathena::admin::unban(w, account_id)
                    .await
                    .map_err(unavailable)?;
                mcp_audit(
                    st,
                    caller,
                    "admin.game_unbanned",
                    &realm,
                    account_id,
                    json!({ "reason": why }),
                )
                .await?;
                return Ok(json!({ "unbanned": true }));
            }
            let until =
                days.map(|d| OffsetDateTime::now_utc().unix_timestamp() + d as i64 * 86_400);
            midgard_rathena::admin::ban(w, account_id, until)
                .await
                .map_err(unavailable)?;
            let kick = a.get("kick").and_then(Value::as_bool).unwrap_or(false);
            let kicked = kick
                && midgard_rathena::admin::kick(w, account_id, &why, "MidgardCP MCP")
                    .await
                    .is_ok();
            mcp_audit(
                st,
                caller,
                "admin.game_banned",
                &realm,
                account_id,
                json!({ "reason": why, "days": days, "kicked": kicked }),
            )
            .await?;
            Ok(json!({ "banned": true, "days": days, "kicked": kicked }))
        }
        _ => Err(format!("unknown tool {name}")),
    }
}

fn reply(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i64, m: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": m}})
}

fn tool_result(id: &Value, r: Result<Value, String>) -> Value {
    match r {
        Ok(v) => reply(
            id,
            json!({"content": [{"type": "text", "text": v.to_string()}], "structuredContent": v, "isError": false}),
        ),
        Err(m) => reply(
            id,
            json!({"content": [{"type": "text", "text": m}], "isError": true}),
        ),
    }
}

/// Who asks: the operator on stdio (`--allow-write`), or a tool with an API key over HTTP (`mcp:write`).
pub struct Caller<'a> {
    pub allow_write: bool,
    /// Over HTTP: the key's creator and their roles; writes then follow the staff rank rules. `None` on stdio (the
    /// operator at the server).
    pub actor: Option<(uuid::Uuid, &'a midgard_store::roles::Grants)>,
    /// The key's prefix, written to the audit log of every write.
    pub api_key: Option<&'a str>,
}

/// One JSON-RPC message from stdio; `None` for notifications (no `id`).
pub async fn handle(st: &AppState, msg: &Value, allow_write: bool) -> Option<Value> {
    handle_as(
        st,
        msg,
        &Caller {
            allow_write,
            actor: None,
            api_key: None,
        },
    )
    .await
}

/// One JSON-RPC message; `None` for notifications (no `id`).
pub async fn handle_as(st: &AppState, msg: &Value, caller: &Caller<'_>) -> Option<Value> {
    let allow_write = caller.allow_write;
    let method = msg.get("method")?.as_str()?;
    let id = msg.get("id")?;
    let params = msg.get("params").unwrap_or(&Value::Null);
    Some(match method {
        "initialize" => {
            let wanted = params.get("protocolVersion").and_then(Value::as_str);
            let v = PROTOCOL_VERSIONS
                .iter()
                .find(|v| Some(**v) == wanted)
                .unwrap_or(&PROTOCOL_VERSIONS[0]);
            reply(
                id,
                json!({
                    "protocolVersion": v,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "midgardcp", "title": "MidgardCP", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": "MidgardCP is the control panel of rAthena Ragnarok Online servers. Start with cp_realms (realm ids, mode, rates) and cp_status. Game data: cp_items/cp_item, cp_monsters/cp_monster (drop chances in 1/10000 at the server's rates, spawn maps), cp_maps/cp_map (spawns per map). Players: cp_online, cp_rankings, cp_castles, cp_market (vendor search). Staff: cp_accounts, cp_account, cp_audit. Writing tools (cp_game_ban, cp_game_unban) exist only with --allow-write (stdio) or an API key with the mcp:write scope (HTTP) and need confirm: true.",
                }),
            )
        }
        "ping" => reply(id, json!({})),
        "tools/list" => {
            let tools: Vec<Value> = TOOLS
                .iter()
                .filter(|t| allow_write || !t.writes)
                .map(|t| {
                    json!({"name": t.name, "title": t.title, "description": t.description, "inputSchema": schema(t),
                    "annotations": {"readOnlyHint": !t.writes, "destructiveHint": t.writes, "idempotentHint": !t.writes, "openWorldHint": false}})
                })
                .collect();
            reply(id, json!({"tools": tools}))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let Some(t) = TOOLS
                .iter()
                .find(|t| t.name == name && (allow_write || !t.writes))
            else {
                return Some(error(id, -32602, &format!("unknown tool '{name}'")));
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !args.is_object() {
                return Some(tool_result(id, Err("arguments must be an object".into())));
            }
            if let Some((n, ..)) = t
                .params
                .iter()
                .find(|(n, _, _, r)| *r && args.get(n).is_none())
            {
                return Some(tool_result(id, Err(format!("missing argument {n}"))));
            }
            tool_result(id, call(st, caller, name, &args).await)
        }
        other => error(id, -32601, &format!("method '{other}' is not supported")),
    })
}

pub const HTTP_PATH: &str = "/mcp";

/// `POST /mcp`: the same tools over MCP's Streamable HTTP transport (spec 2025-06-18), without sessions or SSE: one
/// JSON-RPC message per request, a request is answered with one JSON object, notifications and responses with 202.
/// Needs an API key with `mcp:read`; the writing tools also `mcp:write`. A browser `Origin` from elsewhere is refused
/// (DNS rebinding), as is an unknown `MCP-Protocol-Version`.
pub async fn http(
    axum::extract::State(st): axum::extract::State<AppState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::http::{StatusCode, header};
    use axum::response::IntoResponse;
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && st.api.config.server.public_url.is_some()
        && !api::same_origin(origin, st.api.public_url())
    {
        return api::ApiError::forbidden("bad_origin").into_response();
    }
    if let Some(v) = headers.get("mcp-protocol-version")
        && !v.to_str().is_ok_and(|v| PROTOCOL_VERSIONS.contains(&v))
    {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(error(
                &Value::Null,
                -32600,
                "unsupported MCP-Protocol-Version",
            )),
        )
            .into_response();
    }
    let key = match api::api_keys::authenticate(&st, &headers).await {
        Ok(k) => k,
        Err(e) => {
            let mut res = e.into_response();
            if res.status() == StatusCode::UNAUTHORIZED {
                // RFC 6750: a key that was sent but is not good says so, a missing one only names the scheme.
                let challenge = if headers.contains_key(header::AUTHORIZATION) {
                    "Bearer realm=\"midgardcp\", error=\"invalid_token\""
                } else {
                    "Bearer realm=\"midgardcp\""
                };
                res.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    axum::http::HeaderValue::from_static(challenge),
                );
            }
            return res;
        }
    };
    if !key.has("mcp:read") {
        return api::ApiError::forbidden("scope_missing").into_response();
    }
    let msg = match serde_json::from_slice::<Value>(&body) {
        Ok(m) if m.is_object() => m,
        Ok(_) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(error(
                    &Value::Null,
                    -32600,
                    "one JSON-RPC message per request",
                )),
            )
                .into_response();
        }
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(error(&Value::Null, -32700, &e.to_string())),
            )
                .into_response();
        }
    };
    let caller = Caller {
        allow_write: key.has("mcp:write"),
        actor: Some((key.creator, &key.grants)),
        api_key: Some(&key.key.prefix),
    };
    match handle_as(&st, &msg, &caller).await {
        Some(r) => axum::Json(r).into_response(),
        // A notification or a response from the client.
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// `GET`/`DELETE /mcp`: no server-sent events and no sessions here.
pub async fn http_other() -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        axum::http::StatusCode::METHOD_NOT_ALLOWED,
        [(axum::http::header::ALLOW, "POST")],
    )
        .into_response()
}

/// Connects like `serve` (no migrations, no HTTP, no background jobs) and answers on stdin/stdout until EOF.
pub async fn run(config: Config, allow_write: bool) -> Result<ExitCode> {
    let key = config.security.secret_key()?;
    let mailer = crate::mail::Mailer::from_config(
        &config.mail,
        config.server.public_url.as_deref().unwrap_or_default(),
    )
    .context("mail")?;
    let pg = midgard_store::connect_lazy(&config.database).context("database")?;
    let mut pools = Vec::new();
    for r in config.realms.iter().filter(|r| r.enabled) {
        pools.push(RealmPools::connect_lazy(r)?);
    }
    let api = Arc::new(api::ApiShared::new(config, key, mailer, &pools));
    let st = AppState {
        pg,
        realms: Arc::new(pools),
        api,
    };
    tracing::info!(allow_write, "MCP server on stdio");

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let r = match serde_json::from_str::<Value>(&line) {
            Ok(m) => handle(&st, &m, allow_write).await,
            Err(e) => Some(error(&Value::Null, -32700, &e.to_string())),
        };
        if let Some(r) = r {
            stdout.write_all(format!("{r}\n").as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
