//! Landing page: site settings (name, tagline, banner, links, highlights, about text) and realm facts (game mode,
//! rates from the realm's rAthena configuration). Editing needs `site.manage` (administrators by default).
//!
//! The banner is decoded and re-encoded on the server (JPEG, at most 2400 px wide): nothing of the upload is served
//! as is, metadata is dropped, and the file name carries a timestamp so it can be cached forever.

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;

use super::admin::{Staff, audit};
use super::news::render;
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
const KEY: &str = "site";
/// Upload limit for the banner (the body limit middleware allows this path to this size).
pub const HERO_MAX_BYTES: usize = 8 * 1024 * 1024;
pub const HERO_PATH: &str = "/api/v1/admin/site/hero";

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SiteLink {
    label: String,
    /// `https://…`, `http://…` or a path on this site.
    url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Highlight {
    title: String,
    text: String,
}

/// The pages that get their own link preview (Discord, Telegram, … read the page head): path, name, description.
pub const PREVIEW_PAGES: &[(&str, &str, &str)] = &[
    (
        "/info",
        "Server Info",
        "Rates, commands, special maps and prices of both servers, side by side.",
    ),
    (
        "/online",
        "Who's Online",
        "Who is playing right now, server by server.",
    ),
    (
        "/rankings",
        "Rankings & WoE",
        "Rankings and War of Emperium of every server.",
    ),
    ("/market", "Market", "What the player shops sell right now."),
    (
        "/database",
        "DB",
        "Items, monsters and maps of the servers.",
    ),
    (
        "/downloads",
        "Download",
        "Download the game client and the patcher.",
    ),
    ("/news", "News", "News, patch notes and events."),
    ("/seasons", "Seasons", "Seasons and their results."),
    ("/shop", "Shop", "The web shop."),
    ("/donate", "Donate", "Support the server."),
    ("/login", "Sign in", "Sign in to your master account."),
    (
        "/register",
        "Create a master account",
        "One account for the game, the forum and the control panel.",
    ),
];

/// What a page's link preview says instead of the defaults (empty = default).
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Preview {
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
}

/// The defaults the preview texts start from (shown as placeholders in the settings).
#[derive(Serialize, Deserialize, ToSchema)]
pub struct PreviewDefault {
    path: String,
    /// The page's name; the preview title is "<server name> – <name>".
    name: String,
    description: String,
}

/// Stored document (Postgres `site_setting`, key `site`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    name: String,
    tagline: String,
    about_md: String,
    about_html: String,
    links: Vec<SiteLink>,
    highlights: Vec<Highlight>,
    /// File under `<data_dir>/assets/site/`.
    hero: Option<String>,
    /// Link preview texts by page path (see [`PREVIEW_PAGES`]).
    previews: std::collections::BTreeMap<String, Preview>,
}

#[derive(Serialize, ToSchema)]
pub struct RatesView {
    /// rAthena units: 100 = 1x.
    base_exp: u32,
    job_exp: u32,
    drop_common: u32,
    drop_equip: u32,
    drop_card: u32,
    drop_mvp: u32,
}

#[derive(Serialize, ToSchema)]
pub struct RealmFacts {
    id: String,
    name: String,
    /// `renewal`, `pre-renewal`, or `null` if unknown.
    mode: Option<String>,
    /// From the realm's `conf/battle_athena.conf` and imports; `null` without realm data.
    rates: Option<RatesView>,
}

