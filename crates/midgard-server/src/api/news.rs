//! News: public list/detail and the staff editor (permission `news.manage`).
//!
//! Staff write Markdown; the server renders it once on save (pulldown-cmark). Raw HTML is not passed through,
//! so there are no scripts, styles or event handlers; URLs other than http(s), mailto and relative ones are dropped.
//! The CSP allows images only from this site, so a pasted hotlink shows as a broken image, not a tracker.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use midgard_store::news::{self, News, NewsInput};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};

use super::admin::{Staff, audit, rfc3339};
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const PAGE_MAX: i64 = 50;
const ERR: &str = "application/problem+json";

/// Markdown → safe HTML. Raw HTML in the source is shown as text, link and image URLs are limited to
/// http(s), mailto and relative paths, and links open without access to this page.
pub fn render(md: &str) -> String {
    use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd, html};
    use pulldown_cmark_escape::{escape_href, escape_html};
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events = Parser::new_ext(md, opts).map(|ev| match ev {
        Event::Html(h) | Event::InlineHtml(h) => Event::Text(h),
        Event::Start(Tag::Link {
            dest_url, title, ..
        }) => {
            let mut a = String::from("<a href=\"");
            if safe_url(&dest_url) {
                let _ = escape_href(&mut a, &dest_url);
            }
            a.push('"');
            if !title.is_empty() {
                a.push_str(" title=\"");
                let _ = escape_html(&mut a, &title);
                a.push('"');
            }
            a.push_str(" rel=\"noopener noreferrer nofollow\">");
            Event::InlineHtml(CowStr::from(a))
        }
        Event::End(TagEnd::Link) => Event::InlineHtml(CowStr::Borrowed("</a>")),
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => Event::Start(Tag::Image {
            link_type,
            dest_url: if safe_url(&dest_url) {
                dest_url
            } else {
                CowStr::Borrowed("")
            },
            title,
            id,
        }),
        other => other,
    });
    let mut out = String::with_capacity(md.len() * 2);
    html::push_html(&mut out, events);
    out
}

