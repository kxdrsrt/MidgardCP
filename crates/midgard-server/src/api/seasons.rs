//! Season rankings (module `seasons`, docs/05-features.md): a ranking of one realm over a time window. A job
//! (every minute) starts due seasons (PvP: takes the kill counts as baseline), freezes the ranking at the end and pays
//! each rewarded rank to the web account linked to the character's game account – into the web inbox (items) or the
//! ledger (points), exactly once. Winners whose game account is not linked yet are paid once it is (for 30 days).
//! Ties share a rank (1, 2, 2, 4) and both get its reward. GMs never take part. Staff need `site.manage`.

use std::collections::HashMap;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use midgard_rathena::public::{self as q, SeasonChar};
use midgard_store::reward::Reward;
use midgard_store::season::{self, NewSeason, ResultRow, RewardRange, Season};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::types::Json as SqlJson;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

use super::admin::{Staff, audit};
use super::attendance::{RewardBody, RewardView, checked_reward, reward_view};
use super::features;
use super::public::{class_name, public_profiles};
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
/// Lines shown (and frozen) at least; more when rewards go further down.
const SHOWN: u32 = 100;
const MAX_RANK: u32 = 1000;
const MAX_RANGES: usize = 20;
const MAX_DAYS: i64 = 366;
/// Unlinked winners can still collect for this long after the end.
const PAY_DAYS: i32 = 30;
pub const METRICS: &[&str] = &["base", "mvp", "pvp"];

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

// ---------- ranking ----------

/// One line of a season ranking before it is frozen.
#[derive(Debug, Clone)]
struct Line {
    rank: u32,
    ch: SeasonChar,
    value: i64,
}

/// Sorted lines (best first) get competition ranks; lines past `limit` are dropped unless tied with it.
fn ranked(mut lines: Vec<(SeasonChar, i64, i64)>, limit: u32) -> Vec<Line> {
    lines.sort_by(|a, b| {
        (b.1, b.2)
            .cmp(&(a.1, a.2))
            .then(a.0.char_id.cmp(&b.0.char_id))
    });
    let mut out: Vec<Line> = Vec::with_capacity(lines.len().min(limit as usize));
    let mut prev: Option<(i64, i64)> = None;
    for (i, (ch, value, tie)) in lines.into_iter().enumerate() {
        let rank = match (prev, out.last()) {
            (Some(p), Some(last)) if p == (value, tie) => last.rank,
            _ => i as u32 + 1,
        };
        if rank > limit {
            break;
        }
        prev = Some((value, tie));
        out.push(Line { rank, ch, value });
    }
    out
}

/// Characters by score (char id, score), best first; GMs left out.
async fn lines_for(
    read: &sqlx::MySqlPool,
    gm: i32,
    mut scores: Vec<(u32, i64)>,
    limit: u32,
) -> Result<Vec<Line>, sqlx::Error> {
    scores.retain(|(_, v)| *v > 0);
    scores.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    // More than needed: GMs are dropped afterwards, and ties at the cut must be complete.
    let cut = scores
        .get((limit as usize).saturating_mul(2).saturating_add(50))
        .map(|(_, v)| *v);
    if let Some(cut) = cut {
        scores.retain(|(_, v)| *v >= cut);
    }
    let ids: Vec<u32> = scores.iter().map(|(c, _)| *c).collect();
    let by_id: HashMap<u32, i64> = scores.into_iter().collect();
    let chars = q::season_chars(read, gm, &ids).await?;
    let lines = chars
        .into_iter()
        .filter_map(|c| by_id.get(&c.char_id).map(|v| (*v, c)))
        .map(|(v, c)| (c, v, 0))
        .collect();
    Ok(ranked(lines, limit))
}

