//! Server status history (migration 0004).

use sqlx::PgPool;
use time::OffsetDateTime;

use crate::StoreError;

pub async fn insert_sample(
    pool: &PgPool,
    realm: &str,
    state: &str,
    players: Option<i32>,
    autotraders: Option<i32>,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO realm_status_sample (realm_id, state, players, autotraders) VALUES ($1, $2, $3, $4) \
         ON CONFLICT DO NOTHING",
    )
    .bind(realm)
    .bind(state)
    .bind(players)
    .bind(autotraders)
    .execute(pool)
    .await?;
    Ok(())
}

/// Raises the all-time peak if `players` is higher; returns the peak.
pub async fn raise_peak(
    pool: &PgPool,
    realm: &str,
    players: i32,
) -> Result<(i32, OffsetDateTime), StoreError> {
    sqlx::query(
        "INSERT INTO realm_peak (realm_id, players, at) VALUES ($1, $2, now()) \
         ON CONFLICT (realm_id) DO UPDATE SET players = EXCLUDED.players, at = EXCLUDED.at \
             WHERE realm_peak.players < EXCLUDED.players",
    )
    .bind(realm)
    .bind(players)
    .execute(pool)
    .await?;
    Ok(
        sqlx::query_as("SELECT players, at FROM realm_peak WHERE realm_id = $1")
            .bind(realm)
            .fetch_one(pool)
            .await?,
    )
}

/// Highest player count in the last 24 hours (samples only).
pub async fn peak_24h(pool: &PgPool, realm: &str) -> Result<Option<i32>, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT max(players) FROM realm_status_sample WHERE realm_id = $1 AND at > now() - interval '24 hours'",
    )
    .bind(realm)
    .fetch_one(pool)
    .await?)
}

/// When the realm last became `online` (start of the current uninterrupted online period), if it is online.
pub async fn online_since(
    pool: &PgPool,
    realm: &str,
) -> Result<Option<OffsetDateTime>, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT min(at) FROM realm_status_sample WHERE realm_id = $1 AND state = 'online' AND at > \
         COALESCE((SELECT max(at) FROM realm_status_sample WHERE realm_id = $1 AND state <> 'online'), '-infinity')",
    )
    .bind(realm)
    .fetch_one(pool)
    .await?)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct HistoryPoint {
    pub at: OffsetDateTime,
    pub players: Option<i32>,
    pub autotraders: Option<i32>,
}

/// Samples of the last `hours`, at most one point per `bucket_minutes` (the highest count in it).
pub async fn history(
    pool: &PgPool,
    realm: &str,
    hours: i32,
    bucket_minutes: i32,
) -> Result<Vec<HistoryPoint>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT to_timestamp(floor(extract(epoch FROM at) / ($3 * 60)) * ($3 * 60)) AS at, \
                max(players) AS players, max(autotraders) AS autotraders \
         FROM realm_status_sample WHERE realm_id = $1 AND at > now() - make_interval(hours => $2) \
         GROUP BY 1 ORDER BY 1",
    )
    .bind(realm)
    .bind(hours)
    .bind(bucket_minutes)
    .fetch_all(pool)
    .await?)
}

pub async fn prune(pool: &PgPool, keep_days: i32) -> Result<u64, StoreError> {
    Ok(
        sqlx::query("DELETE FROM realm_status_sample WHERE at < now() - make_interval(days => $1)")
            .bind(keep_days)
            .execute(pool)
            .await?
            .rows_affected(),
    )
}
