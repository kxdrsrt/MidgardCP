//! Theme engine (docs/08 §3): presets (`themes/*.json` built in, more under `<data_dir>/themes/`), the active theme
//! with staff overrides (`site_setting` key `theme`), a logo and a heading font. The browser loads the result as
//! `/theme.css`. Every value is checked character by character (colours `#rrggbb` or `oklch(…)`, radius in rem/px,
//! fonts from a fixed list of local font stacks), so the stylesheet can never carry other CSS.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::admin::{Staff, audit};
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const KEY: &str = "theme";
const ERR: &str = "application/problem+json";
/// Prefix of the upload routes (body limit in `app.rs`).
pub const UPLOAD_PREFIX: &str = "/api/v1/admin/theme/";
pub const UPLOAD_MAX_BYTES: usize = 8 * 1024 * 1024;
const FONT_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Colour tokens a theme sets (frontend/src/theme/tokens.css).
pub const TOKENS: &[&str] = &[
    "bg-canvas",
    "bg-surface",
    "bg-surface-raised",
    "bg-overlay",
    "text-primary",
    "text-secondary",
    "text-muted",
    "text-on-accent",
    "accent-primary",
    "accent-primary-hover",
    "accent-ink",
    "accent-secondary",
    "success",
    "warning",
    "danger",
    "info",
    "border-subtle",
    "border-strong",
    "ring-color",
    "rank-gold",
    "rank-silver",
    "rank-bronze",
];

/// Font choices: local font stacks and fonts MidgardCP ships itself (no font hotlinks); a heading font can be
/// uploaded on top.
pub const FONTS: &[(&str, &str)] = &[
    ("system", "ui-sans-serif, system-ui, sans-serif"),
    // Shipped in frontend/public/fonts (SIL OFL), declared in index.css; for headings.
    (
        "cinzel",
        "\"Cinzel\", \"Trajan Pro\", ui-serif, Georgia, serif",
    ),
    (
        "rounded",
        "ui-rounded, \"SF Pro Rounded\", \"Nunito\", system-ui, sans-serif",
    ),
    (
        "serif",
        "ui-serif, \"New York\", \"Iowan Old Style\", Georgia, serif",
    ),
    (
        "condensed",
        "\"Avenir Next Condensed\", \"Roboto Condensed\", \"Arial Narrow\", system-ui, sans-serif",
    ),
    ("mono", "ui-monospace, SFMono-Regular, Menlo, monospace"),
];

const BUILT_IN: &[&str] = &[
    include_str!("../../../../themes/midgard.json"),
    include_str!("../../../../themes/ember.json"),
];

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub radius: String,
    pub font_heading: String,
    pub font_body: String,
    /// Dark appearance (also the base for light).
    pub dark: BTreeMap<String, String>,
    /// Light appearance.
    pub light: BTreeMap<String, String>,
    /// Shipped with MidgardCP (`themes/`), not from `<data_dir>/themes/`.
    #[serde(default)]
    pub built_in: bool,
}

/// What staff choose: a preset plus overrides.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct ThemeBody {
    /// Preset id; unknown or empty = `midgard`.
    #[serde(default)]
    pub preset: String,
    /// Token overrides for the dark appearance.
    #[serde(default)]
    pub dark: BTreeMap<String, String>,
    #[serde(default)]
    pub light: BTreeMap<String, String>,
    /// `0.5rem`, `8px` (0–2 rem); `null` = the preset's.
    #[serde(default)]
    pub radius: Option<String>,
    /// Font id from `fonts`; `null` = the preset's.
    #[serde(default)]
    pub font_heading: Option<String>,
    #[serde(default)]
    pub font_body: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    body: ThemeBody,
    /// Files under `<data_dir>/assets/site/`.
    logo: Option<String>,
    font: Option<String>,
}

fn color_ok(v: &str) -> bool {
    if let Some(hex) = v.strip_prefix('#') {
        return hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    let Some(inner) = v.strip_prefix("oklch(").and_then(|r| r.strip_suffix(')')) else {
        return false;
    };
    let (main, alpha) = match inner.split_once('/') {
        Some((m, a)) => (m, Some(a.trim())),
        None => (inner, None),
    };
    let num = |s: &str| {
        let s = s.strip_suffix('%').unwrap_or(s);
        !s.is_empty() && s.len() <= 8 && s.parse::<f64>().is_ok_and(|n| n.is_finite() && n >= 0.0)
    };
    let parts: Vec<&str> = main.split_whitespace().collect();
    parts.len() == 3 && parts.iter().all(|p| num(p)) && alpha.is_none_or(num)
}

fn radius_ok(v: &str) -> bool {
    let (n, max) = match (v.strip_suffix("rem"), v.strip_suffix("px")) {
        (Some(n), _) => (n, 2.0),
        (None, Some(n)) => (n, 32.0),
        _ => return false,
    };
    n.len() <= 6 && n.parse::<f64>().is_ok_and(|x| (0.0..=max).contains(&x))
}

/// Extra letter spacing for headings in this font (added to the default tightening).
fn heading_tracking(id: &str) -> &'static str {
    match id {
        "cinzel" => "0.04em",
        _ => "0em",
    }
}