/// The season's ranking now (top `limit`, ties included). `None`: the server does not log what the metric needs.
async fn standings(st: &AppState, s: &Season, limit: u32) -> Result<Option<Vec<Line>>, String> {
    let cfg = st
        .api
        .config
        .realm(&s.realm_id)
        .ok_or("realm not configured")?;
    let pools = st
        .api
        .realms
        .get(&s.realm_id)
        .ok_or("realm not configured")?;
    let gm = cfg.gm_group_min;
    let err = |e: sqlx::Error| e.to_string();
    match s.metric.as_str() {
        "base" => {
            let chars = q::season_by_level(&pools.read, gm, limit.saturating_add(50))
                .await
                .map_err(err)?;
            let lines = chars
                .into_iter()
                .map(|c| {
                    let (lv, exp) = (i64::from(c.base_level), c.base_exp);
                    (c, lv, exp)
                })
                .collect();
            Ok(Some(ranked(lines, limit)))
        }
        "mvp" => {
            let until = s.ends_at.min(OffsetDateTime::now_utc());
            let Some(kills) = q::mvp_kills_between(
                pools.logs(),
                s.starts_at.unix_timestamp(),
                until.unix_timestamp(),
            )
            .await
            .map_err(err)?
            else {
                return Ok(None);
            };
            lines_for(&pools.read, gm, kills, limit)
                .await
                .map(Some)
                .map_err(err)
        }
        "pvp" => {
            let now = q::char_var_values(&pools.read, &st.api.config.public.pvp_kills_var)
                .await
                .map_err(err)?;
            let base = season::baseline(&st.pg, s.id)
                .await
                .map_err(|e| e.to_string())?;
            let gained = now
                .into_iter()
                .map(|(c, v)| (c, v - base.get(&c).copied().unwrap_or(0)))
                .collect();
            lines_for(&pools.read, gm, gained, limit)
                .await
                .map(Some)
                .map_err(err)
        }
        _ => Err("unknown metric".into()),
    }
}

fn shown(s: &Season) -> u32 {
    s.last_paid_rank().clamp(SHOWN, MAX_RANK)
}

// ---------- job ----------

/// Starts, finishes and pays seasons every minute while the module is on.
pub fn spawn_jobs(st: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            if features::effective(&st).await.is_ok_and(|f| f.seasons) {
                run_once(&st).await;
            }
        }
    });
}

/// One pass of the job. Every step is conditional, so a second server or pass does nothing twice.
pub(crate) async fn run_once(st: &AppState) {
    if let Ok(due) = season::due_to_start(&st.pg).await {
        for s in due {
            if let Err(e) = start_one(st, &s).await {
                tracing::warn!(season = s.id, "season start postponed: {e}");
            }
        }
    }
    if let Ok(due) = season::due_to_finish(&st.pg).await {
        for s in due {
            if let Err(e) = finish_one(st, &s).await {
                tracing::warn!(season = s.id, "season end postponed: {e}");
            }
        }
    }
    pay_due(st).await;
}

