//! The web frontend (`frontend/dist`), embedded into the binary (docs/01-architecture.md, docs/09-deployment.md).
//!
//! - Vite's hashed files under `/assets/` are cached for a year (`immutable`), everything else is revalidated
//!   with an ETag.
//! - `scripts/compress.mjs` writes `.br`/`.gz` next to compressible files; they are sent when the browser accepts
//!   them, so nothing is compressed per request.
//! - Paths without a file extension get `index.html` (client-side routing); unknown files are 404.
//! - Without a built frontend (`cargo build` before `pnpm build`) the root shows a short hint.

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::{EmbeddedFile, RustEmbed};

#[derive(RustEmbed)]
#[folder = "../../frontend/dist/"]
#[allow_missing = true]
struct Dist;

const IMMUTABLE: &str = "public, max-age=31536000, immutable";
const REVALIDATE: &str = "no-cache";

/// Fallback handler for every route the API does not own.
pub async fn serve(
    State(st): State<crate::app::AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (name, file) = match Dist::get(path).filter(|_| !path.is_empty()) {
        Some(f) => (path, f),
        None if is_page(path) => match Dist::get("index.html") {
            Some(f) => ("index.html", f),
            None => return no_frontend(),
        },
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    if name == "index.html"
        && let Ok(html) = std::str::from_utf8(&file.data)
    {
        let meta = head_meta(&st, uri.path()).await;
        return page(&with_head(html, &meta), &headers, method == Method::HEAD);
    }
    respond(name, file, &headers, method == Method::HEAD)
}

/// The site's identity for the page head: link previews (Discord, Telegram, …) read these tags, not the app.
struct Head {
    /// The server's name (`og:site_name`); the title can name the page, too.
    site_name: String,
    title: String,
    description: String,
    url: String,
    image: Option<String>,
    theme_version: String,
    /// The `/api/v1/site` answer, so the first paint already has the server's name, links and features.
    site_json: Option<String>,
    /// Umami script path, website id and this site's address (`[public] umami_*`).
    umami: Option<(String, String, String)>,
}

async fn head_meta(st: &crate::app::AppState, path: &str) -> Head {
    let site = crate::api::site::page_meta(st).await;
    let base = st.api.public_url();
    let abs = |u: &str| {
        if u.starts_with("http://") || u.starts_with("https://") {
            u.to_string()
        } else {
            format!("{base}{u}")
        }
    };
    let title = if site.name.trim().is_empty() {
        "MidgardCP".to_string()
    } else {
        site.name.trim().to_string()
    };
    let mut description = if site.tagline.trim().is_empty() {
        format!("{title}: server status, rankings, news, downloads and your account.")
    } else {
        site.tagline.trim().to_string()
    };
    let site_name = title.clone();
    // Own preview of a page: the owner's text, else the built-in one ("<server> – <page>"). Everything else keeps the
    // server's name and tagline.
    let key = path.trim_end_matches('/');
    let mut title = title;
    if let Some((_, name, text)) = crate::api::site::PREVIEW_PAGES
        .iter()
        .find(|(p, _, _)| *p == key)
    {
        title = format!("{site_name} – {name}");
        description = (*text).to_string();
        if let Some(own) = site.previews.get(key) {
            if !own.title().is_empty() {
                title = own.title().to_string();
            }
            if !own.description().is_empty() {
                description = own.description().to_string();
            }
        }
    } else if let Some(slug) = key.strip_prefix("/p/")
        && let Ok(Some(page_title)) =
            sqlx::query_scalar::<_, String>("SELECT title FROM page WHERE slug = $1 AND published")
                .bind(slug)
                .fetch_optional(&st.pg)
                .await
    {
        title = format!("{site_name} – {page_title}");
    }
    let image = st
        .api
        .config
        .server
        .preview_image_url
        .clone()
        .or_else(|| site.hero_url.as_deref().map(abs))
        .or_else(|| site.logo_url.as_deref().map(abs));
    Head {
        site_name,
        title,
        description,
        url: format!("{base}{path}"),
        image,
        theme_version: crate::api::theme::version(st).await,
        site_json: crate::api::site::site(State(st.clone()))
            .await
            .ok()
            .and_then(|j| serde_json::to_string(&j.0).ok()),
        umami: st
            .api
            .config
            .public
            .umami_script
            .clone()
            .zip(st.api.config.public.umami_website_id.clone())
            .map(|(script, id)| (script, id, base.to_string())),
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Replaces the static `<title>` by the title and the Open Graph / Twitter tags.
fn with_head(html: &str, h: &Head) -> String {
    let title = esc(&h.title);
    let site = esc(&h.site_name);
    let desc = esc(&h.description);
    let url = esc(&h.url);
    let mut tags = format!(
        "<title>{title}</title>\n    <meta name=\"description\" content=\"{desc}\" />\n    \
         <meta property=\"og:type\" content=\"website\" />\n    \
         <meta property=\"og:site_name\" content=\"{site}\" />\n    \
         <meta property=\"og:title\" content=\"{title}\" />\n    \
         <meta property=\"og:description\" content=\"{desc}\" />\n    \
         <meta property=\"og:url\" content=\"{url}\" />"
    );
    match h.image.as_deref() {
        Some(img) => tags.push_str(&format!(
            "\n    <meta property=\"og:image\" content=\"{img}\" />\n    \
             <meta name=\"twitter:card\" content=\"summary_large_image\" />\n    \
             <meta name=\"twitter:image\" content=\"{img}\" />",
            img = esc(img)
        )),
        None => tags.push_str("\n    <meta name=\"twitter:card\" content=\"summary\" />"),
    }
    if let Some(json) = &h.site_json {
        // A data block (not run, so the policy does not matter); `<` is escaped so no text can close the element.
        tags.push_str(&format!(
            "\n    <script id=\"site-data\" type=\"application/json\">{}</script>",
            json.replace('<', "\\u003c")
        ));
    }
    if let Some((script, id, base)) = &h.umami {
        // Query and fragment stay out: they can carry sign-in and payment tokens.
        tags.push_str(&format!(
            "\n    <script defer src=\"{}\" data-website-id=\"{}\" data-host-url=\"{}\" data-exclude-search=\"true\" \
             data-exclude-hash=\"true\" data-do-not-track=\"true\"></script>",
            esc(script),
            esc(id),
            esc(base)
        ));
    }
    html.replacen("<title>MidgardCP</title>", &tags, 1)
        .replacen(
            "href=\"/theme.css\"",
            &format!("href=\"/theme.css?v={}\"", esc(&h.theme_version)),
            1,
        )
}

/// A page built per request: revalidated with an ETag of its content, sent uncompressed (it is small).
fn page(html: &str, req: &HeaderMap, head: bool) -> Response {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in html.bytes() {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    let etag = format!("\"{hash:016x}\"");
    let res = Response::builder()
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, REVALIDATE)
        .header(header::ETAG, &etag);
    let fresh = req
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    if fresh {
        return res
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())
            .expect("valid response");
    }
    let body = if head {
        Body::empty()
    } else {
        Body::from(html.to_owned())
    };
    res.header(header::CONTENT_LENGTH, html.len())
        .body(body)
        .expect("valid response")
}

/// A client-side route: no file extension in the last segment.
fn is_page(path: &str) -> bool {
    !path.starts_with("assets/") && !path.rsplit('/').next().unwrap_or("").contains('.')
}

fn respond(name: &str, file: EmbeddedFile, req: &HeaderMap, head: bool) -> Response {
    let etag = format!("\"{}\"", hex(&file.metadata.sha256_hash()[..16]));
    let cache = if name.starts_with("assets/") {
        IMMUTABLE
    } else {
        REVALIDATE
    };
    let mut res = Response::builder()
        .header(header::CONTENT_TYPE, file.metadata.mimetype())
        .header(header::CACHE_CONTROL, cache)
        .header(header::ETAG, &etag)
        .header(header::VARY, "Accept-Encoding");
    // The launcher preview in Staff → Modules is a sandboxed frame (origin `null`): its font request is cross-origin
    if name.starts_with("fonts/") {
        res = res.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
    }

    let not_modified = req
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    if not_modified {
        return res
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())
            .expect("valid response");
    }

    let mut body = file.data;
    for (enc, ext) in [("br", "br"), ("gzip", "gz")] {
        if accepts(req, enc)
            && let Some(c) = Dist::get(&format!("{name}.{ext}"))
        {
            res = res.header(header::CONTENT_ENCODING, enc);
            body = c.data;
            break;
        }
    }
    res = res.header(header::CONTENT_LENGTH, body.len());
    let body = if head {
        Body::empty()
    } else {
        Body::from(body.into_owned())
    };
    res.body(body).expect("valid response")
}

fn accepts(req: &HeaderMap, encoding: &str) -> bool {
    req.get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|part| {
            let mut it = part.split(';');
            let name = it.next().unwrap_or("").trim();
            let refused = it.any(|p| matches!(p.trim(), "q=0" | "q=0.0" | "q=0.00" | "q=0.000"));
            name.eq_ignore_ascii_case(encoding) && !refused
        })
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn no_frontend() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"))],
        "MidgardCP: the web frontend is not part of this build. Run `pnpm --dir frontend build` and rebuild, \
         or use the release image.\n",
    )
        .into_response()
}

