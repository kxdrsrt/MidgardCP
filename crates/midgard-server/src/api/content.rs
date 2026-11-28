//! Static pages (rules, FAQ, …) and downloads, managed with permission `pages.manage`.
//!
//! Pages use the same Markdown rendering as news (`news::render`: no raw HTML, safe URL schemes only). Downloads are
//! structured (version, size, SHA-256) so the launcher API can serve the same list later (docs/07).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use midgard_store::content::{self, Download, DownloadInput, Page};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::admin::{Staff, audit, rfc3339};
use super::news::render;
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";

#[derive(Serialize, ToSchema)]
pub struct PageLink {
    slug: String,
    title: String,
    /// Linked in the site footer.
    in_nav: bool,
}

#[derive(Serialize, ToSchema)]
pub struct PageView {
    slug: String,
    title: String,
    /// Sanitised HTML.
    html: String,
    updated_at: String,
}

#[derive(Serialize, ToSchema)]
pub struct PageEdit {
    slug: String,
    title: String,
    markdown: String,
    published: bool,
    in_nav: bool,
    sort: i32,
    updated_at: String,
}

impl From<Page> for PageEdit {
    fn from(p: Page) -> Self {
        Self {
            slug: p.slug,
            title: p.title,
            markdown: p.body_md,
            published: p.published,
            in_nav: p.in_nav,
            sort: p.sort,
            updated_at: rfc3339(p.updated_at),
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct PageBody {
    title: String,
    markdown: String,
    published: bool,
    in_nav: bool,
    #[serde(default)]
    sort: i32,
}

#[derive(Serialize, ToSchema)]
pub struct DownloadView {
    id: i64,
    title: String,
    url: String,
    version: String,
    size_bytes: Option<i64>,
    /// Lower-case hex.
    sha256: Option<String>,
    note: String,
    sort: i32,
    updated_at: String,
}

impl From<Download> for DownloadView {
    fn from(d: Download) -> Self {
        Self {
            id: d.id,
            title: d.title,
            url: d.url,
            version: d.version,
            size_bytes: d.size_bytes,
            sha256: d.sha256,
            note: d.note,
            sort: d.sort,
            updated_at: rfc3339(d.updated_at),
        }
    }
}

#[derive(Deserialize, ToSchema)]
pub struct DownloadBody {
    title: String,
    /// `https://…`, `http://…` or a path on this site (`/…`).
    url: String,
    #[serde(default)]
    version: String,
    size_bytes: Option<i64>,
    sha256: Option<String>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    sort: i32,
}

#[derive(Serialize, ToSchema)]
pub struct DownloadCreated {
    id: i64,
}

fn valid_slug(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// Published pages (for the footer and a sitemap).
#[utoipa::path(get, path = "/pages", tag = "public", operation_id = "pages", responses((status = OK, body = Vec<PageLink>, description = "Success")))]
pub async fn list(State(st): State<AppState>) -> ApiResult<Json<Vec<PageLink>>> {
    Ok(Json(
        content::pages(&st.pg, true)
            .await?
            .into_iter()
            .map(|p| PageLink {
                slug: p.slug,
                title: p.title,
                in_nav: p.in_nav,
            })
            .collect(),
    ))
}

/// One published page.
#[utoipa::path(get, path = "/pages/{slug}", tag = "public", operation_id = "page",
    params(("slug" = String, Path, description = "Page slug")),
    responses((status = OK, body = PageView, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found or not published")))]
pub async fn page(
    State(st): State<AppState>,
    Path(slug): Path<String>,
) -> ApiResult<Json<PageView>> {
    let p = content::page(&st.pg, &slug, true)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(PageView {
        slug: p.slug,
        title: p.title,
        html: p.body_html,
        updated_at: rfc3339(p.updated_at),
    }))
}

/// Downloads (client, patcher, tools) in the order staff set.
#[utoipa::path(get, path = "/downloads", tag = "public", operation_id = "downloads", responses((status = OK, body = Vec<DownloadView>, description = "Success")))]
pub async fn downloads(State(st): State<AppState>) -> ApiResult<Json<Vec<DownloadView>>> {
    Ok(Json(
        content::downloads(&st.pg)
            .await?
            .into_iter()
            .map(DownloadView::from)
            .collect(),
    ))
}

/// Every page, unpublished ones included.
#[utoipa::path(get, path = "/admin/pages", tag = "admin", operation_id = "admin_pages",
    responses((status = OK, body = Vec<PageEdit>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission")))]
pub async fn admin_list(State(st): State<AppState>, s: Staff) -> ApiResult<Json<Vec<PageEdit>>> {
    s.need("pages.manage")?;
    Ok(Json(
        content::pages(&st.pg, false)
            .await?
            .into_iter()
            .map(PageEdit::from)
            .collect(),
    ))
}

/// Creates or replaces a page.
#[utoipa::path(put, path = "/admin/pages/{slug}", tag = "admin", operation_id = "page_save", request_body = PageBody,
    params(("slug" = String, Path, description = "Page slug: a-z, 0-9 and -")),
    responses((status = NO_CONTENT, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Slug, title or length invalid")))]
pub async fn save(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(slug): Path<String>,
    Json(b): Json<PageBody>,
) -> ApiResult<StatusCode> {
    s.need("pages.manage")?;
    if !valid_slug(&slug) {
        return Err(ApiError::bad("slug_invalid"));
    }
    let title = b.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(ApiError::bad("title_length"));
    }
    if b.markdown.chars().count() > 200_000 {
        return Err(ApiError::bad("body_too_long"));
    }
    let html = render(&b.markdown);
    let created = content::save_page(
        &st.pg,
        &slug,
        title,
        &b.markdown,
        &html,
        b.published,
        b.in_nav,
        b.sort,
        s.auth.account.id,
    )
    .await?;
    let action = if created {
        "content.page_created"
    } else {
        "content.page_saved"
    };
    audit(
        &st,
        &s,
        action,
        &slug,
        None,
        ip,
        json!({ "title": title, "published": b.published }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes a page.
#[utoipa::path(delete, path = "/admin/pages/{slug}", tag = "admin", operation_id = "page_delete",
    params(("slug" = String, Path, description = "Page slug")),
    responses((status = NO_CONTENT, description = "Deleted"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found")))]
pub async fn delete(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(slug): Path<String>,
) -> ApiResult<StatusCode> {
    s.need("pages.manage")?;
    if !content::delete_page(&st.pg, &slug).await? {
        return Err(ApiError::not_found());
    }
    audit(&st, &s, "content.page_deleted", &slug, None, ip, json!({})).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn download_input(b: &DownloadBody) -> ApiResult<DownloadInput> {
    let title = b.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(ApiError::bad("title_length"));
    }
    let url = b.url.trim();
    let url_ok = url.len() <= 2000
        && (url.starts_with("https://")
            || url.starts_with("http://")
            || (url.starts_with('/') && !url.starts_with("//")))
        && !url.chars().any(char::is_whitespace);
    if !url_ok {
        return Err(ApiError::bad("url_invalid"));
    }
    let sha256 = b
        .sha256
        .as_deref()
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty());
    if sha256
        .as_deref()
        .is_some_and(|h| h.len() != 64 || !h.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(ApiError::bad("sha256_invalid"));
    }
    if b.size_bytes.is_some_and(|n| n < 0)
        || b.version.chars().count() > 50
        || b.note.chars().count() > 1000
    {
        return Err(ApiError::bad("download_invalid"));
    }
    Ok(DownloadInput {
        title: title.to_string(),
        url: url.to_string(),
        version: b.version.trim().to_string(),
        size_bytes: b.size_bytes,
        sha256,
        note: b.note.trim().to_string(),
        sort: b.sort,
    })
}

/// Adds a download.
#[utoipa::path(post, path = "/admin/downloads", tag = "admin", operation_id = "download_create", request_body = DownloadBody,
    responses((status = CREATED, body = DownloadCreated, description = "Created"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Title, URL, checksum or size invalid")))]
pub async fn download_create(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(b): Json<DownloadBody>,
) -> ApiResult<(StatusCode, Json<DownloadCreated>)> {
    s.need("pages.manage")?;
    let d = download_input(&b)?;
    let id = content::save_download(&st.pg, None, &d)
        .await?
        .ok_or_else(ApiError::not_found)?;
    audit(
        &st,
        &s,
        "content.download_created",
        &id.to_string(),
        None,
        ip,
        json!({ "title": d.title, "url": d.url }),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(DownloadCreated { id })))
}

/// Changes a download.
#[utoipa::path(put, path = "/admin/downloads/{id}", tag = "admin", operation_id = "download_update", request_body = DownloadBody,
    params(("id" = i64, Path, description = "Download id")),
    responses((status = NO_CONTENT, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Title, URL, checksum or size invalid")))]
pub async fn download_update(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<i64>,
    Json(b): Json<DownloadBody>,
) -> ApiResult<StatusCode> {
    s.need("pages.manage")?;
    let d = download_input(&b)?;
    content::save_download(&st.pg, Some(id), &d)
        .await?
        .ok_or_else(ApiError::not_found)?;
    audit(
        &st,
        &s,
        "content.download_saved",
        &id.to_string(),
        None,
        ip,
        json!({ "title": d.title, "url": d.url }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes a download.
#[utoipa::path(delete, path = "/admin/downloads/{id}", tag = "admin", operation_id = "download_delete",
    params(("id" = i64, Path, description = "Download id")),
    responses((status = NO_CONTENT, description = "Deleted"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found")))]
pub async fn download_delete(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    s.need("pages.manage")?;
    if !content::delete_download(&st.pg, id).await? {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "content.download_deleted",
        &id.to_string(),
        None,
        ip,
        json!({}),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