async fn start_one(st: &AppState, s: &Season) -> Result<(), String> {
    let baseline = if s.metric == "pvp" {
        let pools = st
            .api
            .realms
            .get(&s.realm_id)
            .ok_or("realm not configured")?;
        q::char_var_values(&pools.read, &st.api.config.public.pvp_kills_var)
            .await
            .map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    if season::start(&st.pg, s.id, &baseline)
        .await
        .map_err(|e| e.to_string())?
    {
        tracing::info!(season = s.id, name = %s.name, "season started");
    }
    Ok(())
}

/// Freezes the ranking now. A realm that cannot be read postpones the end (the next pass tries again).
async fn finish_one(st: &AppState, s: &Season) -> Result<(), String> {
    let lines = match standings(st, s, shown(s)).await? {
        Some(lines) => lines,
        None => {
            tracing::warn!(
                season = s.id,
                "the realm does not log MVPs (log_mvpdrop); the season ends without results"
            );
            Vec::new()
        }
    };
    let results: Vec<ResultRow> = lines
        .into_iter()
        .map(|l| ResultRow {
            char_id: l.ch.char_id as i32,
            rank: l.rank as i32,
            name: l.ch.name,
            class: i32::from(l.ch.class),
            base_level: l.ch.base_level as i32,
            job_level: l.ch.job_level as i32,
            guild: l.ch.guild,
            value: l.value,
            game_account_id: l.ch.account_id as i32,
            reward: s.reward_for(l.rank).cloned().map(SqlJson),
            account_id: None,
            paid_at: None,
        })
        .collect();
    if season::finish(&st.pg, s.id, &results)
        .await
        .map_err(|e| e.to_string())?
    {
        tracing::info!(season = s.id, name = %s.name, results = results.len(), "season finished");
        st.api.cache.forget(&format!("season:{}", s.id));
    }
    pay_due(st).await;
    Ok(())
}

async fn pay_due(st: &AppState) {
    let Ok(due) = season::unpaid(&st.pg, PAY_DAYS).await else {
        return;
    };
    for u in due {
        let Some(account) = u.account_id else {
            continue;
        };
        if let Err(e) = season::pay(&st.pg, u.season_id, u.char_id, account).await {
            tracing::warn!(
                season = u.season_id,
                char_id = u.char_id,
                "season reward not paid yet: {e}"
            );
        }
    }
}

// ---------- views ----------

#[derive(Serialize, ToSchema)]
pub struct RewardRangeView {
    from: u32,
    to: u32,
    reward: RewardView,
}

#[derive(Serialize, ToSchema)]
pub struct SeasonView {
    id: i64,
    realm: String,
    realm_name: String,
    name: String,
    /// `base` (highest base level at the end), `mvp` (MVP kills in the season), `pvp` (PvP kills in the season).
    metric: String,
    /// `scheduled`, `running`, `finished` or `cancelled`.
    state: String,
    starts_at: String,
    ends_at: String,
    finished_at: Option<String>,
    rewards: Vec<RewardRangeView>,
}

async fn season_view(st: &AppState, s: &Season) -> SeasonView {
    let mut rewards = Vec::with_capacity(s.rewards.len());
    for r in s.rewards.iter() {
        rewards.push(RewardRangeView {
            from: r.from,
            to: r.to,
            reward: reward_view(st, &r.reward).await,
        });
    }
    SeasonView {
        id: s.id,
        realm_name: st
            .api
            .config
            .realm(&s.realm_id)
            .map_or_else(|| s.realm_id.clone(), |r| r.name.clone()),
        realm: s.realm_id.clone(),
        name: s.name.clone(),
        metric: s.metric.clone(),
        state: s.state.clone(),
        starts_at: rfc3339(s.starts_at),
        ends_at: rfc3339(s.ends_at),
        finished_at: s.finished_at.map(rfc3339),
        rewards,
    }
}

#[derive(Serialize, ToSchema)]
pub struct StandingView {
    rank: u32,
    name: String,
    class: u16,
    class_name: String,
    base_level: u32,
    job_level: u32,
    guild: Option<String>,
    /// Base level, MVP kills or PvP kills (see the season's `metric`).
    value: i64,
    /// What this rank gets.
    reward: Option<RewardView>,
    /// The owner made the profile public: link to `/c/<realm>/<name>`.
    profile: bool,
}

#[derive(Serialize, ToSchema)]
pub struct SeasonDetail {
    season: SeasonView,
    /// `false` when the server does not log what the metric needs (MVP: `log_mvpdrop` off).
    available: bool,
    /// When the shown ranking was computed (running: refreshed every few minutes; finished: the end).
    computed_at: Option<String>,
    standings: Vec<StandingView>,
}

// ---------- public ----------

/// Seasons that are coming, running or finished (newest first; module `seasons`).
#[utoipa::path(get, path = "/seasons", tag = "public", operation_id = "seasons",
    responses((status = OK, body = Vec<SeasonView>, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off")))]
pub async fn list(State(st): State<AppState>) -> ApiResult<Json<Vec<SeasonView>>> {
    features::need(&st, |f| f.seasons).await?;
    let mut out = Vec::new();
    for s in season::list(&st.pg, 50).await? {
        if s.state != "cancelled" && st.api.config.realm(&s.realm_id).is_some_and(|r| r.enabled) {
            out.push(season_view(&st, &s).await);
        }
    }
    Ok(Json(out))
}

/// One season with its ranking: live while it runs (refreshed like the rankings), frozen once it is over.
#[utoipa::path(get, path = "/seasons/{id}", tag = "public", operation_id = "season",
    params(("id" = i64, Path, description = "Season id")),
    responses((status = OK, body = SeasonDetail, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown season or module off"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn detail(
    State(st): State<AppState>,
    Path(id): Path<i64>,
) -> ApiResult<Json<SeasonDetail>> {
    features::need(&st, |f| f.seasons).await?;
    let s = season::get(&st.pg, id)
        .await?
        .filter(|s| s.state != "cancelled")
        .ok_or_else(ApiError::not_found)?;
    let profiles = public_profiles(&st, &s.realm_id).await;
    let (available, computed_at, standings) = match s.state.as_str() {
        "running" => {
            let ttl =
                Duration::from_secs(u64::from(st.api.config.public.ranking_refresh_minutes) * 60);
            let (st2, s2) = (st.clone(), s.clone());
            let cached = st
                .api
                .cache
                .get(&format!("season:{id}"), ttl, || async move {
                    standings(&st2, &s2, SHOWN).await
                })
                .await
                .map_err(|e| {
                    tracing::warn!(season = id, "season ranking failed: {e}");
                    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
                })?;
            let mut lines = Vec::new();
            for l in cached.value.iter().flatten() {
                lines.push(StandingView {
                    rank: l.rank,
                    name: l.ch.name.clone(),
                    class: l.ch.class,
                    class_name: class_name(l.ch.class),
                    base_level: l.ch.base_level,
                    job_level: l.ch.job_level,
                    guild: l.ch.guild.clone(),
                    value: l.value,
                    reward: match s.reward_for(l.rank) {
                        Some(r) => Some(reward_view(&st, r).await),
                        None => None,
                    },
                    profile: profiles.contains(&l.ch.char_id),
                });
            }
            (cached.value.is_some(), Some(rfc3339(cached.at)), lines)
        }
        "finished" => {
            let mut lines = Vec::new();
            for r in season::results(&st.pg, id).await? {
                lines.push(StandingView {
                    rank: r.rank as u32,
                    name: r.name,
                    class: r.class as u16,
                    class_name: class_name(r.class as u16),
                    base_level: r.base_level as u32,
                    job_level: r.job_level as u32,
                    guild: r.guild,
                    value: r.value,
                    reward: match &r.reward {
                        Some(rw) => Some(reward_view(&st, rw).await),
                        None => None,
                    },
                    profile: profiles.contains(&(r.char_id as u32)),
                });
            }
            (true, s.finished_at.map(rfc3339), lines)
        }
        _ => (true, None, Vec::new()),
    };
    Ok(Json(SeasonDetail {
        season: season_view(&st, &s).await,
        available,
        computed_at,
        standings,
    }))
}

// ---------- staff ----------

#[derive(Debug, Deserialize, ToSchema)]
pub struct RewardRangeBody {
    from: u32,
    to: u32,
    reward: RewardBody,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SeasonBody {
    realm: String,
    /// 1–60 characters.
    name: String,
    /// `base`, `mvp` or `pvp`.
    metric: String,
    /// RFC 3339.
    starts_at: String,
    /// RFC 3339; after `starts_at`, in the future, at most 366 days after the start.
    ends_at: String,
    /// Up to 20 rank ranges (1–1000), not overlapping.
    #[serde(default)]
    rewards: Vec<RewardRangeBody>,
}

struct Checked {
    realm: String,
    name: String,
    metric: String,
    starts_at: OffsetDateTime,
    ends_at: OffsetDateTime,
    rewards: Vec<RewardRange>,
}

async fn check(st: &AppState, b: &SeasonBody) -> ApiResult<Checked> {
    let cfg = st
        .api
        .config
        .realm(&b.realm)
        .filter(|r| r.enabled)
        .ok_or_else(|| ApiError::bad("realm_unknown"))?;
    let name = b.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(ApiError::bad("season_name_invalid"));
    }
    if !METRICS.contains(&b.metric.as_str()) {
        return Err(ApiError::bad("season_metric_unknown"));
    }
    if b.metric == "mvp"
        && super::public::settings(st, cfg)
            .await
            .is_some_and(|s| !s.mvp_log)
    {
        return Err(ApiError::bad("mvp_log_off"));
    }
    let parse = |t: &str| {
        OffsetDateTime::parse(t.trim(), &Rfc3339).map_err(|_| ApiError::bad("season_times_invalid"))
    };
    let (starts_at, ends_at) = (parse(&b.starts_at)?, parse(&b.ends_at)?);
    if ends_at <= starts_at
        || ends_at <= OffsetDateTime::now_utc()
        || (ends_at - starts_at).whole_days() > MAX_DAYS
    {
        return Err(ApiError::bad("season_times_invalid"));
    }
    if b.rewards.len() > MAX_RANGES {
        return Err(ApiError::bad("season_rewards_invalid"));
    }
    let mut rewards: Vec<RewardRange> = Vec::with_capacity(b.rewards.len());
    for r in &b.rewards {
        if r.from < 1 || r.to < r.from || r.to > MAX_RANK {
            return Err(ApiError::bad("season_rewards_invalid"));
        }
        if rewards.iter().any(|o| r.from <= o.to && o.from <= r.to) {
            return Err(ApiError::bad("season_rewards_invalid"));
        }
        let reward: Reward = checked_reward(st, &r.reward).await?;
        rewards.push(RewardRange {
            from: r.from,
            to: r.to,
            reward,
        });
    }
    rewards.sort_by_key(|r| r.from);
    Ok(Checked {
        realm: cfg.id.clone(),
        name: name.to_owned(),
        metric: b.metric.clone(),
        starts_at,
        ends_at,
        rewards,
    })
}

#[derive(Serialize, ToSchema)]
pub struct ResultAdminView {
    rank: u32,
    name: String,
    class_name: String,
    value: i64,
    game_account_id: i32,
    reward: Option<RewardView>,
    /// `paid`, `waiting` (game account not linked to a web account yet; paid when it is, for 30 days) or `none`.
    payout: String,
    paid_at: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct SeasonAdminView {
    season: SeasonView,
    /// Finished seasons: the frozen ranking with the payout of each line.
    results: Vec<ResultAdminView>,
}

async fn admin_view(st: &AppState, s: &Season) -> ApiResult<SeasonAdminView> {
    let mut results = Vec::new();
    if s.state == "finished" {
        for r in season::results(&st.pg, s.id).await? {
            results.push(ResultAdminView {
                rank: r.rank as u32,
                class_name: class_name(r.class as u16),
                name: r.name,
                value: r.value,
                game_account_id: r.game_account_id,
                payout: match (&r.reward, r.paid_at) {
                    (None, _) => "none",
                    (Some(_), Some(_)) => "paid",
                    (Some(_), None) => "waiting",
                }
                .into(),
                reward: match &r.reward {
                    Some(rw) => Some(reward_view(st, rw).await),
                    None => None,
                },
                paid_at: r.paid_at.map(rfc3339),
            });
        }
    }
    Ok(SeasonAdminView {
        season: season_view(st, s).await,
        results,
    })
}

/// Every season, newest first (permission `site.manage`; works while the module is off).
#[utoipa::path(get, path = "/admin/seasons", tag = "admin", operation_id = "seasons_admin",
    responses((status = OK, body = Vec<SeasonView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn admin_list(State(st): State<AppState>, s: Staff) -> ApiResult<Json<Vec<SeasonView>>> {
    s.need("site.manage")?;
    let mut out = Vec::new();
    for season in season::list(&st.pg, 200).await? {
        out.push(season_view(&st, &season).await);
    }
    Ok(Json(out))
}

/// One season with its payouts (permission `site.manage`).
#[utoipa::path(get, path = "/admin/seasons/{id}", tag = "admin", operation_id = "season_admin",
    params(("id" = i64, Path, description = "Season id")),
    responses((status = OK, body = SeasonAdminView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown season")))]
pub async fn admin_get(
    State(st): State<AppState>,
    s: Staff,
    Path(id): Path<i64>,
) -> ApiResult<Json<SeasonAdminView>> {
    s.need("site.manage")?;
    let season = season::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(admin_view(&st, &season).await?))
}

const SAVE_ERRORS: &str = "`realm_unknown`, `season_name_invalid`, `season_metric_unknown`, `mvp_log_off` (the realm does not log MVPs), `season_times_invalid`, `season_rewards_invalid` (overlapping or outside 1–1000), `reward_invalid`, `amount_invalid`, `currency_unknown`, `no_item_delivery`, `item_unknown`, `item_not_stackable`";

/// Plans a season (permission `site.manage`).
#[utoipa::path(post, path = "/admin/seasons", tag = "admin", operation_id = "season_create",
    request_body = SeasonBody,
    responses((status = CREATED, body = SeasonAdminView, description = "Created"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = SAVE_ERRORS)))]
pub async fn create(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(b): Json<SeasonBody>,
) -> ApiResult<(StatusCode, Json<SeasonAdminView>)> {
    s.need("site.manage")?;
    let c = check(&st, &b).await?;
    let created = season::create(
        &st.pg,
        &NewSeason {
            realm_id: &c.realm,
            name: &c.name,
            metric: &c.metric,
            starts_at: c.starts_at,
            ends_at: c.ends_at,
            rewards: &c.rewards,
        },
        s.auth.account.id,
    )
    .await?;
    audit(
        &st,
        &s,
        "season.created",
        &created.id.to_string(),
        Some(&c.realm),
        ip,
        json!({ "name": c.name, "metric": c.metric, "rewards": c.rewards }),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(admin_view(&st, &created).await?)))
}

/// Changes a season that has not started (permission `site.manage`).
#[utoipa::path(put, path = "/admin/seasons/{id}", tag = "admin", operation_id = "season_update",
    params(("id" = i64, Path, description = "Season id")), request_body = SeasonBody,
    responses((status = OK, body = SeasonAdminView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown season"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`season_started`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = SAVE_ERRORS)))]
pub async fn update(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<i64>,
    Json(b): Json<SeasonBody>,
) -> ApiResult<Json<SeasonAdminView>> {
    s.need("site.manage")?;
    season::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let c = check(&st, &b).await?;
    let saved = season::update(
        &st.pg,
        id,
        &NewSeason {
            realm_id: &c.realm,
            name: &c.name,
            metric: &c.metric,
            starts_at: c.starts_at,
            ends_at: c.ends_at,
            rewards: &c.rewards,
        },
    )
    .await?
    .ok_or_else(|| ApiError::conflict("season_started"))?;
    audit(
        &st,
        &s,
        "season.updated",
        &id.to_string(),
        Some(&c.realm),
        ip,
        json!({ "name": c.name, "metric": c.metric, "rewards": c.rewards }),
    )
    .await?;
    Ok(Json(admin_view(&st, &saved).await?))
}

/// Ends a running season now: freezes the ranking and pays (permission `site.manage`).
#[utoipa::path(post, path = "/admin/seasons/{id}/finish", tag = "admin", operation_id = "season_finish",
    params(("id" = i64, Path, description = "Season id")),
    responses((status = OK, body = SeasonAdminView, description = "Finished"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown season"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`season_not_running`"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn finish(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<i64>,
) -> ApiResult<Json<SeasonAdminView>> {
    s.need("site.manage")?;
    let season = season::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if season.state != "running" {
        return Err(ApiError::conflict("season_not_running"));
    }
    finish_one(&st, &season).await.map_err(|e| {
        tracing::warn!(season = id, "finishing failed: {e}");
        ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
    })?;
    audit(
        &st,
        &s,
        "season.finished",
        &id.to_string(),
        Some(&season.realm_id),
        ip,
        json!({}),
    )
    .await?;
    let season = season::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(admin_view(&st, &season).await?))
}

/// Cancels a season that has not finished; nothing is paid (permission `site.manage`).
#[utoipa::path(delete, path = "/admin/seasons/{id}", tag = "admin", operation_id = "season_cancel",
    params(("id" = i64, Path, description = "Season id")),
    responses((status = NO_CONTENT, description = "Cancelled"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown season"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`season_finished`")))]
pub async fn cancel(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    s.need("site.manage")?;
    let season = season::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    if !season::cancel(&st.pg, id).await? {
        return Err(ApiError::conflict("season_finished"));
    }
    st.api.cache.forget(&format!("season:{id}"));
    audit(
        &st,
        &s,
        "season.cancelled",
        &id.to_string(),
        Some(&season.realm_id),
        ip,
        json!({}),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(id: u32) -> SeasonChar {
        SeasonChar {
            char_id: id,
            account_id: 1,
            name: format!("c{id}"),
            class: 0,
            base_level: 1,
            job_level: 1,
            guild: None,
            base_exp: 0,
        }
    }

    #[test]
    fn ties_share_a_rank_and_the_cut_keeps_them() {
        let lines = vec![
            (ch(1), 9, 0),
            (ch(2), 7, 0),
            (ch(3), 7, 0),
            (ch(4), 5, 0),
            (ch(5), 5, 0),
        ];
        let r: Vec<(u32, u32)> = ranked(lines.clone(), 10)
            .iter()
            .map(|l| (l.ch.char_id, l.rank))
            .collect();
        assert_eq!(r, [(1, 1), (2, 2), (3, 2), (4, 4), (5, 4)]);
        // Rank 4 is past a limit of 3: both tied lines go; ties at the cut stay.
        assert_eq!(ranked(lines.clone(), 3).len(), 3);
        assert_eq!(ranked(lines, 2).len(), 3);
    }

    #[test]
    fn the_second_value_breaks_ties() {
        let r = ranked(vec![(ch(1), 99, 10), (ch(2), 99, 50)], 10);
        assert_eq!((r[0].ch.char_id, r[0].rank, r[1].rank), (2, 1, 2));
    }
}
