//! Seasons (migration 0020): scheduled → running (baseline taken) → finished (results frozen, rewards paid) or
//! cancelled. Every step is a conditional UPDATE, so two servers or a restart never do one twice.

use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use sqlx::types::Json;
use uuid::Uuid;

use crate::StoreError;
use crate::reward::{self, Reward};

/// Ranks `from..=to` get `reward`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RewardRange {
    pub from: u32,
    pub to: u32,
    pub reward: Reward,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Season {
    pub id: i64,
    pub realm_id: String,
    pub name: String,
    pub metric: String,
    pub starts_at: time::OffsetDateTime,
    pub ends_at: time::OffsetDateTime,
    pub rewards: Json<Vec<RewardRange>>,
    pub state: String,
    pub created_at: time::OffsetDateTime,
    pub finished_at: Option<time::OffsetDateTime>,
}

impl Season {
    /// The reward for a rank, if any range covers it.
    pub fn reward_for(&self, rank: u32) -> Option<&Reward> {
        self.rewards
            .iter()
            .find(|r| (r.from..=r.to).contains(&rank))
            .map(|r| &r.reward)
    }

    /// The last rank that gets something.
    pub fn last_paid_rank(&self) -> u32 {
        self.rewards.iter().map(|r| r.to).max().unwrap_or(0)
    }
}

const COLS: &str =
    "id, realm_id, name, metric, starts_at, ends_at, rewards, state, created_at, finished_at";

pub struct NewSeason<'a> {
    pub realm_id: &'a str,
    pub name: &'a str,
    pub metric: &'a str,
    pub starts_at: time::OffsetDateTime,
    pub ends_at: time::OffsetDateTime,
    pub rewards: &'a [RewardRange],
}

pub async fn create(pool: &PgPool, s: &NewSeason<'_>, by: Uuid) -> Result<Season, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO season (realm_id, name, metric, starts_at, ends_at, rewards, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING {COLS}"
    )))
    .bind(s.realm_id)
    .bind(s.name)
    .bind(s.metric)
    .bind(s.starts_at)
    .bind(s.ends_at)
    .bind(Json(s.rewards))
    .bind(by)
    .fetch_one(pool)
    .await?)
}

/// Only while it has not started; `None` otherwise.
pub async fn update(
    pool: &PgPool,
    id: i64,
    s: &NewSeason<'_>,
) -> Result<Option<Season>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE season SET realm_id = $2, name = $3, metric = $4, starts_at = $5, ends_at = $6, rewards = $7 \
         WHERE id = $1 AND state = 'scheduled' RETURNING {COLS}"
    )))
    .bind(id)
    .bind(s.realm_id)
    .bind(s.name)
    .bind(s.metric)
    .bind(s.starts_at)
    .bind(s.ends_at)
    .bind(Json(s.rewards))
    .fetch_optional(pool)
    .await?)
}

pub async fn get(pool: &PgPool, id: i64) -> Result<Option<Season>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM season WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

/// Newest first.
pub async fn list(pool: &PgPool, limit: i64) -> Result<Vec<Season>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM season ORDER BY starts_at DESC, id DESC LIMIT $1"
    )))
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// `scheduled`/`running` → `cancelled` (nothing is paid). `false` if it is finished or cancelled already.
pub async fn cancel(pool: &PgPool, id: i64) -> Result<bool, StoreError> {
    let n = sqlx::query(
        "UPDATE season SET state = 'cancelled', finished_at = now() WHERE id = $1 AND state IN ('scheduled', 'running')",
    )
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Seasons whose start time has come.
pub async fn due_to_start(pool: &PgPool) -> Result<Vec<Season>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM season WHERE state = 'scheduled' AND starts_at <= now() ORDER BY starts_at"
    )))
    .fetch_all(pool)
    .await?)
}

/// Seasons whose end time has come.
pub async fn due_to_finish(pool: &PgPool) -> Result<Vec<Season>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM season WHERE state = 'running' AND ends_at <= now() ORDER BY ends_at"
    )))
    .fetch_all(pool)
    .await?)
}