fn safe_url(url: &str) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    match u.find(':') {
        // No scheme before the first `/`, `?` or `#`: a relative link.
        None => true,
        Some(i) if u[..i].contains(['/', '?', '#']) => true,
        Some(_) => {
            u.starts_with("http://") || u.starts_with("https://") || u.starts_with("mailto:")
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct NewsView {
    id: i64,
    title: String,
    /// Sanitised HTML.
    html: String,
    /// Only for this realm; `null` = every realm.
    realm: Option<String>,
    pinned: bool,
    /// RFC 3339; `null` = draft (staff only).
    published_at: Option<String>,
    author: Option<String>,
    updated_at: String,
}

impl From<News> for NewsView {
    fn from(n: News) -> Self {
        Self {
            id: n.id,
            title: n.title,
            html: n.body_html,
            realm: n.realm_id,
            pinned: n.pinned,
            published_at: n.published_at.map(rfc3339),
            author: n.author,
            updated_at: rfc3339(n.updated_at),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct NewsPage {
    total: i64,
    items: Vec<NewsView>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct NewsQuery {
    /// Only news for this realm and for every realm; without it, all published news.
    realm: Option<String>,
    /// First entry (0-based).
    offset: Option<u32>,
    /// Entries per page, 1–50 (default 10).
    limit: Option<u32>,
}

/// Published news, pinned first, then newest first.
#[utoipa::path(get, path = "/news", tag = "public", params(NewsQuery),
    responses((status = OK, body = NewsPage, description = "Success")))]
pub async fn list(
    State(st): State<AppState>,
    Query(q): Query<NewsQuery>,
) -> ApiResult<Json<NewsPage>> {
    let limit = i64::from(q.limit.unwrap_or(10)).clamp(1, PAGE_MAX);
    let (total, rows) = news::published(
        &st.pg,
        q.realm.as_deref(),
        i64::from(q.offset.unwrap_or(0)),
        limit,
    )
    .await?;
    Ok(Json(NewsPage {
        total,
        items: rows.into_iter().map(NewsView::from).collect(),
    }))
}

/// One published article.
#[utoipa::path(get, path = "/news/{id}", tag = "public", operation_id = "news_article",
    params(("id" = i64, Path, description = "Article id")),
    responses((status = OK, body = NewsView, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found or not published")))]
pub async fn article(State(st): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<NewsView>> {
    let n = news::get_published(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(n.into()))
}

#[derive(Serialize, ToSchema)]
pub struct NewsEdit {
    #[serde(flatten)]
    view: NewsView,
    /// The Markdown source.
    markdown: String,
}

#[derive(Deserialize, ToSchema)]
pub struct NewsBody {
    title: String,
    /// Markdown.
    markdown: String,
    /// `null` = every realm.
    realm: Option<String>,
    pinned: bool,
    /// Publishing keeps the first publication date; unpublishing turns the article back into a draft.
    published: bool,
}

#[derive(Serialize, ToSchema)]
pub struct Created {
    id: i64,
}

#[derive(Deserialize, ToSchema)]
pub struct PreviewBody {
    markdown: String,
}

#[derive(Serialize, ToSchema)]
pub struct PreviewView {
    html: String,
}

fn input(
    st: &AppState,
    b: &NewsBody,
    published_at: Option<OffsetDateTime>,
) -> ApiResult<NewsInput> {
    let title = b.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(ApiError::bad("title_length"));
    }
    if b.markdown.chars().count() > 100_000 {
        return Err(ApiError::bad("body_too_long"));
    }
    let realm = b.realm.as_deref().filter(|r| !r.is_empty());
    if let Some(r) = realm
        && st.api.config.realm(r).is_none()
    {
        return Err(ApiError::bad("unknown_realm"));
    }
    Ok(NewsInput {
        title: title.to_string(),
        body_md: b.markdown.clone(),
        body_html: render(&b.markdown),
        realm_id: realm.map(str::to_string),
        pinned: b.pinned,
        published: b.published,
        published_at: if b.published { published_at } else { None },
    })
}

/// Every article, drafts included.
#[utoipa::path(get, path = "/admin/news", tag = "admin", operation_id = "admin_news_list",
    responses((status = OK, body = Vec<NewsEdit>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission")))]
pub async fn admin_list(State(st): State<AppState>, s: Staff) -> ApiResult<Json<Vec<NewsEdit>>> {
    s.need("news.manage")?;
    Ok(Json(
        news::all(&st.pg)
            .await?
            .into_iter()
            .map(|n| NewsEdit {
                markdown: n.body_md.clone(),
                view: n.into(),
            })
            .collect(),
    ))
}

/// Writes a new article.
#[utoipa::path(post, path = "/admin/news", tag = "admin", request_body = NewsBody,
    responses((status = CREATED, body = Created, description = "Created"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Title, length or realm invalid")))]
pub async fn create(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(b): Json<NewsBody>,
) -> ApiResult<(StatusCode, Json<Created>)> {
    s.need("news.manage")?;
    let n = input(&st, &b, None)?;
    let id = news::create(&st.pg, &n, s.auth.account.id).await?;
    audit(
        &st,
        &s,
        "news.created",
        &id.to_string(),
        n.realm_id.as_deref(),
        ip,
        json!({ "title": n.title, "published": b.published }),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(Created { id })))
}

/// Changes an article.
#[utoipa::path(put, path = "/admin/news/{id}", tag = "admin", request_body = NewsBody,
    params(("id" = i64, Path, description = "Article id")),
    responses((status = NO_CONTENT, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Title, length or realm invalid")))]
pub async fn update(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<i64>,
    Json(b): Json<NewsBody>,
) -> ApiResult<StatusCode> {
    s.need("news.manage")?;
    let old = news::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    let n = input(&st, &b, old.published_at)?;
    if !news::update(&st.pg, id, &n).await? {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "news.updated",
        &id.to_string(),
        n.realm_id.as_deref(),
        ip,
        json!({ "title": n.title, "published": b.published }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes an article.
#[utoipa::path(delete, path = "/admin/news/{id}", tag = "admin",
    params(("id" = i64, Path, description = "Article id")),
    responses((status = NO_CONTENT, description = "Deleted"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not found")))]
pub async fn delete(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<i64>,
) -> ApiResult<StatusCode> {
    s.need("news.manage")?;
    let old = news::get(&st.pg, id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    news::delete(&st.pg, id).await?;
    audit(
        &st,
        &s,
        "news.deleted",
        &id.to_string(),
        old.realm_id.as_deref(),
        ip,
        json!({ "title": old.title }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Renders Markdown exactly as a saved article would look.
#[utoipa::path(post, path = "/admin/news/preview", tag = "admin", request_body = PreviewBody,
    responses((status = OK, body = PreviewView, description = "Rendered"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission")))]
pub async fn preview(s: Staff, Json(b): Json<PreviewBody>) -> ApiResult<Json<PreviewView>> {
    // Pages use the same renderer.
    if !s.grants.has("news.manage") {
        s.need("pages.manage")?;
    }
    if b.markdown.chars().count() > 100_000 {
        return Err(ApiError::bad("body_too_long"));
    }
    Ok(Json(PreviewView {
        html: render(&b.markdown),
    }))
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn markdown_is_rendered_and_scripts_are_removed() {
        let html = render(
            "# Patch\n\n**WoE** at 20:00 [notes](https://example.org/x)\n\n\
             <script>alert(1)</script><img src=x onerror=alert(1)>\n\n[bad](javascript:alert(1)) [ok](/news/2) ![i](JaVaScRiPt:x)\n\n| a | b |\n|---|---|\n| 1 | 2 |",
        );
        assert!(
            html.contains("<h1>Patch</h1>") && html.contains("<strong>WoE</strong>"),
            "{html}"
        );
        assert!(
            html.contains(r#"rel="noopener noreferrer nofollow""#),
            "{html}"
        );
        assert!(html.contains("<table>"), "{html}");
        assert!(html.contains(r#"href="/news/2""#), "{html}");
        for bad in [
            "<script",
            "<img src=\"x\"",
            "href=\"javascript",
            "src=\"javascript",
        ] {
            assert!(!html.contains(bad), "{bad} in {html}");
        }
    }
}
