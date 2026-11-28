//! Site settings (migration 0010): JSON documents by key; the server owns their shape.

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

pub async fn get(pool: &PgPool, key: &str) -> Result<Option<serde_json::Value>, StoreError> {
    Ok(
        sqlx::query_scalar("SELECT value FROM site_setting WHERE key = $1")
            .bind(key)
            .fetch_optional(pool)
            .await?,
    )
}

pub async fn set(
    pool: &PgPool,
    key: &str,
    value: &serde_json::Value,
    by: Uuid,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO site_setting (key, value, updated_by) VALUES ($1, $2, $3) \
         ON CONFLICT (key) DO UPDATE SET value = $2, updated_by = $3, updated_at = now()",
    )
    .bind(key)
    .bind(value)
    .bind(by)
    .execute(pool)
    .await?;
    Ok(())
}
