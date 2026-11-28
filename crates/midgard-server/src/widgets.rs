//! Widgets for other websites (module `widgets`, docs/07-ecosystem.md §5): `/embed/status`, `/embed/news`,
//! `/embed/rankings` – small server-rendered HTML pages for an `<iframe>`, without JavaScript, cookies or forms, in the
//! site's theme. Anyone may frame them unless `public.embed_origins` names the sites (`frame-ancestors`); the same list
//! opens the public JSON API to those sites' browsers (CORS, see `cors_origin`). Data comes from the same handlers as
//! the web API, so caches and the GM filter apply.

use std::fmt::Write as _;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::AppState;
use crate::launcher::{DE, DEFAULTS, EN, Words, esc, excerpt, german, shown_state};

pub const PATH: &str = "/embed/{kind}";

#[derive(Deserialize)]
pub struct WidgetQuery {
    realm: Option<String>,
    lang: Option<String>,
    /// `dark` (default) or `light`.
    appearance: Option<String>,
    /// News: 1–10 (default 5). Rankings: 1–20 (default 10).
    limit: Option<u32>,
    /// Rankings: `base` (default), `job`, `zeny`, `pvp`, `mvp` or `guild`.
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// The browser `Origin` that may read the public API, if any: everyone (`*`) when `embed_origins` is empty, else the
/// listed origin itself. `None` for same-origin and unlisted sites.
pub fn cors_origin(allowed: &[String], origin: &str, own: &str) -> Option<String> {
    let origin = origin.trim_end_matches('/');
    if origin == own.trim_end_matches('/') || origin == "null" {
        return None;
    }
    if allowed.is_empty() {
        Some("*".into())
    } else {
        allowed
            .iter()
            .any(|a| a == origin)
            .then(|| origin.to_string())
    }
}

/// Public read-only API paths (below `/api/v1`) that other sites may read. Nothing that needs a session.
pub fn cors_path(path: &str) -> bool {
    const OPEN: &[&str] = &[
        "/site",
        "/status",
        "/realms",
        "/news",
        "/pages",
        "/downloads",
        "/seasons",
        "/classes",
        "/assets",
        "/shop",
        "/donations",
    ];
    OPEN.iter()
        .any(|p| path == *p || path.strip_prefix(p).is_some_and(|r| r.starts_with('/')))
}

fn policy(allowed: &[String]) -> String {
    let ancestors = if allowed.is_empty() {
        "*".to_string()
    } else {
        let mut a = vec!["'self'".to_string()];
        a.extend(
            allowed
                .iter()
                .filter(|o| crate::launcher::ancestor_ok(o))
                .cloned(),
        );
        a.join(" ")
    };
    format!(
        "default-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; base-uri 'none'; \
         form-action 'none'; frame-ancestors {ancestors}"
    )
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

struct More {
    rank_title: [&'static str; 6],
    level: &'static str,
    members: &'static str,
    nobody: &'static str,
    more: &'static str,
}

const DE_MORE: More = More {
    rank_title: [
        "Top Base-Level",
        "Top Job-Level",
        "Reichste Spieler",
        "Top PvP",
        "Top MVP",
        "Top Gilden",
    ],
    level: "Lv.",
    members: "Mitglieder",
    nobody: "Noch niemand.",
    more: "Alle ansehen",
};

const EN_MORE: More = More {
    rank_title: [
        "Top base level",
        "Top job level",
        "Richest players",
        "Top PvP",
        "Top MVP",
        "Top guilds",
    ],
    level: "Lv.",
    members: "members",
    nobody: "Nobody yet.",
    more: "See all",
};

const KINDS: [&str; 6] = ["base", "job", "zeny", "pvp", "mvp", "guild"];

/// `GET /embed/{status|news|rankings}`: 404 while the module is off, for unknown widgets or realms.
pub async fn page(
    State(st): State<AppState>,
    Path(kind): Path<String>,
    Query(q): Query<WidgetQuery>,
    headers: HeaderMap,
) -> Response {
    if !crate::api::features::effective(&st)
        .await
        .is_ok_and(|f| f.widgets)
    {
        return not_found();
    }
    let cfg = &st.api.config;
    let realm = match q.realm.as_deref() {
        Some(id) => cfg.realms.iter().find(|r| r.enabled && r.id == id),
        None => cfg.realms.iter().find(|r| r.enabled),
    };
    let Some(realm) = realm else {
        return not_found();
    };
    let de = german(q.lang.as_deref(), &headers);
    let (w, m) = if de { (&DE, &DE_MORE) } else { (&EN, &EN_MORE) };
    let base = st.api.public_url().trim_end_matches('/').to_string();
    let light = q.appearance.as_deref() == Some("light");

    let mut body = String::with_capacity(4096);
    let (title, refresh) = match kind.as_str() {
        "status" => (status(&st, realm, w, &mut body).await, 60),
        "news" => {
            let limit = i64::from(q.limit.unwrap_or(5).clamp(1, 10));
            (news(&st, realm, w, de, limit, &base, &mut body).await, 300)
        }
        "rankings" => {
            let which = q.kind.as_deref().unwrap_or("base");
            let Some(i) = KINDS.iter().position(|k| *k == which) else {
                return not_found();
            };
            let limit = q.limit.unwrap_or(10).clamp(1, 20);
            match rankings(&st, realm, i, limit, m, &base, &mut body).await {
                Some(t) => (t, 300),
                None => return not_found(),
            }
        }
        _ => return not_found(),
    };

    let lang = if de { "de" } else { "en" };
    let mut h = String::with_capacity(body.len() + 4096);
    let _ = write!(
        h,
        "<!doctype html><html lang=\"{lang}\" class=\"{}\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta http-equiv=\"refresh\" content=\"{refresh}\">\
         <title>{}</title><style>{DEFAULTS}</style><link rel=\"stylesheet\" href=\"/theme.css\"><style>{STYLE}</style>\
         </head><body><main><h1><a href=\"{base}/\" target=\"_blank\" rel=\"noopener\">{}</a><span>{}</span></h1>{body}\
         </main></body></html>",
        if light { "light" } else { "dark" },
        esc(&title),
        esc(&title),
        esc(&realm.name),
    );

    let mut res = (StatusCode::OK, h).into_response();
    let hd = res.headers_mut();
    hd.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    hd.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=30"),
    );
    if let Ok(v) = HeaderValue::from_str(&policy(&cfg.public.embed_origins)) {
        hd.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    hd.insert(header::VARY, HeaderValue::from_static("Accept-Language"));
    res
}

async fn status(
    st: &AppState,
    realm: &midgard_core::RealmConfig,
    w: &Words,
    h: &mut String,
) -> String {
    let s = st
        .api
        .status
        .snapshot()
        .into_iter()
        .find(|s| s.id == realm.id);
    let (state, players, peak) = s.as_ref().map_or(("unknown", None, None), |s| {
        (s.state.as_str(), s.players, s.peak_24h)
    });
    let state = shown_state(state, players);
    let word = match state {
        "online" => w.online,
        "degraded" => w.degraded,
        "offline" => w.offline,
        _ => w.unknown,
    };
    let _ = write!(
        h,
        "<section class=\"status\"><span class=\"dot {state}\" aria-hidden=\"true\"></span><span class=\"state\">{word}</span>"
    );
    if let Some(n) = players.filter(|_| state != "offline") {
        let _ = write!(h, "<span class=\"players\"><b>{n}</b> {}</span>", w.players);
    }
    if let Some(p) = peak {
        let _ = write!(h, "<span class=\"muted\">{} {p}</span>", w.peak);
    }
    h.push_str("</section>");
    let tz = crate::woe::zone(realm.timezone.as_deref());
    let castles = crate::api::public::castles(State(st.clone()), Path(realm.id.clone()))
        .await
        .ok()
        .and_then(|j| serde_json::to_value(j.0).ok());
    if let Some(session) = castles.as_ref().and_then(|c| c.pointer("/woe/sessions/0")) {
        let at = |k: &str| {
            session
                .get(k)
                .and_then(Value::as_str)
                .and_then(|t| t.parse::<jiff::Timestamp>().ok())
                .map(|t| t.to_zoned_datetime(tz.clone()))
        };
        if let (Some(start), Some(end)) = (at("next_start"), at("next_end")) {
            let live = session
                .get("live")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let day = w.days[start.weekday().to_sunday_zero_offset() as usize];
            let _ = write!(
                h,
                "<section class=\"row{}\"><span>{}</span><b>{day} {:02}:{:02}–{:02}:{:02}</b></section>",
                if live { " live" } else { "" },
                if live { w.woe_live } else { w.woe_next },
                start.hour(),
                start.minute(),
                end.hour(),
                end.minute()
            );
        }
    }
    let site = crate::api::site::site(State(st.clone()))
        .await
        .ok()
        .and_then(|j| serde_json::to_value(j.0).ok());
    site.as_ref()
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("MidgardCP")
        .to_string()
}

async fn news(
    st: &AppState,
    realm: &midgard_core::RealmConfig,
    w: &Words,
    de: bool,
    limit: i64,
    base: &str,
    h: &mut String,
) -> String {
    let tz = crate::woe::zone(realm.timezone.as_deref());
    let rows = midgard_store::news::published(&st.pg, Some(&realm.id), 0, limit)
        .await
        .map(|(_, rows)| rows)
        .unwrap_or_default();
    h.push_str("<section class=\"list\">");
    if rows.is_empty() {
        let _ = write!(h, "<p class=\"muted\">{}</p>", w.no_news);
    }
    for n in &rows {
        let date = n
            .published_at
            .map(|t| {
                let z = jiff::Timestamp::from_second(t.unix_timestamp())
                    .unwrap_or_default()
                    .to_zoned_datetime(tz.clone());
                if de {
                    format!("{:02}.{:02}.{}", z.day(), z.month(), z.year())
                } else {
                    format!("{}-{:02}-{:02}", z.year(), z.month(), z.day())
                }
            })
            .unwrap_or_default();
        let _ = write!(
            h,
            "<article><time>{date}</time><h2><a href=\"{base}/news/{id}\" target=\"_blank\" rel=\"noopener\">{}</a></h2>\
             <p>{}</p></article>",
            esc(&n.title),
            excerpt(&n.body_html, 140),
            id = n.id
        );
    }
    h.push_str("</section>");
    w.news.to_string()
}

async fn rankings(
    st: &AppState,
    realm: &midgard_core::RealmConfig,
    which: usize,
    limit: u32,
    m: &More,
    base: &str,
    h: &mut String,
) -> Option<String> {
    let realm_id = realm.id.clone();
    let page = if KINDS[which] == "guild" {
        let q = serde_json::from_value(json!({ "limit": limit })).ok()?;
        let j =
            crate::api::public::guild_ranking(State(st.clone()), Path(realm_id.clone()), Query(q))
                .await
                .ok()?;
        serde_json::to_value(j.0).ok()?
    } else {
        let q = serde_json::from_value(json!({ "limit": limit })).ok()?;
        let j = crate::api::public::char_ranking(
            State(st.clone()),
            Path((realm_id.clone(), KINDS[which].to_string())),
            Query(q),
        )
        .await
        .ok()?;
        serde_json::to_value(j.0).ok()?
    };
    let entries = page
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let text = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_i64).unwrap_or_default();
    h.push_str("<ol class=\"rank\">");
    if entries.is_empty() {
        let _ = write!(h, "<li class=\"muted\">{}</li>", m.nobody);
    }
    for e in entries.iter().take(limit as usize) {
        let (sub, value) = if KINDS[which] == "guild" {
            (
                format!(
                    "{} {} · {} {}",
                    m.level,
                    num(e, "level"),
                    num(e, "members"),
                    m.members
                ),
                String::new(),
            )
        } else {
            let value = match KINDS[which] {
                "base" | "job" => String::new(),
                "zeny" => group(num(e, "value")),
                _ => num(e, "value").to_string(),
            };
            (
                format!(
                    "{} · {} {}/{}",
                    text(e, "class_name"),
                    m.level,
                    num(e, "base_level"),
                    num(e, "job_level")
                ),
                value,
            )
        };
        let _ = write!(
            h,
            "<li><span class=\"n\">{}</span><span class=\"who\"><b>{}</b><small>{}</small></span><span class=\"v\">{}</span></li>",
            num(e, "rank"),
            esc(&text(e, "name")),
            esc(&sub),
            esc(&value)
        );
    }
    let _ = write!(
        h,
        "</ol><p class=\"more\"><a href=\"{base}/rankings\" target=\"_blank\" rel=\"noopener\">{} →</a></p>",
        m.more
    );
    Some(m.rank_title[which].to_string())
}

/// 1234567 → "1 234 567" (narrow no-break spaces, readable in every language).
fn group(n: i64) -> String {
    let s = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

const STYLE: &str = "*{box-sizing:border-box}html{color-scheme:dark}html.light{color-scheme:light}\
body{margin:0;background:transparent;color:var(--text-primary);font:14px/1.45 var(--font-body);-webkit-font-smoothing:antialiased}\
main{background:var(--bg-surface);border:1px solid var(--border-subtle);border-radius:var(--radius);padding:12px 14px}\
h1{display:flex;align-items:baseline;justify-content:space-between;gap:8px;margin:0 0 8px;\
font:600 15px/1.2 var(--font-heading);letter-spacing:var(--heading-tracking,0)}\
h1 a{color:var(--text-primary)}h1 span{color:var(--text-muted);font:12px/1 var(--font-body)}\
section{margin-top:6px}.status{display:flex;flex-wrap:wrap;align-items:center;gap:4px 12px}.state{font-weight:600}\
.dot{width:10px;height:10px;border-radius:50%;background:var(--text-muted)}\
.dot.online{background:var(--success);box-shadow:0 0 8px var(--success)}.dot.degraded{background:var(--warning)}\
.dot.offline{background:var(--danger)}.players b{color:var(--accent-ink);font-variant-numeric:tabular-nums}\
.muted{color:var(--text-muted);font-size:12px;margin:0}\
.row{display:flex;justify-content:space-between;gap:10px;padding-top:6px;border-top:1px solid var(--border-subtle)}\
.row span{color:var(--text-secondary)}.row.live span{color:var(--accent-ink);font-weight:600}\
article{padding:7px 0;border-top:1px solid var(--border-subtle)}article:first-child{border-top:0;padding-top:0}\
time{color:var(--text-muted);font-size:11px}h2{margin:1px 0 2px;font-size:14px}article p{margin:0;color:var(--text-secondary);font-size:13px}\
ol{list-style:none;margin:0;padding:0}ol li{display:flex;align-items:center;gap:10px;padding:5px 0;border-top:1px solid var(--border-subtle)}\
ol li:first-child{border-top:0}.n{width:1.6em;text-align:right;color:var(--text-muted);font-variant-numeric:tabular-nums}\
ol li:nth-child(-n+3) .n{color:var(--accent-ink);font-weight:700}.who{display:grid;flex:1;min-width:0}\
.who b,.who small{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.who small{color:var(--text-muted);font-size:12px}\
.v{font-variant-numeric:tabular-nums;color:var(--text-secondary)}.more{margin:8px 0 0;font-size:12px}\
a{color:var(--accent-ink);text-decoration:none}a:hover{text-decoration:underline}";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cors_only_for_listed_sites_or_everyone() {
        let own = "https://cp.example.org";
        assert_eq!(
            cors_origin(&[], "https://fan.example", own).as_deref(),
            Some("*")
        );
        assert_eq!(
            cors_origin(&[], own, own),
            None,
            "same origin needs no CORS"
        );
        assert_eq!(cors_origin(&[], "null", own), None);
        let list = vec!["https://example.org".to_string()];
        assert_eq!(
            cors_origin(&list, "https://example.org", own).as_deref(),
            Some("https://example.org")
        );
        assert_eq!(cors_origin(&list, "https://example.org.evil.io", own), None);
        assert_eq!(cors_origin(&list, "http://example.org", own), None);
    }

    #[test]
    fn cors_paths_are_public_ones() {
        for open in [
            "/site",
            "/status",
            "/realms/hr/rankings/base",
            "/news/3",
            "/shop",
        ] {
            assert!(cors_path(open), "{open}");
        }
        for closed in [
            "/me",
            "/me/shop",
            "/admin/accounts",
            "/auth/session",
            "/attachments/x",
            "/sitemap",
            "/newsx",
        ] {
            assert!(!cors_path(closed), "{closed}");
        }
    }

    #[test]
    fn frame_policy_everyone_or_the_list() {
        assert!(policy(&[]).ends_with("frame-ancestors *"));
        assert!(
            policy(&["https://example.org".into()])
                .ends_with("frame-ancestors 'self' https://example.org")
        );
    }

    #[test]
    fn zeny_is_grouped() {
        assert_eq!(group(1_234_567), "1\u{202f}234\u{202f}567");
        assert_eq!(group(999), "999");
        assert_eq!(group(-1000), "-1\u{202f}000");
    }
}