#[derive(Serialize, ToSchema)]
pub struct SiteView {
    /// Server name; empty = not set (the UI shows "MidgardCP").
    name: String,
    tagline: String,
    /// Sanitised HTML.
    about_html: String,
    links: Vec<SiteLink>,
    highlights: Vec<Highlight>,
    /// `/media/site/hero-<time>.jpg`, or `null`.
    hero_url: Option<String>,
    /// `/media/site/logo-<time>.png` (Staff → Theme), or `null`: header mark and browser tab icon.
    logo_url: Option<String>,
    /// Character pictures are drawn (`preview.zrenderer_url` is set).
    character_pictures: bool,
    /// Optional modules that are on (menu entries and pages).
    features: super::features::FeaturesView,
    realms: Vec<RealmFacts>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct SiteBody {
    name: String,
    tagline: String,
    /// Markdown.
    about: String,
    links: Vec<SiteLink>,
    highlights: Vec<Highlight>,
    /// Link preview texts by page path; leave out what should stay at the default.
    #[serde(default)]
    previews: std::collections::BTreeMap<String, Preview>,
    /// Filled in when reading: the pages that have a preview and their defaults.
    #[serde(default)]
    preview_defaults: Vec<PreviewDefault>,
}

#[derive(Serialize, ToSchema)]
pub struct HeroView {
    hero_url: String,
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

fn hero_url(file: &str) -> String {
    format!("/media/site/{file}")
}

/// What the page head needs for link previews: name, tagline, banner and logo (paths below `/media/site/`).
pub struct PageMeta {
    pub name: String,
    pub tagline: String,
    pub hero_url: Option<String>,
    pub logo_url: Option<String>,
    /// Link preview texts by page path.
    pub previews: std::collections::BTreeMap<String, Preview>,
}

impl Preview {
    pub fn title(&self) -> &str {
        self.title.trim()
    }
    pub fn description(&self) -> &str {
        self.description.trim()
    }
}

pub async fn page_meta(st: &AppState) -> PageMeta {
    let doc = stored(st).await.unwrap_or_default();
    PageMeta {
        name: doc.name,
        tagline: doc.tagline,
        hero_url: doc.hero.as_deref().map(hero_url),
        logo_url: super::theme::logo_url(st).await,
        previews: doc.previews,
    }
}

/// Everything the landing page shows besides status and news.
#[utoipa::path(get, path = "/site", tag = "public", responses((status = OK, body = SiteView, description = "Success")))]
pub async fn site(State(st): State<AppState>) -> ApiResult<Json<SiteView>> {
    let doc = stored(&st).await?;
    let mut realms = Vec::new();
    for cfg in st.api.config.realms.iter().filter(|r| r.enabled) {
        let dir = cfg
            .data
            .as_ref()
            .and_then(|d| d.local_dir())
            .map(|p| p.to_path_buf());
        let mode = cfg
            .mode
            .or_else(|| dir.as_deref().and_then(midgard_yaml::detect_mode));
        let rates = super::public::settings(&st, cfg).await.map(|s| RatesView {
            base_exp: s.rates.base_exp,
            job_exp: s.rates.job_exp,
            drop_common: s.rates.drop_common,
            drop_equip: s.rates.drop_equip,
            drop_card: s.rates.drop_card,
            drop_mvp: s.rates.drop_mvp,
        });
        realms.push(RealmFacts {
            id: cfg.id.clone(),
            name: cfg.name.clone(),
            mode: mode.map(|m| match m {
                midgard_core::config::GameMode::Renewal => "renewal".into(),
                midgard_core::config::GameMode::PreRenewal => "pre-renewal".into(),
            }),
            rates,
        });
    }
    Ok(Json(SiteView {
        name: doc.name,
        tagline: doc.tagline,
        about_html: doc.about_html,
        links: doc.links,
        highlights: doc.highlights,
        hero_url: doc.hero.as_deref().map(hero_url),
        logo_url: super::theme::logo_url(&st).await,
        character_pictures: st.api.config.preview.zrenderer_url.is_some(),
        features: super::features::effective(&st).await?,
        realms,
    }))
}

/// The settings as stored (Markdown source included).
#[utoipa::path(get, path = "/admin/site", tag = "admin", operation_id = "site_settings",
    responses((status = OK, body = SiteBody, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission")))]
pub async fn settings(State(st): State<AppState>, s: Staff) -> ApiResult<Json<SiteBody>> {
    s.need("site.manage")?;
    let doc = stored(&st).await?;
    Ok(Json(SiteBody {
        name: doc.name,
        tagline: doc.tagline,
        about: doc.about_md,
        links: doc.links,
        highlights: doc.highlights,
        previews: doc.previews,
        preview_defaults: PREVIEW_PAGES
            .iter()
            .map(|(path, name, description)| PreviewDefault {
                path: (*path).into(),
                name: (*name).into(),
                description: (*description).into(),
            })
            .collect(),
    }))
}

fn safe_link(url: &str) -> bool {
    url.len() <= 500
        && (url.starts_with("https://")
            || url.starts_with("http://")
            || (url.starts_with('/') && !url.starts_with("//")))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Saves name, tagline, about text, links and highlights (the banner has its own route).
#[utoipa::path(put, path = "/admin/site", tag = "admin", operation_id = "site_save", request_body = SiteBody,
    responses((status = NO_CONTENT, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "A field is too long, too many entries, a link is not http(s), or a preview is for an unknown page (`site_preview_invalid`)")))]
pub async fn save_settings(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(b): Json<SiteBody>,
) -> ApiResult<StatusCode> {
    s.need("site.manage")?;
    let len = |v: &str, max: usize| v.trim().chars().count() <= max;
    if !len(&b.name, 60) || !len(&b.tagline, 200) || !len(&b.about, 20_000) {
        return Err(ApiError::bad("site_text_too_long"));
    }
    if b.links.len() > 8
        || b.links
            .iter()
            .any(|l| l.label.trim().is_empty() || !len(&l.label, 40) || !safe_link(l.url.trim()))
    {
        return Err(ApiError::bad("site_link_invalid"));
    }
    if b.highlights.len() > 6
        || b.highlights
            .iter()
            .any(|h| h.title.trim().is_empty() || !len(&h.title, 60) || !len(&h.text, 300))
    {
        return Err(ApiError::bad("site_highlight_invalid"));
    }
    if b.previews.iter().any(|(path, p)| {
        !PREVIEW_PAGES.iter().any(|(known, _, _)| known == path)
            || !len(&p.title, 80)
            || !len(&p.description, 300)
    }) {
        return Err(ApiError::bad("site_preview_invalid"));
    }
    let mut doc = stored(&st).await?;
    doc.previews = b
        .previews
        .into_iter()
        .map(|(k, p)| {
            (
                k,
                Preview {
                    title: p.title.trim().to_string(),
                    description: p.description.trim().to_string(),
                },
            )
        })
        .filter(|(_, p)| !p.title.is_empty() || !p.description.is_empty())
        .collect();
    doc.name = b.name.trim().to_string();
    doc.tagline = b.tagline.trim().to_string();
    doc.about_html = render(&b.about);
    doc.about_md = b.about;
    doc.links = b
        .links
        .into_iter()
        .map(|l| SiteLink {
            label: l.label.trim().to_string(),
            url: l.url.trim().to_string(),
        })
        .collect();
    doc.highlights = b
        .highlights
        .into_iter()
        .map(|h| Highlight {
            title: h.title.trim().to_string(),
            text: h.text.trim().to_string(),
        })
        .collect();
    save(&st, &s, &doc).await?;
    audit(
        &st,
        &s,
        "site.saved",
        KEY,
        None,
        ip,
        json!({ "name": doc.name }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Decodes an upload (PNG, JPEG, WebP or GIF, at most 8000 × 8000), scales it to at most 2400 px wide and encodes
/// JPEG. Errors: `None` = not a supported image.
pub fn process_hero(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8000);
    limits.max_image_height = Some(8000);
    limits.max_alloc = Some(256 * 1024 * 1024);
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
    let img = if img.width() > 2400 {
        img.resize(2400, u32::MAX, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let mut out = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
    img.to_rgb8().write_with_encoder(enc).ok()?;
    Some(out)
}

/// Uploads the banner (raw image body, PNG/JPEG/WebP/GIF, up to 8 MiB) and replaces the old one.
#[utoipa::path(post, path = "/admin/site/hero", tag = "admin", operation_id = "site_hero_upload",
    request_body(content = Vec<u8>, content_type = "image/*", description = "The image file"),
    responses((status = OK, body = HeroView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission"),
        (status = PAYLOAD_TOO_LARGE, description = "More than 8 MiB"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Not a PNG, JPEG, WebP or GIF image")))]
pub async fn upload_hero(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Json<HeroView>> {
    s.need("site.manage")?;
    let is_image = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("image/"));
    if !is_image {
        return Err(ApiError::bad("image_invalid"));
    }
    let bytes = axum::body::to_bytes(body, HERO_MAX_BYTES)
        .await
        .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large"))?;
    let jpeg = tokio::task::spawn_blocking(move || process_hero(&bytes))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| ApiError::bad("image_invalid"))?;
    let dir = st.api.config.server.data_dir.join("assets").join("site");
    let file = format!(
        "hero-{}.jpg",
        time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000
    );
    let io = |_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage");
    tokio::fs::create_dir_all(&dir).await.map_err(io)?;
    tokio::fs::write(dir.join(&file), &jpeg).await.map_err(io)?;
    let mut doc = stored(&st).await?;
    let old = doc.hero.replace(file.clone());
    save(&st, &s, &doc).await?;
    if let Some(old) = old {
        let _ = tokio::fs::remove_file(dir.join(old)).await;
    }
    audit(
        &st,
        &s,
        "site.hero_uploaded",
        KEY,
        None,
        ip,
        json!({ "bytes": jpeg.len() }),
    )
    .await?;
    Ok(Json(HeroView {
        hero_url: hero_url(&file),
    }))
}

/// Removes the banner.
#[utoipa::path(delete, path = "/admin/site/hero", tag = "admin", operation_id = "site_hero_delete",
    responses((status = NO_CONTENT, description = "Removed"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission")))]
pub async fn delete_hero(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
) -> ApiResult<StatusCode> {
    s.need("site.manage")?;
    let mut doc = stored(&st).await?;
    if let Some(old) = doc.hero.take() {
        save(&st, &s, &doc).await?;
        let _ = tokio::fs::remove_file(
            st.api
                .config
                .server
                .data_dir
                .join("assets")
                .join("site")
                .join(old),
        )
        .await;
        audit(&st, &s, "site.hero_removed", KEY, None, ip, json!({})).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::process_hero;

    #[test]
    fn hero_is_reencoded_and_scaled() {
        let img = image::RgbaImage::from_pixel(3000, 1000, image::Rgba([200, 60, 20, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let out = process_hero(&png).unwrap();
        let back = image::load_from_memory(&out).unwrap();
        assert_eq!((back.width(), back.height()), (2400, 800));
        assert_eq!(image::guess_format(&out).unwrap(), image::ImageFormat::Jpeg);
        assert!(
            process_hero(b"<svg onload=alert(1)>").is_none(),
            "SVG and other text are refused"
        );
        assert!(process_hero(&png[..200]).is_none(), "truncated");
    }
}