/// The app's policy; `img_origin` is the asset bucket (`[assets.s3]`, checked as an origin when the config loads).
pub fn content_security_policy(img_origin: Option<&str>) -> HeaderValue {
    let extra = img_origin.map(|o| format!(" {o}")).unwrap_or_default();
    HeaderValue::from_str(&format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self'{extra} data: blob:; \
         connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'self'"
    ))
    .unwrap_or_else(|_| content_security_policy(None))
}

/// Headers for every response (docs/04-security.md §5). `style-src 'unsafe-inline'`: Radix sets style attributes.
pub fn security_headers(csp: HeaderValue) -> [(header::HeaderName, HeaderValue); 5] {
    [
        (header::CONTENT_SECURITY_POLICY, csp),
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
        (
            header::REFERRER_POLICY,
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        ),
        (
            header::X_FRAME_OPTIONS,
            HeaderValue::from_static("SAMEORIGIN"),
        ),
        (
            header::HeaderName::from_static("permissions-policy"),
            HeaderValue::from_static("camera=(), microphone=(), geolocation=(), payment=()"),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_and_files() {
        assert!(is_page(""));
        assert!(is_page("me/accounts"));
        assert!(is_page("verify"));
        assert!(!is_page("assets/index-abc.js"));
        assert!(!is_page("assets/chunk"));
        assert!(!is_page("robots.txt"));
    }

    #[test]
    fn head_gets_title_and_link_preview_tags() {
        let h = Head {
            site_name: "Burning \"RO\"".into(),
            title: "Burning \"RO\"".into(),
            description: "One <web> account".into(),
            url: "https://cp.test/online".into(),
            image: Some("https://cp.test/media/site/og.jpg".into()),
            theme_version: "abc123".into(),
            site_json: None,
            umami: None,
        };
        let out = with_head(
            "<head><title>MidgardCP</title><link rel=\"stylesheet\" href=\"/theme.css\" /></head>",
            &h,
        );
        assert!(out.contains("href=\"/theme.css?v=abc123\""));
        assert!(out.contains("<title>Burning &quot;RO&quot;</title>"));
        assert!(out.contains(r#"property="og:image" content="https://cp.test/media/site/og.jpg""#));
        assert!(out.contains(r#"content="One &lt;web&gt; account""#));
        assert!(out.contains("summary_large_image"));
        assert!(!out.contains("<title>MidgardCP"));
        assert!(!out.contains("data-website-id"));
        let counted = with_head(
            "<title>MidgardCP</title>",
            &Head {
                umami: Some((
                    "/_u/script.js".into(),
                    "id\"1".into(),
                    "https://cp.test".into(),
                )),
                image: None,
                site_name: String::new(),
                title: String::new(),
                description: String::new(),
                url: String::new(),
                theme_version: String::new(),
                site_json: None,
            },
        );
        assert!(counted.contains(
            r#"src="/_u/script.js" data-website-id="id&quot;1" data-host-url="https://cp.test""#
        ));
        assert!(counted.contains(r#"data-exclude-search="true" data-exclude-hash="true""#));
        let none = with_head("<title>MidgardCP</title>", &Head { image: None, ..h });
        assert!(none.contains(r#"content="summary""#));
        assert!(!none.contains("og:image"));
    }

    #[test]
    fn accept_encoding_with_quality() {
        let h = |v: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::ACCEPT_ENCODING, HeaderValue::from_str(v).unwrap());
            m
        };
        assert!(accepts(&h("gzip, deflate, br, zstd"), "br"));
        assert!(accepts(&h("gzip;q=1.0, br;q=0.5"), "br"));
        assert!(!accepts(&h("gzip, br;q=0"), "br"));
        assert!(!accepts(&h("gzip"), "br"));
        assert!(!accepts(&HeaderMap::new(), "gzip"));
    }
}
