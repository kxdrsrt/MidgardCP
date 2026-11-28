//! The web frontend (`frontend/dist`), embedded into the binary (docs/01-architecture.md, docs/09-deployment.md).
//!
//! - Vite's hashed files under `/assets/` are cached for a year (`immutable`), everything else is revalidated
//!   with an ETag.
//! - `scripts/compress.mjs` writes `.br`/`.gz` next to compressible files; they are sent when the browser accepts
//!   them, so nothing is compressed per request.
//! - Paths without a file extension get `index.html` (client-side routing); unknown files are 404.
//! - Without a built frontend (`cargo build` before `pnpm build`) the root shows a short hint.

use axum::body::Body;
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
pub async fn serve(method: Method, uri: Uri, headers: HeaderMap) -> Response {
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
    respond(name, file, &headers, method == Method::HEAD)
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