fn font_stack(id: &str) -> Option<&'static str> {
    FONTS.iter().find(|(f, _)| *f == id).map(|(_, s)| *s)
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn tokens_ok(m: &BTreeMap<String, String>) -> Result<(), &'static str> {
    for (k, v) in m {
        if !TOKENS.contains(&k.as_str()) {
            return Err("theme_token_unknown");
        }
        if !color_ok(v) {
            return Err("theme_color_invalid");
        }
    }
    Ok(())
}

fn preset_ok(p: &Preset) -> bool {
    id_ok(&p.id)
        && p.name.chars().count() <= 60
        && radius_ok(&p.radius)
        && font_stack(&p.font_heading).is_some()
        && font_stack(&p.font_body).is_some()
        && tokens_ok(&p.dark).is_ok()
        && tokens_ok(&p.light).is_ok()
}

/// Built-in presets, then valid files from `<data_dir>/themes/*.json` (an id that exists already is skipped).
pub fn presets(data_dir: &std::path::Path) -> Vec<Preset> {
    let mut out: Vec<Preset> = BUILT_IN
        .iter()
        .filter_map(|s| serde_json::from_str::<Preset>(s).ok())
        .map(|p| Preset {
            built_in: true,
            ..p
        })
        .collect();
    let mut files: Vec<_> = std::fs::read_dir(data_dir.join("themes"))
        .map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).collect())
        .unwrap_or_default();
    files.sort();
    for f in files {
        if f.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let p = std::fs::read(&f)
            .ok()
            .and_then(|b| serde_json::from_slice::<Preset>(&b).ok())
            .filter(preset_ok);
        match p {
            Some(p) if !out.iter().any(|o| o.id == p.id) => out.push(Preset {
                built_in: false,
                ..p
            }),
            _ => tracing::warn!(
                "theme preset {} skipped (invalid or duplicate id)",
                f.display()
            ),
        }
    }
    out
}

