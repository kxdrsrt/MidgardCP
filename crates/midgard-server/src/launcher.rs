//! `/launcher?realm=<id>&lang=<de|en>` (module `launcher`, docs/07-ecosystem.md §3): a small page for game launchers.
//! OpenThorPatcher shows its `news_url` in `<iframe sandbox="allow-scripts allow-popups">` – no same origin, so no
//! cookies, storage or API calls: the page is plain server-rendered HTML without JavaScript, refreshes itself every
//! minute, takes the site's theme colours, and may be framed by the patcher window (`frame-ancestors`). Status, WoE and
//! news come from the same handlers as the web API.

use std::fmt::Write as _;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::Value;

use crate::app::AppState;

pub const PATH: &str = "/launcher";

/// The OpenThorPatcher window: Tauri serves its pages from these origins (macOS/Linux, Windows).
const PATCHER_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];
const NEWS: i64 = 5;
const EXCERPT: usize = 180;

#[derive(Deserialize)]
pub struct LauncherQuery {
    realm: Option<String>,
    lang: Option<String>,
}

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Text of sanitised HTML (entities kept, so it stays escaped), shortened at a word.
pub(crate) fn excerpt(html: &str, max: usize) -> String {
    let mut text = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => {
                tag = true;
                text.push(' ');
            }
            '>' => tag = false,
            c if !tag => text.push(c),
            _ => {}
        }
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let mut cut: String = text.chars().take(max).collect();
    if let Some(i) = cut.rfind(' ') {
        cut.truncate(i);
    }
    // Never end inside an entity (`&am`).
    if let Some(i) = cut.rfind('&')
        && !cut[i..].contains(';')
    {
        cut.truncate(i);
    }
    format!("{}…", cut.trim_end())
}

/// Only plain origins go into the policy (no spaces, quotes or `;`).
pub(crate) fn ancestor_ok(o: &str) -> bool {
    !o.is_empty()
        && o.len() <= 200
        && o.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".:/-*".contains(&b))
}

fn policy(extra: &[String]) -> String {
    let mut ancestors = vec!["'self'".to_string()];
    ancestors.extend(PATCHER_ORIGINS.iter().map(|o| (*o).to_string()));
    ancestors.extend(extra.iter().filter(|o| ancestor_ok(o)).cloned());
    format!(
        "default-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; base-uri 'none'; \
         form-action 'none'; frame-ancestors {}",
        ancestors.join(" ")
    )
}

