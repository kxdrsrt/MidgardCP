//! News (migration 0007). HTML is rendered by the caller (midgard-server) and stored next to the Markdown.

use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::StoreError;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct News {
    pub id: i64,
    pub title: String,
    pub body_md: String,
    pub body_html: String,
    pub realm_id: Option<String>,
    pub pinned: bool,
    pub published_at: Option<OffsetDateTime>,
    pub author: Option<String>,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone)]
pub struct NewsInput {
    pub title: String,
    pub body_md: String,
    pub body_html: String,
    pub realm_id: Option<String>,
    pub pinned: bool,
    pub published: bool,
    /// Kept when an already published article is saved again; otherwise the database's `now()` is used, so a
    /// fresh article is visible at once even if the app server's clock is ahead of the database.
    pub published_at: Option<OffsetDateTime>,
}

const COLS: &str = "n.id, n.title, n.body_md, n.body_html, n.realm_id, n.pinned, n.published_at, \
                    a.display_name AS author, n.updated_at FROM news n LEFT JOIN account a ON a.id = n.author_id";

/// Published news for a realm (and news for every realm), pinned first, newest first: `(total, page)`.
pub async fn published(
    pool: &PgPool,
    realm: Option<&str>,
    offset: i64,
    limit: i64,
) -> Result<(i64, Vec<News>), StoreError> {
    let filter =
        "n.published_at <= now() AND ($1::text IS NULL OR n.realm_id IS NULL OR n.realm_id = $1)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM news n WHERE {filter}"
    )))
    .bind(realm)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} WHERE {filter} ORDER BY n.pinned DESC, n.published_at DESC, n.id DESC OFFSET $2 LIMIT $3"
    )))
    .bind(realm)
    .bind(offset)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok((total, rows))
}

pub async fn get_published(pool: &PgPool, id: i64) -> Result<Option<News>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} WHERE n.id = $1 AND n.published_at <= now()"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

/// Everything, drafts included (staff).
pub async fn all(pool: &PgPool) -> Result<Vec<News>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} ORDER BY n.published_at DESC NULLS FIRST, n.id DESC"
    )))
    .fetch_all(pool)
    .await?)
}

pub async fn get(pool: &PgPool, id: i64) -> Result<Option<News>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} WHERE n.id = $1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn create(pool: &PgPool, n: &NewsInput, author: Uuid) -> Result<i64, StoreError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO news (title, body_md, body_html, realm_id, pinned, published_at, author_id) \
         VALUES ($1, $2, $3, $4, $5, CASE WHEN $8 THEN COALESCE($6, now()) END, $7) RETURNING id",
    )
    .bind(&n.title)
    .bind(&n.body_md)
    .bind(&n.body_html)
    .bind(&n.realm_id)
    .bind(n.pinned)
    .bind(n.published_at)
    .bind(author)
    .bind(n.published)
    .fetch_one(pool)
    .await?)
}

/// `false` if there is no such article.
pub async fn update(pool: &PgPool, id: i64, n: &NewsInput) -> Result<bool, StoreError> {
    Ok(sqlx::query(
        "UPDATE news SET title = $2, body_md = $3, body_html = $4, realm_id = $5, pinned = $6, \
         published_at = CASE WHEN $8 THEN COALESCE($7, now()) END, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&n.title)
    .bind(&n.body_md)
    .bind(&n.body_html)
    .bind(&n.realm_id)
    .bind(n.pinned)
    .bind(n.published_at)
    .bind(n.published)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn delete(pool: &PgPool, id: i64) -> Result<bool, StoreError> {
    Ok(sqlx::query("DELETE FROM news WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected()
        == 1)
}