async fn stored(st: &AppState) -> ApiResult<Stored> {
    Ok(midgard_store::site::get(&st.pg, KEY)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

async fn save(st: &AppState, s: &Staff, doc: &Stored) -> ApiResult<()> {
    let value = serde_json::to_value(doc)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    midgard_store::site::set(&st.pg, KEY, &value, s.auth.account.id).await?;
    Ok(())
}

fn media(file: &str) -> String {
    format!("/media/site/{file}")
}

/// The stylesheet for a stored theme (presets and stored values are validated again: a hand-edited database row or
/// preset file cannot inject CSS either).
fn css(presets: &[Preset], doc: &Stored) -> String {
    let base = presets
        .iter()
        .find(|p| p.id == doc.body.preset)
        .or_else(|| presets.iter().find(|p| p.id == "midgard"))
        .or(presets.first());
    let mut out = String::from("/* MidgardCP theme (Staff → Theme); generated, do not edit */\n");
    let Some(base) = base else { return out };
    let block = |preset: &BTreeMap<String, String>, over: &BTreeMap<String, String>| {
        let mut s = String::new();
        for t in TOKENS {
            let v = over
                .get(*t)
                .filter(|v| color_ok(v))
                .or_else(|| preset.get(*t).filter(|v| color_ok(v)));
            if let Some(v) = v {
                let _ = writeln!(s, "  --{t}: {v};");
            }
        }
        s
    };
    let radius = doc
        .body
        .radius
        .as_deref()
        .filter(|r| radius_ok(r))
        .unwrap_or(&base.radius);
    let stack = |chosen: &Option<String>, preset: &str| {
        chosen
            .as_deref()
            .and_then(font_stack)
            .or_else(|| font_stack(preset))
            .unwrap_or(FONTS[0].1)
    };
    let heading = stack(&doc.body.font_heading, &base.font_heading);
    let heading_id = doc
        .body
        .font_heading
        .as_deref()
        .filter(|f| font_stack(f).is_some())
        .unwrap_or(&base.font_heading);
    let body = stack(&doc.body.font_body, &base.font_body);
    let custom_font = doc.font.as_deref().filter(|f| site_file_ok(f));
    if let Some(f) = custom_font {
        let _ = write!(
            out,
            "@font-face {{\n  font-family: \"MidgardHeading\";\n  src: url(\"{}\") format(\"woff2\");\n  font-display: swap;\n}}\n",
            media(f)
        );
    }
    let _ = write!(
        out,
        ":root:root,\n:root.dark {{\n{}  --radius: {radius};\n  --font-heading: {}{heading};\n  --font-body: {body};\n  --heading-tracking: {};\n}}\n",
        block(&base.dark, &doc.body.dark),
        if custom_font.is_some() {
            "\"MidgardHeading\", "
        } else {
            ""
        },
        // An uploaded font is used as drawn.
        if custom_font.is_some() {
            "0em"
        } else {
            heading_tracking(heading_id)
        }
    );
    let _ = write!(
        out,
        ":root.light {{\n{}}}\n",
        block(&base.light, &doc.body.light)
    );
    out.push_str(
        "@media (prefers-contrast: more) {\n  :root:root,\n  :root.dark,\n  :root.light {\n    --text-muted: var(--text-secondary);\n    --border-subtle: var(--border-strong);\n  }\n}\n",
    );
    out
}

/// `logo-<digits>.png` or `font-<digits>.woff2`.
pub fn site_file_ok(file: &str) -> bool {
    let digits = |n: &str| !n.is_empty() && n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit());
    file.strip_prefix("logo-")
        .and_then(|f| f.strip_suffix(".png"))
        .is_some_and(digits)
        || file
            .strip_prefix("font-")
            .and_then(|f| f.strip_suffix(".woff2"))
            .is_some_and(digits)
}

/// FNV-1a of the stylesheet: its ETag, and the `?v=` of the link in the page (a CDN that overrides `Cache-Control`
/// would otherwise keep serving a changed theme to returning visitors).
fn css_hash(body: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in body.bytes() {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Version string of the active theme for the `<link>` in the page.
pub async fn version(st: &AppState) -> String {
    let doc = stored(st).await.unwrap_or_default();
    let presets = presets(&st.api.config.server.data_dir);
    format!("{:016x}", css_hash(&css(&presets, &doc)))
}

/// `/theme.css`: the active theme. Revalidated on every load (ETag), so a change shows on the next page view.
pub async fn stylesheet(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let doc = stored(&st).await.unwrap_or_default();
    let presets = presets(&st.api.config.server.data_dir);
    let body = css(&presets, &doc);
    let etag = format!("\"{:016x}\"", css_hash(&body));
    let fresh = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    let mut res = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Body::from(body).into_response()
    };
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/css; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    res
}

/// The logo URL for the site view (`null` without logo).
pub async fn logo_url(st: &AppState) -> Option<String> {
    stored(st).await.ok()?.logo.as_deref().map(media)
}

#[derive(Serialize, ToSchema)]
pub struct FontChoice {
    id: String,
    stack: String,
    /// Extra heading letter spacing (`0.04em` for Cinzel).
    tracking: String,
}

#[derive(Serialize, ToSchema)]
pub struct ThemeAdmin {
    current: ThemeBody,
    presets: Vec<Preset>,
    /// Colour tokens a theme may set.
    tokens: Vec<String>,
    fonts: Vec<FontChoice>,
    logo_url: Option<String>,
    /// The uploaded heading font, or `null`.
    font_url: Option<String>,
}

/// Presets, the active choice and the uploads.
#[utoipa::path(get, path = "/admin/theme", tag = "admin", operation_id = "theme_settings",
    responses((status = OK, body = ThemeAdmin, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn settings(State(st): State<AppState>, s: Staff) -> ApiResult<Json<ThemeAdmin>> {
    s.need("site.manage")?;
    let doc = stored(&st).await?;
    Ok(Json(ThemeAdmin {
        current: ThemeBody {
            preset: if doc.body.preset.is_empty() {
                "midgard".into()
            } else {
                doc.body.preset.clone()
            },
            ..doc.body.clone()
        },
        presets: presets(&st.api.config.server.data_dir),
        tokens: TOKENS.iter().map(|t| (*t).to_string()).collect(),
        fonts: FONTS
            .iter()
            .map(|(id, stack)| FontChoice {
                id: (*id).into(),
                stack: (*stack).into(),
                tracking: heading_tracking(id).into(),
            })
            .collect(),
        logo_url: doc.logo.as_deref().map(media),
        font_url: doc.font.as_deref().map(media),
    }))
}

/// Saves the preset and overrides; every page uses it from the next load on.
#[utoipa::path(put, path = "/admin/theme", tag = "admin", operation_id = "theme_save", request_body = ThemeBody,
    responses((status = NO_CONTENT, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`theme_preset_unknown`, `theme_token_unknown`, `theme_color_invalid`, `theme_radius_invalid` or `theme_font_unknown`")))]
pub async fn save_settings(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(body): Json<ThemeBody>,
) -> ApiResult<StatusCode> {
    s.need("site.manage")?;
    if !presets(&st.api.config.server.data_dir)
        .iter()
        .any(|p| p.id == body.preset)
    {
        return Err(ApiError::bad("theme_preset_unknown"));
    }
    tokens_ok(&body.dark).map_err(ApiError::bad)?;
    tokens_ok(&body.light).map_err(ApiError::bad)?;
    if body.radius.as_deref().is_some_and(|r| !radius_ok(r)) {
        return Err(ApiError::bad("theme_radius_invalid"));
    }
    if [&body.font_heading, &body.font_body]
        .iter()
        .any(|f| f.as_deref().is_some_and(|f| font_stack(f).is_none()))
    {
        return Err(ApiError::bad("theme_font_unknown"));
    }
    let mut doc = stored(&st).await?;
    let detail = json!({ "preset": body.preset, "overrides": body.dark.len() + body.light.len() });
    doc.body = body;
    save(&st, &s, &doc).await?;
    audit(&st, &s, "site.theme_saved", KEY, None, ip, detail).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct UploadView {
    url: String,
}

/// Logo → PNG that fits into 512×512 (transparent background kept).
fn process_logo(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4000);
    limits.max_image_height = Some(4000);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    if !matches!(
        reader.format(),
        Some(
            image::ImageFormat::Png
                | image::ImageFormat::Jpeg
                | image::ImageFormat::WebP
                | image::ImageFormat::Gif
        )
    ) {
        return None;
    }
    let img = reader.decode().ok()?;
    let img = if img.width() > 512 || img.height() > 512 {
        img.resize(512, 512, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let mut out = Vec::new();
    img.to_rgba8()
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .ok()?;
    Some(out)
}

async fn store_file(st: &AppState, prefix: &str, ext: &str, bytes: &[u8]) -> ApiResult<String> {
    let dir = st.api.config.server.data_dir.join("assets").join("site");
    let file = format!(
        "{prefix}-{}.{ext}",
        time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000
    );
    let io = |_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage");
    tokio::fs::create_dir_all(&dir).await.map_err(io)?;
    tokio::fs::write(dir.join(&file), bytes).await.map_err(io)?;
    Ok(file)
}

async fn remove_file(st: &AppState, file: Option<String>) {
    if let Some(f) = file.filter(|f| site_file_ok(f)) {
        let path = st
            .api
            .config
            .server
            .data_dir
            .join("assets")
            .join("site")
            .join(f);
        let _ = tokio::fs::remove_file(path).await;
    }
}

/// Uploads the logo (PNG, JPEG, WebP or GIF up to 8 MiB; stored as PNG within 512×512). It shows in the header and
/// as the browser tab icon.
#[utoipa::path(post, path = "/admin/theme/logo", tag = "admin", operation_id = "theme_logo_upload",
    request_body(content = Vec<u8>, content_type = "image/*", description = "The image file"),
    responses((status = OK, body = UploadView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = PAYLOAD_TOO_LARGE, body = Problem, content_type = ERR, description = "More than 8 MiB"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`image_invalid`")))]
pub async fn upload_logo(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    body: Body,
) -> ApiResult<Json<UploadView>> {
    s.need("site.manage")?;
    let bytes = axum::body::to_bytes(body, UPLOAD_MAX_BYTES)
        .await
        .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large"))?;
    let png = tokio::task::spawn_blocking(move || process_logo(&bytes))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| ApiError::bad("image_invalid"))?;
    let file = store_file(&st, "logo", "png", &png).await?;
    let mut doc = stored(&st).await?;
    let old = doc.logo.replace(file.clone());
    save(&st, &s, &doc).await?;
    remove_file(&st, old).await;
    audit(
        &st,
        &s,
        "site.logo_uploaded",
        KEY,
        None,
        ip,
        json!({ "bytes": png.len() }),
    )
    .await?;
    Ok(Json(UploadView { url: media(&file) }))
}

/// Uploads the heading font (WOFF2 up to 2 MiB). Use a font whose licence allows web use.
#[utoipa::path(post, path = "/admin/theme/font", tag = "admin", operation_id = "theme_font_upload",
    request_body(content = Vec<u8>, content_type = "font/woff2", description = "The font file"),
    responses((status = OK, body = UploadView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = PAYLOAD_TOO_LARGE, body = Problem, content_type = ERR, description = "`font_too_large`: more than 2 MiB"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`font_invalid`: not WOFF2")))]
pub async fn upload_font(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    body: Body,
) -> ApiResult<Json<UploadView>> {
    s.need("site.manage")?;
    let bytes = axum::body::to_bytes(body, FONT_MAX_BYTES)
        .await
        .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "font_too_large"))?;
    if !bytes.starts_with(b"wOF2") {
        return Err(ApiError::bad("font_invalid"));
    }
    let file = store_file(&st, "font", "woff2", &bytes).await?;
    let mut doc = stored(&st).await?;
    let old = doc.font.replace(file.clone());
    save(&st, &s, &doc).await?;
    remove_file(&st, old).await;
    audit(
        &st,
        &s,
        "site.font_uploaded",
        KEY,
        None,
        ip,
        json!({ "bytes": bytes.len() }),
    )
    .await?;
    Ok(Json(UploadView { url: media(&file) }))
}

/// Removes the logo (the MidgardCP mark shows again).
#[utoipa::path(delete, path = "/admin/theme/logo", tag = "admin", operation_id = "theme_logo_delete",
    responses((status = NO_CONTENT, description = "Removed"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn delete_logo(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
) -> ApiResult<StatusCode> {
    s.need("site.manage")?;
    let mut doc = stored(&st).await?;
    let old = doc.logo.take();
    save(&st, &s, &doc).await?;
    remove_file(&st, old).await;
    audit(&st, &s, "site.logo_removed", KEY, None, ip, json!({})).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes the heading font (the chosen font stack applies again).
#[utoipa::path(delete, path = "/admin/theme/font", tag = "admin", operation_id = "theme_font_delete",
    responses((status = NO_CONTENT, description = "Removed"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn delete_font(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
) -> ApiResult<StatusCode> {
    s.need("site.manage")?;
    let mut doc = stored(&st).await?;
    let old = doc.font.take();
    save(&st, &s, &doc).await?;
    remove_file(&st, old).await;
    audit(&st, &s, "site.font_removed", KEY, None, ip, json!({})).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_checked_strictly() {
        for ok in [
            "#a1b2c3",
            "oklch(0.8 0.14 75)",
            "oklch(80% 0.14 75)",
            "oklch(0.12 0.01 260 / 0.7)",
        ] {
            assert!(color_ok(ok), "{ok}");
        }
        for bad in [
            "red",
            "#abc",
            "oklch(0.8 0.14)",
            "oklch(0.8 0.14 75); } body { display: none",
            "oklch(0.8 0.14 75) url(x)",
            "oklch(-1 0 0)",
            "oklch(1e999 0 0)",
        ] {
            assert!(!color_ok(bad), "{bad}");
        }
        assert!(radius_ok("0.5rem") && radius_ok("8px") && !radius_ok("3rem") && !radius_ok("1em"));
    }

    #[test]
    fn built_in_presets_are_valid_and_complete() {
        let all = presets(std::path::Path::new("/nonexistent"));
        assert_eq!(
            all.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["midgard", "ember"]
        );
        for p in &all {
            assert!(preset_ok(p), "{}", p.id);
            for t in TOKENS {
                assert!(
                    p.dark.contains_key(*t) && p.light.contains_key(*t),
                    "{} lacks {t}",
                    p.id
                );
            }
        }
    }

    #[test]
    fn stylesheet_applies_overrides_and_skips_bad_values() {
        let all = presets(std::path::Path::new("/nonexistent"));
        let mut doc = Stored::default();
        doc.body.preset = "ember".into();
        doc.body
            .dark
            .insert("accent-primary".into(), "#ff0000".into());
        doc.body
            .light
            .insert("accent-primary".into(), "red; } * { x: y".into());
        doc.font = Some("font-1.woff2".into());
        let css = css(&all, &doc);
        assert!(css.contains("--accent-primary: #ff0000;"), "{css}");
        assert!(
            css.contains("--accent-primary: oklch(0.56 0.2 35);"),
            "the bad light value falls back to the preset"
        );
        assert!(!css.contains("x: y"));
        assert!(css.contains("--font-heading: \"MidgardHeading\", \"Cinzel\""));
        assert!(css.contains("url(\"/media/site/font-1.woff2\")"));
        assert!(
            css.contains("--heading-tracking: 0em;"),
            "an uploaded font is used as drawn"
        );
        doc.font = None;
        assert!(
            super::css(&all, &doc).contains("--heading-tracking: 0.04em;"),
            "Ember's Cinzel headings get air"
        );
    }
}
