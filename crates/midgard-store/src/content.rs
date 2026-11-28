//! Static pages and downloads (migration 0009). Page HTML is rendered by the caller and stored with the Markdown.

use sqlx::PgPool;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::StoreError;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Page {
    pub slug: String,
    pub title: String,
    pub body_md: String,
    pub body_html: String,
    pub published: bool,
    pub in_nav: bool,
    pub sort: i32,
    pub updated_at: OffsetDateTime,
}

const PAGE_COLS: &str =
    "slug, title, body_md, body_html, published, in_nav, sort, updated_at FROM page";

pub async fn pages(pool: &PgPool, published_only: bool) -> Result<Vec<Page>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {PAGE_COLS} WHERE published OR NOT $1 ORDER BY sort, title"
    )))
    .bind(published_only)
    .fetch_all(pool)
    .await?)
}

pub async fn page(
    pool: &PgPool,
    slug: &str,
    published_only: bool,
) -> Result<Option<Page>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {PAGE_COLS} WHERE slug = $1 AND (published OR NOT $2)"
    )))
    .bind(slug)
    .bind(published_only)
    .fetch_optional(pool)
    .await?)
}

/// Creates or replaces a page; `true` if it was new.
#[allow(clippy::too_many_arguments)]
pub async fn save_page(
    pool: &PgPool,
    slug: &str,
    title: &str,
    body_md: &str,
    body_html: &str,
    published: bool,
    in_nav: bool,
    sort: i32,
    by: Uuid,
) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO page (slug, title, body_md, body_html, published, in_nav, sort, updated_by) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         ON CONFLICT (slug) DO UPDATE SET title = $2, body_md = $3, body_html = $4, published = $5, in_nav = $6, \
             sort = $7, updated_by = $8, updated_at = now() \
         RETURNING (xmax = 0)",
    )
    .bind(slug)
    .bind(title)
    .bind(body_md)
    .bind(body_html)
    .bind(published)
    .bind(in_nav)
    .bind(sort)
    .bind(by)
    .fetch_one(pool)
    .await?)
}

pub async fn delete_page(pool: &PgPool, slug: &str) -> Result<bool, StoreError> {
    Ok(sqlx::query("DELETE FROM page WHERE slug = $1")
        .bind(slug)
        .execute(pool)
        .await?
        .rows_affected()
        == 1)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Download {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub version: String,
    pub size_bytes: Option<i64>,
    pub sha256: Option<String>,
    pub note: String,
    pub sort: i32,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone)]
pub struct DownloadInput {
    pub title: String,
    pub url: String,
    pub version: String,
    pub size_bytes: Option<i64>,
    pub sha256: Option<String>,
    pub note: String,
    pub sort: i32,
}

pub async fn downloads(pool: &PgPool) -> Result<Vec<Download>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT id, title, url, version, size_bytes, sha256, note, sort, updated_at FROM download ORDER BY sort, id",
    )
    .fetch_all(pool)
    .await?)
}

/// Inserts (`id = None`) or updates; returns the id, `None` if the id does not exist.
pub async fn save_download(
    pool: &PgPool,
    id: Option<i64>,
    d: &DownloadInput,
) -> Result<Option<i64>, StoreError> {
    let sql = match id {
        None => {
            "INSERT INTO download (title, url, version, size_bytes, sha256, note, sort) \
             SELECT $1, $2, $3, $4, $5, $6, $7 WHERE $8::bigint IS NULL RETURNING id"
        }
        Some(_) => {
            "UPDATE download SET title = $1, url = $2, version = $3, size_bytes = $4, sha256 = $5, note = $6, \
             sort = $7, updated_at = now() WHERE id = $8 RETURNING id"
        }
    };
    Ok(sqlx::query_scalar(sql)
        .bind(&d.title)
        .bind(&d.url)
        .bind(&d.version)
        .bind(d.size_bytes)
        .bind(&d.sha256)
        .bind(&d.note)
        .bind(d.sort)
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

pub async fn delete_download(pool: &PgPool, id: i64) -> Result<bool, StoreError> {
    Ok(sqlx::query("DELETE FROM download WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?
        .rows_affected()
        == 1)
}
