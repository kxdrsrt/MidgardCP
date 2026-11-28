//! API keys (migration 0025): stored as prefix + BLAKE2b-256; the full key exists only in the answer that created it.

use blake2::{Blake2b, Digest, digest::consts::U32};
use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::StoreError;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ApiKey {
    pub id: Uuid,
    pub prefix: String,
    pub name: String,
    pub scopes: Vec<String>,
    pub tier: String,
    pub created_by: Option<Uuid>,
    pub created_at: OffsetDateTime,
    pub expires_at: Option<OffsetDateTime>,
    pub last_used_at: Option<OffsetDateTime>,
    pub revoked_at: Option<OffsetDateTime>,
}

const COLUMNS: &str =
    "id, prefix, name, scopes, tier, created_by, created_at, expires_at, last_used_at, revoked_at";

pub fn hash(key: &str) -> Vec<u8> {
    Blake2b::<U32>::digest(key.as_bytes()).to_vec()
}

pub struct NewKey<'a> {
    pub prefix: &'a str,
    pub key: &'a str,
    pub name: &'a str,
    pub scopes: &'a [String],
    pub tier: &'a str,
    pub created_by: Uuid,
    pub expires_at: Option<OffsetDateTime>,
}

pub async fn create(pool: &PgPool, k: &NewKey<'_>) -> Result<ApiKey, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "INSERT INTO api_key (id, prefix, hash, name, scopes, tier, created_by, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING {COLUMNS}"
    )))
    .bind(Uuid::now_v7())
    .bind(k.prefix)
    .bind(hash(k.key))
    .bind(k.name)
    .bind(k.scopes)
    .bind(k.tier)
    .bind(k.created_by)
    .bind(k.expires_at)
    .fetch_one(pool)
    .await?)
}

pub async fn list(pool: &PgPool) -> Result<Vec<ApiKey>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM api_key ORDER BY revoked_at IS NOT NULL, created_at DESC"
    )))
    .fetch_all(pool)
    .await?)
}

/// The key with this prefix and the stored hash (the caller compares in constant time).
pub async fn by_prefix(
    pool: &PgPool,
    prefix: &str,
) -> Result<Option<(ApiKey, Vec<u8>)>, StoreError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        key: ApiKey,
        hash: Vec<u8>,
    }
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS}, hash FROM api_key WHERE prefix = $1"
    )))
    .bind(prefix)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.key, r.hash)))
}

/// At most one write a minute per key.
pub async fn touch(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query(
        "UPDATE api_key SET last_used_at = now() WHERE id = $1 \
         AND (last_used_at IS NULL OR last_used_at < now() - interval '1 minute')",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// `false` if it was revoked before or does not exist.
pub async fn revoke(pool: &PgPool, id: Uuid) -> Result<bool, StoreError> {
    Ok(
        sqlx::query("UPDATE api_key SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL")
            .bind(id)
            .execute(pool)
            .await?
            .rows_affected()
            == 1,
    )
}
