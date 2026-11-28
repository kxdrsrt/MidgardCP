//! WoE history (`castle_owner`, migration 0012): owner changes observed by the status monitor.

use sqlx::PgPool;
use time::OffsetDateTime;

use crate::StoreError;

/// Adds a row if `guild_id` differs from the castle's last recorded owner, in one statement (a check that finds
/// the same owner writes nothing). `true` if a row was added.
pub async fn record(
    pool: &PgPool,
    realm: &str,
    castle_id: i32,
    guild_id: i32,
    guild_name: Option<&str>,
) -> Result<bool, StoreError> {
    let r = sqlx::query(
        "INSERT INTO castle_owner (realm_id, castle_id, guild_id, guild_name, first_seen) \
         SELECT $1, $2, $3, $4, NOT EXISTS (SELECT 1 FROM castle_owner WHERE realm_id = $1 AND castle_id = $2) \
         WHERE (SELECT guild_id FROM castle_owner WHERE realm_id = $1 AND castle_id = $2 \
                ORDER BY at DESC, id DESC LIMIT 1) IS DISTINCT FROM $3",
    )
    .bind(realm)
    .bind(castle_id)
    .bind(guild_id)
    .bind(guild_name)
    .execute(pool)
    .await?;
    Ok(r.rows_affected() > 0)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OwnerRow {
    pub castle_id: i32,
    pub guild_id: i32,
    pub guild_name: Option<String>,
    pub at: OffsetDateTime,
    pub first_seen: bool,
}

/// The last recorded owner of every castle of a realm.
pub async fn current(pool: &PgPool, realm: &str) -> Result<Vec<OwnerRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT DISTINCT ON (castle_id) castle_id, guild_id, guild_name, at, first_seen FROM castle_owner \
         WHERE realm_id = $1 ORDER BY castle_id, at DESC, id DESC",
    )
    .bind(realm)
    .fetch_all(pool)
    .await?)
}

/// Owner changes, newest first; `castle` limits to one castle. Rows from the first observation are left out
/// (they are not changes).
pub async fn history(
    pool: &PgPool,
    realm: &str,
    castle: Option<i32>,
    limit: i64,
) -> Result<Vec<OwnerRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT castle_id, guild_id, guild_name, at, first_seen FROM castle_owner \
         WHERE realm_id = $1 AND NOT first_seen AND ($2::integer IS NULL OR castle_id = $2) \
         ORDER BY at DESC, id DESC LIMIT $3",
    )
    .bind(realm)
    .bind(castle)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}
