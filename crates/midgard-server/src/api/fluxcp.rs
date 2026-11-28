//! Moving from FluxCP (docs/05-features.md): news, CMS pages and credit balances from FluxCP's tables in a realm
//! database. Administrators only (credits are money). Every run adds only what is new: news and pages are
//! remembered by their FluxCP id, credit balances by game account. A balance is booked to the web account that has
//! the game account linked – now, or when a player links it later.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use midgard_rathena::fluxcp as flux;
use midgard_store::{content, fluxcp, news};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::PrimitiveDateTime;
use time::macros::format_description;
use utoipa::ToSchema;

use super::admin::{Staff, audit};
use super::game_accounts::realm;
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";

fn admin_only(s: &Staff) -> ApiResult<()> {
    if s.is_super() {
        Ok(())
    } else {
        Err(ApiError::forbidden("missing_permission"))
    }
}

fn unavailable<E>(_: E) -> ApiError {
    ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
}

/// FluxCP's page path as a MidgardCP slug: lower case, `a-z0-9-`, at most 64 characters.
fn slug(path: &str) -> Option<String> {
    let mut s = String::new();
    for c in path.trim().chars().flat_map(char::to_lowercase) {
        let german = match c {
            'ä' => Some("ae"),
            'ö' => Some("oe"),
            'ü' => Some("ue"),
            'ß' => Some("ss"),
            _ => None,
        };
        if let Some(g) = german {
            s.push_str(g);
        } else if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    let s: String = s.trim_end_matches('-').chars().take(64).collect();
    let s = s.trim_end_matches('-').to_string();
    (!s.is_empty()).then_some(s)
}

fn title(t: &str, fallback: &str) -> String {
    let t: String = t.trim().chars().take(200).collect();
    if t.is_empty() {
        fallback.to_string()
    } else {
        t
    }
}

struct Source {
    news: Option<Vec<flux::News>>,
    pages: Option<Vec<flux::Page>>,
    credits: Option<Vec<(u32, i64)>>,
}

async fn source(st: &AppState, realm_id: &str) -> ApiResult<Source> {
    let (_, pools) = realm(st, realm_id)?;
    Ok(Source {
        news: flux::news(&pools.read).await.map_err(unavailable)?,
        pages: flux::pages(&pools.read).await.map_err(unavailable)?,
        credits: flux::credits(&pools.read).await.map_err(unavailable)?,
    })
}

#[derive(Serialize, ToSchema)]
pub struct FluxCount {
    /// In FluxCP; `null` if the table does not exist.
    found: Option<u32>,
    /// Not imported yet.
    new: u32,
}

#[derive(Serialize, ToSchema)]
pub struct FluxPages {
    found: Option<u32>,
    new: u32,
    /// Slugs that already exist in MidgardCP; these pages are skipped.
    taken: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct FluxCredits {
    /// Game accounts with a positive balance; `null` if the table does not exist.
    accounts: Option<u32>,
    /// Sum of all balances.
    total: i64,
    /// Game accounts not staged yet.
    new_accounts: u32,
    /// Of the new ones, how many are linked to a web account (booked at once).
    linked: u32,
}

#[derive(Serialize, ToSchema)]
pub struct FluxPreview {
    news: FluxCount,
    pages: FluxPages,
    credits: FluxCredits,
}

/// What an import from FluxCP would take over (administrators only).
#[utoipa::path(get, path = "/admin/realms/{realm}/import/fluxcp", tag = "admin", operation_id = "fluxcp_preview",
    params(("realm" = String, Path, description = "Realm id")),
    responses((status = OK, body = FluxPreview, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Not an administrator"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such realm"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn preview(
    State(st): State<AppState>,
    s: Staff,
    Path(realm_id): Path<String>,
) -> ApiResult<Json<FluxPreview>> {
    admin_only(&s)?;
    let src = source(&st, &realm_id).await?;
    let done_news = fluxcp::imported(&st.pg, &realm_id, "news").await?;
    let done_pages = fluxcp::imported(&st.pg, &realm_id, "page").await?;
    let staged = fluxcp::staged(&st.pg, &realm_id).await?;
    let mut taken = Vec::new();
    let mut new_pages = 0;
    for p in src.pages.iter().flatten() {
        if done_pages.contains(&p.id.to_string()) {
            continue;
        }
        match slug(&p.path) {
            Some(s) if content::page(&st.pg, &s, false).await?.is_some() => taken.push(s),
            Some(_) => new_pages += 1,
            None => {}
        }
    }
    let mut new_accounts = 0;
    let mut linked = 0;
    for (a, _) in src.credits.iter().flatten() {
        if !staged.contains(&(*a as i32)) {
            new_accounts += 1;
            if midgard_store::staff::owner_of(&st.pg, &realm_id, *a as i32)
                .await?
                .is_some()
            {
                linked += 1;
            }
        }
    }
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    Ok(Json(FluxPreview {
        news: FluxCount {
            found: src.news.as_ref().map(|n| count(n.len())),
            new: count(
                src.news
                    .iter()
                    .flatten()
                    .filter(|n| !done_news.contains(&n.id.to_string()))
                    .count(),
            ),
        },
        pages: FluxPages {
            found: src.pages.as_ref().map(|p| count(p.len())),
            new: new_pages,
            taken,
        },
        credits: FluxCredits {
            accounts: src.credits.as_ref().map(|c| count(c.len())),
            total: src.credits.iter().flatten().map(|(_, b)| b).sum(),
            new_accounts,
            linked,
        },
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct FluxImport {
    #[serde(default)]
    news: bool,
    #[serde(default)]
    pages: bool,
    #[serde(default)]
    credits: bool,
    /// Show the news on every realm instead of only this one (one FluxCP for several realms).
    #[serde(default)]
    news_all_realms: bool,
}

#[derive(Serialize, ToSchema)]
pub struct FluxResult {
    news: u32,
    pages: u32,
    /// Pages left out because the slug exists or the text is too long.
    pages_skipped: Vec<String>,
    /// News left out because the text is too long (FluxCP ids).
    news_skipped: Vec<i64>,
    /// Game accounts whose balance was staged now.
    credit_accounts: u32,
    /// Web accounts that got their credits now.
    booked_accounts: u32,
    /// Credits booked now.
    booked_credits: i64,
}

/// Takes over FluxCP news, pages and credit balances (administrators only); repeated runs add only what is new.
#[utoipa::path(post, path = "/admin/realms/{realm}/import/fluxcp", tag = "admin", operation_id = "fluxcp_import",
    params(("realm" = String, Path, description = "Realm id")),
    request_body = FluxImport,
    responses((status = OK, body = FluxResult, description = "Imported"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Not an administrator"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such realm"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database not reachable")))]
pub async fn import(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(realm_id): Path<String>,
    Json(b): Json<FluxImport>,
) -> ApiResult<Json<FluxResult>> {
    admin_only(&s)?;
    let src = source(&st, &realm_id).await?;
    let me = s.auth.account.id;
    let mut r = FluxResult {
        news: 0,
        pages: 0,
        pages_skipped: Vec::new(),
        news_skipped: Vec::new(),
        credit_accounts: 0,
        booked_accounts: 0,
        booked_credits: 0,
    };

    if b.news {
        let done = fluxcp::imported(&st.pg, &realm_id, "news").await?;
        let when = format_description!("[year]-[month]-[day]T[hour]:[minute]:[second]");
        for n in src.news.iter().flatten() {
            if done.contains(&n.id.to_string()) {
                continue;
            }
            let mut md = crate::html2md::to_markdown(&n.body);
            let link = n.link.trim();
            if (link.starts_with("https://") || link.starts_with("http://"))
                && !link.contains([' ', '<', '>'])
            {
                md.push_str(&format!("\n\n<{link}>"));
            }
            if md.chars().count() > 100_000 {
                r.news_skipped.push(n.id);
                continue;
            }
            let input = news::NewsInput {
                title: title(&n.title, "FluxCP"),
                body_html: super::news::render(&md),
                body_md: md,
                realm_id: (!b.news_all_realms).then(|| realm_id.clone()),
                pinned: false,
                published: true,
                published_at: n
                    .created
                    .as_deref()
                    .and_then(|c| PrimitiveDateTime::parse(c, when).ok())
                    .map(PrimitiveDateTime::assume_utc),
            };
            let id = news::create(&st.pg, &input, me).await?;
            fluxcp::remember(
                &st.pg,
                &realm_id,
                "news",
                &n.id.to_string(),
                &id.to_string(),
            )
            .await?;
            r.news += 1;
        }
    }

    if b.pages {
        let done = fluxcp::imported(&st.pg, &realm_id, "page").await?;
        for p in src.pages.iter().flatten() {
            if done.contains(&p.id.to_string()) {
                continue;
            }
            let Some(s) = slug(&p.path) else { continue };
            let md = crate::html2md::to_markdown(&p.body);
            if content::page(&st.pg, &s, false).await?.is_some() || md.chars().count() > 200_000 {
                r.pages_skipped.push(s);
                continue;
            }
            let html = super::news::render(&md);
            content::save_page(
                &st.pg,
                &s,
                &title(&p.title, &s),
                &md,
                &html,
                true,
                false,
                0,
                me,
            )
            .await?;
            fluxcp::remember(&st.pg, &realm_id, "page", &p.id.to_string(), &s).await?;
            r.pages += 1;
        }
    }

    if b.credits {
        let balances: Vec<(i32, i64)> = src
            .credits
            .iter()
            .flatten()
            .filter_map(|(a, bal)| Some((i32::try_from(*a).ok()?, *bal)))
            .collect();
        r.credit_accounts =
            u32::try_from(fluxcp::stage(&st.pg, &realm_id, &balances).await?).unwrap_or(u32::MAX);
        for (game_account, owner) in fluxcp::claimable(&st.pg, &realm_id).await? {
            if let Some(n) = fluxcp::claim(&st.pg, &realm_id, game_account, owner).await? {
                r.booked_accounts += 1;
                r.booked_credits += n;
            }
        }
    }

    audit(
        &st,
        &s,
        "import.fluxcp",
        &realm_id,
        Some(&realm_id),
        ip,
        json!({
            "news": r.news, "pages": r.pages, "pages_skipped": r.pages_skipped, "news_skipped": r.news_skipped,
            "credit_accounts": r.credit_accounts, "booked_accounts": r.booked_accounts, "booked_credits": r.booked_credits,
        }),
    )
    .await?;
    Ok(Json(r))
}

#[cfg(test)]
mod tests {
    #[test]
    fn fluxcp_paths_become_slugs() {
        assert_eq!(super::slug("rules").as_deref(), Some("rules"));
        assert_eq!(
            super::slug(" Server Rules/2024 ").as_deref(),
            Some("server-rules-2024")
        );
        assert_eq!(super::slug("Über uns!").as_deref(), Some("ueber-uns"));
        assert_eq!(super::slug("--").as_deref(), None);
        assert_eq!(super::slug(&"a".repeat(80)).map(|s| s.len()), Some(64));
    }
}