/// `scheduled → running` with the baseline (char id, value) in one transaction. `false` if another run was first.
pub async fn start(pool: &PgPool, id: i64, baseline: &[(u32, i64)]) -> Result<bool, StoreError> {
    let mut tx = pool.begin().await?;
    let n = sqlx::query("UPDATE season SET state = 'running', started_at = now() WHERE id = $1 AND state = 'scheduled'")
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n != 1 {
        return Ok(false);
    }
    for chunk in baseline.chunks(1000) {
        let chars: Vec<i32> = chunk.iter().map(|(c, _)| *c as i32).collect();
        let values: Vec<i64> = chunk.iter().map(|(_, v)| *v).collect();
        sqlx::query(
            "INSERT INTO season_baseline (season_id, char_id, value) SELECT $1, * FROM UNNEST($2::int[], $3::bigint[])",
        )
        .bind(id)
        .bind(&chars)
        .bind(&values)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

pub async fn baseline(
    pool: &PgPool,
    id: i64,
) -> Result<std::collections::HashMap<u32, i64>, StoreError> {
    let rows: Vec<(i32, i64)> =
        sqlx::query_as("SELECT char_id, value FROM season_baseline WHERE season_id = $1")
            .bind(id)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(c, v)| (c as u32, v)).collect())
}

/// One frozen line of the final ranking.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ResultRow {
    pub char_id: i32,
    pub rank: i32,
    pub name: String,
    pub class: i32,
    pub base_level: i32,
    pub job_level: i32,
    pub guild: Option<String>,
    pub value: i64,
    pub game_account_id: i32,
    pub reward: Option<Json<Reward>>,
    pub account_id: Option<Uuid>,
    pub paid_at: Option<time::OffsetDateTime>,
}

/// `running → finished` with the frozen results, in one transaction. `false` if another run was first.
pub async fn finish(pool: &PgPool, id: i64, results: &[ResultRow]) -> Result<bool, StoreError> {
    let mut tx = pool.begin().await?;
    let n = sqlx::query(
        "UPDATE season SET state = 'finished', finished_at = now(), ends_at = LEAST(ends_at, now()) \
         WHERE id = $1 AND state = 'running'",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n != 1 {
        return Ok(false);
    }
    for r in results {
        sqlx::query(
            "INSERT INTO season_result (season_id, char_id, rank, name, class, base_level, job_level, guild, value, \
             game_account_id, reward) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(id)
        .bind(r.char_id)
        .bind(r.rank)
        .bind(&r.name)
        .bind(r.class)
        .bind(r.base_level)
        .bind(r.job_level)
        .bind(&r.guild)
        .bind(r.value)
        .bind(r.game_account_id)
        .bind(&r.reward)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

pub async fn results(pool: &PgPool, id: i64) -> Result<Vec<ResultRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT char_id, rank, name, class, base_level, job_level, guild, value, game_account_id, reward, account_id, \
         paid_at FROM season_result WHERE season_id = $1 ORDER BY rank, char_id",
    )
    .bind(id)
    .fetch_all(pool)
    .await?)
}

/// A reward waiting to be paid: the season and character, and the web account linked to the game account now.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Unpaid {
    pub season_id: i64,
    pub char_id: i32,
    pub account_id: Option<Uuid>,
}

/// Unpaid rewards of seasons that finished within `days`; `account_id` is `None` while the game account is not
/// linked to a web account (paid as soon as it is).
pub async fn unpaid(pool: &PgPool, days: i32) -> Result<Vec<Unpaid>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT r.season_id, r.char_id, l.account_id FROM season_result r JOIN season s ON s.id = r.season_id \
         LEFT JOIN game_account_link l ON l.realm_id = s.realm_id AND l.game_account_id = r.game_account_id \
         WHERE r.reward IS NOT NULL AND r.paid_at IS NULL AND s.state = 'finished' \
         AND s.finished_at > now() - make_interval(days => $1) ORDER BY r.season_id, r.rank",
    )
    .bind(days)
    .fetch_all(pool)
    .await?)
}

/// Pays one result to `account_id`: marks it paid and pays in the same transaction, so it is paid exactly once.
/// `false` if it was paid before.
pub async fn pay(
    pool: &PgPool,
    season_id: i64,
    char_id: i32,
    account_id: Uuid,
) -> Result<bool, StoreError> {
    let mut tx = pool.begin().await?;
    let row: Option<(Json<Reward>,)> = sqlx::query_as(
        "UPDATE season_result SET paid_at = now(), account_id = $3 \
         WHERE season_id = $1 AND char_id = $2 AND paid_at IS NULL AND reward IS NOT NULL RETURNING reward",
    )
    .bind(season_id)
    .bind(char_id)
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((Json(reward),)) = row else {
        return Ok(false);
    };
    let source_ref = format!("season:{season_id}:{char_id}");
    let paid = reward::pay_in(
        &mut tx,
        account_id,
        "season",
        &source_ref,
        &reward,
        Some(&source_ref),
    )
    .await?;
    sqlx::query("UPDATE season_result SET escrow_id = $3, ledger_id = $4 WHERE season_id = $1 AND char_id = $2")
        .bind(season_id)
        .bind(char_id)
        .bind(paid.and_then(|p| p.escrow_id))
        .bind(paid.and_then(|p| p.ledger_id))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}