pub(crate) struct Words {
    pub(crate) online: &'static str,
    pub(crate) degraded: &'static str,
    pub(crate) offline: &'static str,
    pub(crate) unknown: &'static str,
    pub(crate) players: &'static str,
    pub(crate) peak: &'static str,
    pub(crate) woe_next: &'static str,
    pub(crate) woe_live: &'static str,
    pub(crate) news: &'static str,
    pub(crate) no_news: &'static str,
    pub(crate) website: &'static str,
    pub(crate) vote: &'static str,
    pub(crate) days: [&'static str; 7],
}

pub(crate) const DE: Words = Words {
    online: "Online",
    degraded: "Teilweise erreichbar",
    offline: "Offline",
    unknown: "Status unbekannt",
    players: "Spieler online",
    peak: "Höchststand 24 h",
    woe_next: "Nächste WoE",
    woe_live: "WoE läuft jetzt",
    news: "Neuigkeiten",
    no_news: "Noch keine Neuigkeiten.",
    website: "Website",
    vote: "Voten",
    days: ["So", "Mo", "Di", "Mi", "Do", "Fr", "Sa"],
};

pub(crate) const EN: Words = Words {
    online: "Online",
    degraded: "Partly reachable",
    offline: "Offline",
    unknown: "Status unknown",
    players: "players online",
    peak: "24 h peak",
    woe_next: "Next WoE",
    woe_live: "WoE is on now",
    news: "News",
    no_news: "No news yet.",
    website: "Website",
    vote: "Vote",
    days: ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"],
};

pub(crate) fn german(q: Option<&str>, headers: &HeaderMap) -> bool {
    match q {
        Some(l) => l.eq_ignore_ascii_case("de"),
        None => headers
            .get(header::ACCEPT_LANGUAGE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .is_some_and(|first| first.trim().to_ascii_lowercase().starts_with("de")),
    }
}

/// Without ports to check the state is `unknown`; players online still prove the server is up.
pub(crate) fn shown_state(state: &str, players: Option<u32>) -> &str {
    if state == "unknown" && players.is_some_and(|n| n > 0) {
        "online"
    } else {
        state
    }
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

/// `GET /launcher`: 404 while the module is off or the realm is unknown.
pub async fn page(
    State(st): State<AppState>,
    Query(q): Query<LauncherQuery>,
    headers: HeaderMap,
) -> Response {
    if !crate::api::features::effective(&st)
        .await
        .is_ok_and(|f| f.launcher)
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
    let w = if de { &DE } else { &EN };
    let base = st.api.public_url().trim_end_matches('/').to_string();
    let tz = crate::woe::zone(realm.timezone.as_deref());

    let site = crate::api::site::site(State(st.clone()))
        .await
        .ok()
        .and_then(|j| serde_json::to_value(j.0).ok())
        .unwrap_or(Value::Null);
    let text = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let site_name = text(&site, "name");
    let status = st
        .api
        .status
        .snapshot()
        .into_iter()
        .find(|s| s.id == realm.id);
    let castles = crate::api::public::castles(State(st.clone()), Path(realm.id.clone()))
        .await
        .ok()
        .and_then(|j| serde_json::to_value(j.0).ok());
    let news = midgard_store::news::published(&st.pg, Some(&realm.id), 0, NEWS)
        .await
        .map(|(_, rows)| rows)
        .unwrap_or_default();

    let mut h = String::with_capacity(8 * 1024);
    let lang = if de { "de" } else { "en" };
    let _ = write!(
        h,
        "<!doctype html><html lang=\"{lang}\" class=\"dark\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta http-equiv=\"refresh\" content=\"60\">\
         <title>{} – {}</title><style>{DEFAULTS}</style><link rel=\"stylesheet\" href=\"/theme.css\"><style>{STYLE}</style>\
         </head><body><header>",
        esc(&site_name),
        esc(&realm.name)
    );
    if let Some(logo) = site.get("logo_url").and_then(Value::as_str) {
        let _ = write!(h, "<img class=\"logo\" src=\"{}\" alt=\"\">", esc(logo));
    }
    let _ = write!(
        h,
        "<div><h1>{}</h1><p class=\"realm\">{}</p></div></header><main>",
        esc(&site_name),
        esc(&realm.name)
    );

    // Status: dot, words, players, 24 h peak.
    let (state, players, peak) = status.as_ref().map_or(("unknown", None, None), |s| {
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
        let _ = write!(h, "<span class=\"peak\">{} {p}</span>", w.peak);
    }
    h.push_str("</section>");

    // The running or next WoE (Euphy's controller only).
    if let Some(session) = castles
        .as_ref()
        .and_then(|c| c.pointer("/woe/sessions/0"))
        .cloned()
    {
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
            let label = if live { w.woe_live } else { w.woe_next };
            let _ = write!(
                h,
                "<section class=\"woe{}\"><span>{label}</span><b>{day} {:02}:{:02}–{:02}:{:02}</b></section>",
                if live { " live" } else { "" },
                start.hour(),
                start.minute(),
                end.hour(),
                end.minute()
            );
        }
    }

    // News: title, date, excerpt; the article opens on the website.
    let _ = write!(h, "<section class=\"news\"><h2>{}</h2>", w.news);
    if news.is_empty() {
        let _ = write!(h, "<p class=\"empty\">{}</p>", w.no_news);
    }
    for n in &news {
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
            "<article><time>{date}</time><h3><a href=\"{base}/news/{id}\" target=\"_blank\" rel=\"noopener\">{}</a></h3>\
             <p>{}</p></article>",
            esc(&n.title),
            excerpt(&n.body_html, EXCERPT),
            id = n.id
        );
    }
    h.push_str("</section></main><footer>");
    let _ = write!(
        h,
        "<a href=\"{base}/\" target=\"_blank\" rel=\"noopener\">{}</a>",
        w.website
    );
    if site.pointer("/features/vote").and_then(Value::as_bool) == Some(true) {
        let _ = write!(
            h,
            "<a href=\"{base}/me/vote\" target=\"_blank\" rel=\"noopener\">{}</a>",
            w.vote
        );
    }
    for link in site
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (label, url) = (text(link, "label"), text(link, "url"));
        if url.starts_with("https://") || url.starts_with("http://") {
            let _ = write!(
                h,
                "<a href=\"{}\" target=\"_blank\" rel=\"noopener\">{}</a>",
                esc(&url),
                esc(&label)
            );
        }
    }
    h.push_str(
        "<a href=\"https://github.com/kxdrsrt\" target=\"_blank\" rel=\"noopener\">Made by Chuu</a></footer></body></html>",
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
    if let Ok(v) = HeaderValue::from_str(&policy(&cfg.public.launcher_frame_ancestors)) {
        hd.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    hd.insert(header::VARY, HeaderValue::from_static("Accept-Language"));
    res
}

/// The default Midgard tokens (dark), so the page looks right before and without `/theme.css`.
pub(crate) const DEFAULTS: &str = ":root{--bg-canvas:oklch(0.16 0.012 260);--bg-surface:oklch(0.205 0.014 260);\
--bg-surface-raised:oklch(0.25 0.016 260);--text-primary:oklch(0.95 0.01 250);--text-secondary:oklch(0.82 0.015 250);\
--text-muted:oklch(0.66 0.02 255);--accent-primary:oklch(0.80 0.14 75);--accent-ink:oklch(0.80 0.14 75);\
--success:oklch(0.72 0.15 150);--warning:oklch(0.80 0.15 85);--danger:oklch(0.65 0.2 25);\
--border-subtle:oklch(0.30 0.015 260);--radius:0.625rem;--font-heading:ui-sans-serif,system-ui,sans-serif;\
--font-body:ui-sans-serif,system-ui,sans-serif}\
@font-face{font-family:\"Cinzel\";src:url(\"/fonts/cinzel.woff2\") format(\"woff2\");font-weight:400 900;font-display:swap}";

const STYLE: &str = "*{box-sizing:border-box}html{color-scheme:dark}\
body{margin:0;padding:14px 16px;background:var(--bg-canvas);color:var(--text-primary);font:14px/1.45 var(--font-body);\
-webkit-font-smoothing:antialiased}\
header{display:flex;align-items:center;gap:10px;margin-bottom:12px}.logo{width:36px;height:36px;object-fit:contain}\
h1{margin:0;font:600 18px/1.1 var(--font-heading);letter-spacing:var(--heading-tracking,0)}\
.realm{margin:2px 0 0;color:var(--text-muted);font-size:12px}\
section{background:var(--bg-surface);border:1px solid var(--border-subtle);border-radius:var(--radius);padding:10px 12px;\
margin-bottom:10px}\
.status{display:flex;flex-wrap:wrap;align-items:center;gap:6px 14px}.state{font-weight:600}\
.dot{width:10px;height:10px;border-radius:50%;background:var(--text-muted)}\
.dot.online{background:var(--success);box-shadow:0 0 8px var(--success)}.dot.degraded{background:var(--warning)}\
.dot.offline{background:var(--danger)}.players b{color:var(--accent-ink);font-variant-numeric:tabular-nums}\
.peak{color:var(--text-muted);font-size:12px}\
.woe{display:flex;justify-content:space-between;gap:10px}.woe span{color:var(--text-secondary)}\
.woe.live{border-color:var(--accent-primary)}.woe.live span{color:var(--accent-ink);font-weight:600}\
h2{margin:0 0 6px;font:600 13px/1.2 var(--font-heading);letter-spacing:var(--heading-tracking,0);text-transform:uppercase;\
color:var(--text-secondary)}\
article{padding:8px 0;border-top:1px solid var(--border-subtle)}article:first-of-type{border-top:0;padding-top:2px}\
time{color:var(--text-muted);font-size:11px}h3{margin:1px 0 3px;font-size:14px}\
article p,.empty{margin:0;color:var(--text-secondary);font-size:13px}\
a{color:var(--accent-ink);text-decoration:none}a:hover{text-decoration:underline}\
footer{display:flex;flex-wrap:wrap;gap:6px 14px;padding:2px 2px 0;font-size:13px}";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped_and_excerpts_stay_escaped() {
        assert_eq!(
            esc("<b a=\"x\">'&'</b>"),
            "&lt;b a=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/b&gt;"
        );
        assert_eq!(
            excerpt("<p>Hello <b>there</b></p><p>world</p>", 100),
            "Hello there world"
        );
        let long = format!("<p>{}</p>", "word ".repeat(80));
        let short = excerpt(&long, 30);
        assert!(
            short.ends_with('…') && short.chars().count() <= 31,
            "{short}"
        );
        assert_eq!(excerpt("<p>Tom &amp; Jerry</p>", 7), "Tom…");
        assert!(!excerpt("<p>x &lt;script&gt;</p>", 100).contains('<'));
    }

    #[test]
    fn players_online_mean_online() {
        assert_eq!(shown_state("unknown", Some(51)), "online");
        assert_eq!(shown_state("unknown", Some(0)), "unknown");
        assert_eq!(shown_state("unknown", None), "unknown");
        assert_eq!(shown_state("offline", Some(3)), "offline");
        assert_eq!(shown_state("degraded", Some(3)), "degraded");
    }

    #[test]
    fn only_plain_origins_join_the_frame_policy() {
        let p = policy(&[
            "https://launcher.example.org".into(),
            "x; script-src *".into(),
            "'unsafe-inline'".into(),
        ]);
        assert!(p.ends_with("frame-ancestors 'self' tauri://localhost http://tauri.localhost https://tauri.localhost https://launcher.example.org"), "{p}");
    }
}
