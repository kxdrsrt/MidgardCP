//! Public pages without sign-in: server status, who is online, rankings, castles (docs/05-features.md).
//! Everything is served from memory: the status board (updated by `crate::status`) or the cache
//! (`crate::cache`), so visitors cannot put load on the game database.

use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use midgard_core::GameMode;
use midgard_rathena::jobs;
use midgard_rathena::public::{self as q, CharRanking};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

use super::game_accounts::realm;
use super::{ApiError, ApiResult, Problem};
use crate::app::AppState;
use crate::status::RealmStatus;

const WHO_MAX: u32 = 5000;
const PAGE_DEFAULT: u32 = 50;
const PAGE_MAX: u32 = 100;

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

fn unavailable(realm: &str, e: impl std::fmt::Display) -> ApiError {
    tracing::warn!(realm, "realm query failed: {e}");
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PageQuery {
    /// First entry (0-based).
    offset: Option<u32>,
    /// Entries per page, 1–100 (default 50).
    limit: Option<u32>,
}

fn page<T: Clone>(all: &[T], offset: Option<u32>, limit: Option<u32>) -> Vec<T> {
    let limit = limit.unwrap_or(PAGE_DEFAULT).clamp(1, PAGE_MAX) as usize;
    all.iter()
        .skip(offset.unwrap_or(0) as usize)
        .take(limit)
        .cloned()
        .collect()
}

/// The realm's rAthena settings (from its data directory), cached; `None` without realm data.
pub(super) async fn settings(
    st: &AppState,
    cfg: &midgard_core::RealmConfig,
) -> Option<midgard_yaml::RealmSettings> {
    let dir = cfg.data.as_ref()?.local_dir()?.to_path_buf();
    st.api
        .cache
        .get(
            &format!("settings:{}", cfg.id),
            Duration::from_secs(15 * 60),
            || async move {
                tokio::task::spawn_blocking(move || midgard_yaml::RealmSettings::read(&dir))
                    .await
                    .map_err(|e| e.to_string())
            },
        )
        .await
        .ok()
        .map(|c| *c.value)
}

/// Character ids with a public profile (cached 60 s; a privacy change clears it).
pub(super) async fn public_profiles(st: &AppState, realm_id: &str) -> std::sync::Arc<Vec<u32>> {
    let (pg, realm) = (st.pg.clone(), realm_id.to_string());
    st.api
        .cache
        .get(
            &format!("profiles:{realm_id}"),
            Duration::from_secs(60),
            || async move {
                midgard_store::profiles::public_ids(&pg, &realm)
                    .await
                    .map_err(|e| e.to_string())
            },
        )
        .await
        .map(|c| c.value)
        .unwrap_or_default()
}

pub(super) fn class_name(id: u16) -> String {
    jobs::job_name(id).map_or_else(|| format!("Class {id}"), str::to_string)
}

// ---------- status ----------

/// Status of every realm: servers, players, autotrade vendors, peaks, online since. Checked every 30 s.
#[utoipa::path(get, path = "/status", tag = "public", responses((status = OK, body = Vec<RealmStatus>, description = "Success")))]
pub async fn status(State(st): State<AppState>) -> Json<Vec<RealmStatus>> {
    Json(st.api.status.snapshot())
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct HistoryQuery {
    /// `24h` (5-minute points, default) or `7d` (hourly points).
    range: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct HistoryPoint {
    at: String,
    players: Option<i32>,
    autotraders: Option<i32>,
}

/// Player count over time (highest value per point).
#[utoipa::path(get, path = "/status/{realm}/history", tag = "public",
    params(("realm" = String, Path, description = "Realm id"), HistoryQuery),
    responses((status = OK, body = Vec<HistoryPoint>, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)")))]
pub async fn status_history(
    State(st): State<AppState>,
    Path(realm_id): Path<String>,
    Query(qs): Query<HistoryQuery>,
) -> ApiResult<Json<Vec<HistoryPoint>>> {
    realm(&st, &realm_id)?;
    let (hours, bucket) = match qs.range.as_deref().unwrap_or("24h") {
        "24h" => (24, 5),
        "7d" => (168, 60),
        _ => return Err(ApiError::bad("range_invalid")),
    };
    let pg = st.pg.clone();
    let id = realm_id.clone();
    let points = st
        .api
        .cache
        .get(
            &format!("history:{realm_id}:{hours}"),
            Duration::from_secs(60),
            || async move { midgard_store::status::history(&pg, &id, hours, bucket).await },
        )
        .await?;
    Ok(Json(
        points
            .value
            .iter()
            .map(|p| HistoryPoint {
                at: rfc3339(p.at),
                players: p.players,
                autotraders: p.autotraders,
            })
            .collect(),
    ))
}

// ---------- who is online ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OnlineQuery {
    /// `players` (default), `autotraders` or `all`.
    show: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
}

#[derive(Clone, Serialize, ToSchema)]
pub struct OnlineEntry {
    name: String,
    class: u16,
    class_name: String,
    base_level: u32,
    job_level: u32,
    guild: Option<String>,
    autotrade: bool,
}

#[derive(Serialize, ToSchema)]
pub struct OnlinePage {
    /// Entries matching `show`.
    total: u32,
    players: u32,
    autotraders: u32,
    computed_at: String,
    entries: Vec<OnlineEntry>,
}

/// Who is online (GMs hidden). Autotrade vendors are filtered out unless asked for. Refreshed every 30 s.
#[utoipa::path(get, path = "/realms/{realm}/online", tag = "public",
    params(("realm" = String, Path, description = "Realm id"), OnlineQuery),
    responses((status = OK, body = OnlinePage, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found or turned off"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn online(
    State(st): State<AppState>,
    Path(realm_id): Path<String>,
    Query(qs): Query<OnlineQuery>,
) -> ApiResult<Json<OnlinePage>> {
    if !st.api.config.public.who_is_online {
        return Err(ApiError::not_found());
    }
    let (cfg, pools) = realm(&st, &realm_id)?;
    let show = qs.show.as_deref().unwrap_or("players");
    if !matches!(show, "players" | "autotraders" | "all") {
        return Err(ApiError::bad("show_invalid"));
    }
    let ttl = Duration::from_secs(u64::from(st.api.config.public.status_interval_seconds));
    let read = pools.read.clone();
    let gm = cfg.online_gm_limit();
    let all = st
        .api
        .cache
        .get(&format!("online:{realm_id}"), ttl, || async move {
            q::who_is_online(&read, gm, WHO_MAX).await
        })
        .await
        .map_err(|e| unavailable(&realm_id, e))?;
    let selected: Vec<OnlineEntry> = all
        .value
        .iter()
        .filter(|c| match show {
            "players" => !c.autotrade,
            "autotraders" => c.autotrade,
            _ => true,
        })
        .map(|c| OnlineEntry {
            name: c.name.clone(),
            class: c.class,
            class_name: class_name(c.class),
            base_level: c.base_level,
            job_level: c.job_level,
            guild: c.guild.clone(),
            autotrade: c.autotrade,
        })
        .collect();
    let autotraders = all.value.iter().filter(|c| c.autotrade).count() as u32;
    Ok(Json(OnlinePage {
        total: selected.len() as u32,
        players: all.value.len() as u32 - autotraders,
        autotraders,
        computed_at: rfc3339(all.at),
        entries: page(&selected, qs.offset, qs.limit),
    }))
}

// ---------- rankings ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RankingQuery {
    /// Class id: only this class (mounted and transcendent variants included).
    class: Option<u16>,
    offset: Option<u32>,
    limit: Option<u32>,
}

#[derive(Clone, Serialize, ToSchema)]
pub struct RankedChar {
    rank: u32,
    name: String,
    class: u16,
    class_name: String,
    base_level: u32,
    job_level: u32,
    guild: Option<String>,
    /// Level (base/job), zeny, PvP kills or MVP kills.
    value: i64,
    /// PvP deaths.
    #[serde(skip_serializing_if = "Option::is_none")]
    deaths: Option<i64>,
    /// The owner made the profile public: link to `/c/<realm>/<name>`.
    profile: bool,
}

#[derive(Serialize, ToSchema)]
pub struct CharRankingPage {
    kind: String,
    /// `false` when the server does not log what this ranking needs (MVP: `log_mvpdrop` off or no `mvplog` table).
    available: bool,
    total: u32,
    computed_at: String,
    entries: Vec<RankedChar>,
}

/// Character ranking: `base`, `job`, `zeny`, `pvp` (needs companion/npc/midgardcp_pvp.txt) or `mvp` (needs
/// MVP logging). Top `public.ranking_top`, computed at most every `public.ranking_refresh_minutes`; GMs hidden.
#[utoipa::path(get, path = "/realms/{realm}/rankings/{kind}", tag = "public",
    params(("realm" = String, Path, description = "Realm id"), ("kind" = String, Path, description = "base, job, zeny, pvp or mvp"), RankingQuery),
    responses((status = OK, body = CharRankingPage, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Unknown realm or ranking"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn char_ranking(
    State(st): State<AppState>,
    Path((realm_id, kind)): Path<(String, String)>,
    Query(qs): Query<RankingQuery>,
) -> ApiResult<Json<CharRankingPage>> {
    let (cfg, pools) = realm(&st, &realm_id)?;
    let public = &st.api.config.public;
    let kind = match kind.as_str() {
        "base" | "job" | "pvp" | "mvp" => kind,
        "zeny" if public.zeny_ranking => kind,
        _ => return Err(ApiError::not_found()),
    };
    if let Some(c) = qs.class
        && jobs::job_name(c).is_none()
    {
        return Err(ApiError::bad("class_invalid"));
    }
    let classes = qs.class.map(jobs::same_class).unwrap_or_default();
    // MVP logging is off by default in rAthena: an empty table would look like "nobody killed an MVP".
    let mvp_logged = kind != "mvp" || settings(&st, cfg).await.is_none_or(|s| s.mvp_log);
    // One cache entry per class group, keyed by the group's lowest id.
    let key = format!(
        "rank:{realm_id}:{kind}:{}",
        classes.first().map_or(-1, |&c| i32::from(c))
    );
    let ttl = Duration::from_secs(u64::from(public.ranking_refresh_minutes) * 60);
    let (read, logs) = (pools.read.clone(), pools.logs().clone());
    let (gm, top) = (cfg.gm_group_min, public.ranking_top);
    let (kills, deaths) = (public.pvp_kills_var.clone(), public.pvp_deaths_var.clone());
    let k = kind.clone();
    let cached = st
        .api
        .cache
        .get(&key, ttl, || async move {
            let kind = match k.as_str() {
                "base" => CharRanking::Base,
                "job" => CharRanking::Job,
                "zeny" => CharRanking::Zeny,
                "pvp" => CharRanking::Pvp {
                    kills: &kills,
                    deaths: &deaths,
                },
                _ if !mvp_logged => return Ok(None),
                _ => {
                    let mut rows = q::mvp_ranking(&read, &logs, gm, top.saturating_mul(4)).await?;
                    if let Some(rows) = rows.as_mut()
                        && !classes.is_empty()
                    {
                        rows.retain(|c| classes.contains(&c.class));
                        rows.truncate(top as usize);
                        for (i, c) in rows.iter_mut().enumerate() {
                            c.rank = i as u32 + 1;
                        }
                    } else if let Some(rows) = rows.as_mut() {
                        rows.truncate(top as usize);
                    }
                    return Ok(rows);
                }
            };
            q::char_ranking(&read, kind, gm, &classes, top)
                .await
                .map(Some)
        })
        .await
        .map_err(|e| unavailable(&realm_id, e))?;
    let public_ids = public_profiles(&st, &realm_id).await;
    let all: Vec<RankedChar> = cached
        .value
        .iter()
        .flatten()
        .map(|c| RankedChar {
            profile: public_ids.contains(&c.char_id),
            rank: c.rank,
            name: c.name.clone(),
            class: c.class,
            class_name: class_name(c.class),
            base_level: c.base_level,
            job_level: c.job_level,
            guild: c.guild.clone(),
            value: c.value,
            deaths: c.deaths,
        })
        .collect();
    Ok(Json(CharRankingPage {
        kind,
        available: cached.value.is_some(),
        total: all.len() as u32,
        computed_at: rfc3339(cached.at),
        entries: page(&all, qs.offset, qs.limit),
    }))
}

#[derive(Clone, Serialize, ToSchema)]
pub struct RankedGuild {
    rank: u32,
    guild_id: u32,
    name: String,
    master: String,
    level: u32,
    exp: i64,
    members: u32,
    average_level: u32,
    castles: u32,
    emblem_id: u32,
}

#[derive(Serialize, ToSchema)]
pub struct GuildRankingPage {
    total: u32,
    computed_at: String,
    entries: Vec<RankedGuild>,
}

/// Guild ranking: level, experience, members, castles. Guilds led by GMs are hidden.
#[utoipa::path(get, path = "/realms/{realm}/guilds/ranking", tag = "public",
    params(("realm" = String, Path, description = "Realm id"), PageQuery),
    responses((status = OK, body = GuildRankingPage, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn guild_ranking(
    State(st): State<AppState>,
    Path(realm_id): Path<String>,
    Query(qs): Query<PageQuery>,
) -> ApiResult<Json<GuildRankingPage>> {
    let (cfg, pools) = realm(&st, &realm_id)?;
    let public = &st.api.config.public;
    let ttl = Duration::from_secs(u64::from(public.ranking_refresh_minutes) * 60);
    let read = pools.read.clone();
    let (gm, top) = (cfg.gm_group_min, public.ranking_top);
    let cached = st
        .api
        .cache
        .get(&format!("guilds:{realm_id}"), ttl, || async move {
            q::guild_ranking(&read, gm, top).await
        })
        .await
        .map_err(|e| unavailable(&realm_id, e))?;
    let all: Vec<RankedGuild> = cached
        .value
        .iter()
        .map(|g| RankedGuild {
            rank: g.rank,
            guild_id: g.guild_id,
            name: g.name.clone(),
            master: g.master.clone(),
            level: g.level,
            exp: g.exp,
            members: g.members,
            average_level: g.average_level,
            castles: g.castles,
            emblem_id: g.emblem_id,
        })
        .collect();
    Ok(Json(GuildRankingPage {
        total: all.len() as u32,
        computed_at: rfc3339(cached.at),
        entries: page(&all, qs.offset, qs.limit),
    }))
}

// ---------- castles ----------

#[derive(Serialize, ToSchema)]
pub struct CastleView {
    castle_id: u32,
    /// From the realm's `db/castle_db.yml`; `Castle <id>` without realm data.
    name: String,
    map: Option<String>,
    /// 0 = nobody.
    guild_id: u32,
    guild_name: Option<String>,
    /// For `/media/emblem/<realm>/<guild_id>.webp?v=<emblem_id>`; 0 = no emblem.
    emblem_id: u32,
    /// When MidgardCP saw this owner take the castle (`null` before the first status check).
    since: Option<String>,
    /// `false`: the owner already held it when MidgardCP first looked, so `since` is only a lower bound.
    since_exact: bool,
}

#[derive(Serialize, ToSchema)]
pub struct CastlesPage {
    computed_at: String,
    entries: Vec<CastleView>,
    /// The WoE schedule from Euphy's WoE controller (`$WOE_CONTROL`); `null` when the server uses another
    /// controller (rAthena's `agit_controller.txt` keeps its times in script code).
    woe: Option<WoeView>,
}

#[derive(Serialize, ToSchema)]
pub struct WoeView {
    /// The realm's `timezone` (hours below are in it).
    timezone: String,
    /// A session is running now.
    live: bool,
    /// Next or running first.
    sessions: Vec<WoeSession>,
}

#[derive(Serialize, ToSchema)]
pub struct WoeSession {
    /// 0 = Sunday … 6 = Saturday.
    day: u8,
    start_hour: u8,
    end_hour: u8,
    castle_ids: Vec<u32>,
    /// The running or next window as real times.
    next_start: String,
    next_end: String,
    live: bool,
}

/// Sessions from `$WOE_CONTROL` (cached 60 s; GMs can change them in game).
async fn woe(
    st: &AppState,
    cfg: &midgard_core::RealmConfig,
    read: &sqlx::MySqlPool,
    castles: &[midgard_yaml::Castle],
) -> Option<WoeView> {
    let data = crate::gamedata::game_data(st, cfg).await?;
    let order = data.woe_castles.clone()?;
    let pool = read.clone();
    let values = st
        .api
        .cache
        .get(
            &format!("woe:{}", cfg.id),
            Duration::from_secs(60),
            || async move { q::global_int_array(&pool, "$WOE_CONTROL").await },
        )
        .await
        .map_err(|e| tracing::warn!(realm = %cfg.id, "WoE schedule not read: {e}"))
        .ok()?;
    let tz = crate::woe::zone(cfg.timezone.as_deref());
    let now = jiff::Timestamp::now();
    let ts = |t: jiff::Timestamp| t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut sessions: Vec<(jiff::Timestamp, WoeSession)> =
        midgard_yaml::woe::sessions(&values.value)
            .into_iter()
            .filter_map(|s| {
                let (start, end, live) =
                    crate::woe::next_window(now, &tz, s.day, s.start_hour, s.end_hour)?;
                let castle_ids = order
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i < 64 && s.castles & (1u64 << i) != 0)
                    .filter_map(|(_, map)| castles.iter().find(|c| c.map == *map).map(|c| c.id))
                    .collect();
                Some((
                    start,
                    WoeSession {
                        day: s.day,
                        start_hour: s.start_hour,
                        end_hour: s.end_hour,
                        castle_ids,
                        next_start: ts(start),
                        next_end: ts(end),
                        live,
                    },
                ))
            })
            .collect();
    sessions.sort_by_key(|(start, _)| *start);
    Some(WoeView {
        timezone: cfg.timezone.clone().unwrap_or_else(|| "UTC".into()),
        live: sessions.iter().any(|(_, s)| s.live),
        sessions: sessions.into_iter().map(|(_, s)| s).collect(),
    })
}

/// The realm's castles from `db/castle_db.yml` (cached 15 min); empty without realm data.
async fn castle_names(
    st: &AppState,
    cfg: &midgard_core::RealmConfig,
) -> crate::cache::Cached<Vec<midgard_yaml::Castle>> {
    let dir = cfg
        .data
        .as_ref()
        .and_then(|d| d.local_dir())
        .map(|p| p.to_path_buf());
    let mode = cfg.mode;
    st.api
        .cache
        .get(
            &format!("castle-db:{}", cfg.id),
            Duration::from_secs(15 * 60),
            || async move {
                let Some(dir) = dir else {
                    return Ok(Vec::new());
                };
                tokio::task::spawn_blocking(move || {
                    let mode = mode
                        .or_else(|| midgard_yaml::detect_mode(&dir))
                        .unwrap_or(GameMode::Renewal);
                    midgard_yaml::load_castles(&dir, mode).map_err(|e| e.to_string())
                })
                .await
                .map_err(|e| e.to_string())?
            },
        )
        .await
        .unwrap_or_else(|e: String| {
            tracing::warn!(realm = %cfg.id, "castle_db.yml not read: {e}");
            crate::cache::Cached {
                value: std::sync::Arc::new(Vec::new()),
                at: OffsetDateTime::now_utc(),
            }
        })
}

/// War of Emperium castles and their owners (castles the map server has loaded at least once).
#[utoipa::path(get, path = "/realms/{realm}/castles", tag = "public",
    params(("realm" = String, Path, description = "Realm id")),
    responses((status = OK, body = CastlesPage, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn castles(
    State(st): State<AppState>,
    Path(realm_id): Path<String>,
) -> ApiResult<Json<CastlesPage>> {
    let (cfg, pools) = realm(&st, &realm_id)?;
    let read = pools.read.clone();
    let pg = st.pg.clone();
    let rid = realm_id.clone();
    let since = st
        .api
        .cache
        .get(
            &format!("castle-since:{realm_id}"),
            Duration::from_secs(30),
            || async move { midgard_store::castles::current(&pg, &rid).await },
        )
        .await
        .map(|c| c.value)
        .unwrap_or_default();
    let owners = st
        .api
        .cache
        .get(
            &format!("castles:{realm_id}"),
            Duration::from_secs(60),
            || async move { q::castle_owners(&read).await },
        )
        .await
        .map_err(|e| unavailable(&realm_id, e))?;
    let names = castle_names(&st, cfg).await;
    let woe = woe(&st, cfg, &pools.read, &names.value).await;
    Ok(Json(CastlesPage {
        woe,
        computed_at: rfc3339(owners.at),
        entries: owners
            .value
            .iter()
            .map(|o| {
                let yaml = names.value.iter().find(|c| c.id == o.castle_id);
                CastleView {
                    castle_id: o.castle_id,
                    name: yaml
                        .map_or_else(|| format!("Castle {}", o.castle_id), |c| c.name.clone()),
                    map: yaml.map(|c| c.map.clone()),
                    guild_id: o.guild_id,
                    guild_name: o.guild_name.clone(),
                    emblem_id: o.emblem_id,
                    since: since
                        .iter()
                        .find(|s| {
                            s.castle_id as u32 == o.castle_id && s.guild_id as u32 == o.guild_id
                        })
                        .map(|s| rfc3339(s.at)),
                    since_exact: since.iter().any(|s| {
                        s.castle_id as u32 == o.castle_id
                            && s.guild_id as u32 == o.guild_id
                            && !s.first_seen
                    }),
                }
            })
            .collect(),
    }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CastleHistoryQuery {
    /// Only this castle.
    castle: Option<u32>,
    /// 1–200 (default 50).
    limit: Option<u32>,
}

#[derive(Serialize, ToSchema)]
pub struct CastleChange {
    castle_id: u32,
    name: String,
    /// The new owner; 0 = nobody (the castle was abandoned or its guild disbanded).
    guild_id: u32,
    /// Name at the time of the change.
    guild_name: Option<String>,
    at: String,
}

/// Castle owner changes seen by MidgardCP, newest first (rAthena keeps no history; MidgardCP compares the owners on
/// every status check, so changes back and forth within one interval are not seen).
#[utoipa::path(get, path = "/realms/{realm}/castles/history", tag = "public",
    params(("realm" = String, Path, description = "Realm id"), CastleHistoryQuery),
    responses((status = OK, body = Vec<CastleChange>, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found")))]
pub async fn castle_history(
    State(st): State<AppState>,
    Path(realm_id): Path<String>,
    Query(qs): Query<CastleHistoryQuery>,
) -> ApiResult<Json<Vec<CastleChange>>> {
    let (cfg, _) = realm(&st, &realm_id)?;
    let limit = i64::from(qs.limit.unwrap_or(50).clamp(1, 200));
    let rows =
        midgard_store::castles::history(&st.pg, &realm_id, qs.castle.map(|c| c as i32), limit)
            .await?;
    let names = castle_names(&st, cfg).await;
    Ok(Json(
        rows.into_iter()
            .map(|r| CastleChange {
                castle_id: r.castle_id as u32,
                name: names
                    .value
                    .iter()
                    .find(|c| c.id == r.castle_id as u32)
                    .map_or_else(|| format!("Castle {}", r.castle_id), |c| c.name.clone()),
                guild_id: r.guild_id as u32,
                guild_name: r.guild_name,
                at: rfc3339(r.at),
            })
            .collect(),
    ))
}

#[derive(Serialize, ToSchema)]
pub struct ClassView {
    id: u16,
    name: String,
}

/// Class names for filters (one id per name; rankings include the variants).
#[utoipa::path(get, path = "/classes", tag = "public", responses((status = OK, body = Vec<ClassView>, description = "Success")))]
pub async fn classes() -> Json<Vec<ClassView>> {
    let mut seen = std::collections::HashSet::new();
    Json(
        jobs::JOBS
            .iter()
            .filter(|&&(id, name)| !jobs::is_outfit(id) && seen.insert(name))
            .map(|&(id, name)| ClassView {
                id,
                name: name.to_string(),
            })
            .collect(),
    )
}
