//! Serves imported client assets from `<server.data_dir>/assets` (`midgardcp assets import`).
//!
//! URLs: `/media/item/<id>.webp`, `/media/collection/<id>.webp`, `/media/mob/<id>.webp`, `/media/map/<map>.webp`,
//! `/media/site/hero-<time>.jpg` (`/assets/` belongs to the frontend build). Only these kinds with numeric ids or plain
//! map names are accepted, so a request can never leave the assets folder. Pictures staff upload one by one
//! (`assets/custom/<kind>/<id>.webp`, for custom items and monsters) win over imported ones and survive imports. With `?v=<manifest version>` the response is
//! cached for a year (a new import changes the version and therefore the URL); without it, it is revalidated.

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use crate::app::AppState;

#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Manifest {
    /// Changes with every import (unix time); append as `?v=` to asset URLs.
    pub version: u64,
    pub item_icons: usize,
    pub item_pictures: usize,
    /// Map pictures under `/media/map/<map>.webp`.
    #[serde(default)]
    pub maps: usize,
    /// Monster pictures under `/media/mob/<id>.webp`.
    #[serde(default)]
    pub mobs: usize,
    /// Pictures uploaded one by one (item icons, item pictures, monsters), on top of the imported ones.
    #[serde(default)]
    pub custom: usize,
    /// When the client was last imported (unix time; 0 = never or before MidgardCP recorded it). Unlike `version`,
    /// uploading a single picture does not change it.
    #[serde(default)]
    pub imported_at: u64,
    /// Where item, monster and map pictures load from: `/media`, or the asset bucket (`[assets.s3]`) once it holds
    /// this version. Emblems and site files are always under `/media`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub media_base: String,
}

const FILE: &str = "manifest.json";

/// Folder of the pictures uploaded one by one, inside `assets/`; imports never replace it.
pub const CUSTOM_DIR: &str = "custom";
/// Kinds a picture can be uploaded for: `(kind, largest width, largest height)`. The client draws item icons at 24×24
/// and item pictures at 75×100.
pub const CUSTOM_KINDS: &[(&str, u32, u32)] = &[
    ("item", 64, 64),
    ("collection", 256, 256),
    ("mob", 512, 512),
];

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn read_manifest_file(dir: &std::path::Path) -> Manifest {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn count_custom(dir: &std::path::Path) -> usize {
    CUSTOM_KINDS
        .iter()
        .map(|(kind, ..)| {
            std::fs::read_dir(dir.join(CUSTOM_DIR).join(kind))
                .map(|rd| {
                    rd.filter_map(Result::ok)
                        .filter(|e| e.file_name().to_string_lossy().ends_with(".webp"))
                        .count()
                })
                .unwrap_or(0)
        })
        .sum()
}

/// Writes the manifest with a new version (always higher than the last, so cached URLs change even twice a second).
fn store_manifest(dir: &std::path::Path, mut m: Manifest) -> std::io::Result<()> {
    // An import and an upload may finish at the same moment; each read-modify-write runs alone.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    m.version = unix_now().max(read_manifest_file(dir).version + 1);
    m.custom = count_custom(dir);
    let tmp = dir.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec_pretty(&m).unwrap_or_default())?;
    std::fs::rename(tmp, dir.join(FILE))
}

pub fn write_manifest(
    dir: &std::path::Path,
    r: &midgard_assets::ImportReport,
    mobs: usize,
) -> std::io::Result<()> {
    store_manifest(
        dir,
        Manifest {
            item_icons: r.icons,
            item_pictures: r.collection,
            maps: r.maps,
            mobs,
            imported_at: unix_now(),
            ..Manifest::default()
        },
    )
}

/// New version after a picture was uploaded or removed one by one; the counts of the import stay.
pub fn touch_manifest(dir: &std::path::Path) -> std::io::Result<()> {
    store_manifest(dir, read_manifest_file(dir))
}

pub async fn read_manifest(st: &AppState) -> Manifest {
    let path = st.api.config.server.data_dir.join("assets").join(FILE);
    tokio::fs::read(path)
        .await
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Which assets exist and their version (no assets: version 0, counts 0).
#[utoipa::path(get, path = "/assets", tag = "public", responses((status = OK, body = Manifest, description = "Success")))]
pub async fn manifest(State(st): State<AppState>) -> axum::Json<Manifest> {
    let mut m = read_manifest(&st).await;
    m.media_base = st
        .api
        .mirror
        .as_ref()
        .map_or("/media", |s| s.media_base(m.version))
        .to_string();
    axum::Json(m)
}

#[derive(Deserialize)]
pub struct V {
    v: Option<u64>,
}

/// A profile picture: the random file name changes with every upload, so it can be cached for good.
async fn avatar_file(st: &AppState, file: &str) -> Response {
    let Some(bytes) = crate::api::avatar::read(st, file).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut res = Body::from(bytes).into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        crate::api::avatar::content_type(file)
            .parse()
            .expect("static"),
    );
    h.insert(
        header::CACHE_CONTROL,
        "public, max-age=31536000, immutable"
            .parse()
            .expect("static"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        "nosniff".parse().expect("static"),
    );
    res
}

pub async fn serve(
    State(st): State<AppState>,
    Path((kind, file)): Path<(String, String)>,
    Query(q): Query<V>,
    headers: HeaderMap,
) -> Response {
    if kind == "site" {
        return site_file(&st, &file).await;
    }
    if kind == "avatar" {
        return avatar_file(&st, &file).await;
    }
    let id = file.strip_suffix(".webp").unwrap_or("");
    let valid = match kind.as_str() {
        "item" | "collection" | "mob" => {
            !id.is_empty() && id.len() <= 10 && id.bytes().all(|b| b.is_ascii_digit())
        }
        "map" => midgard_assets::is_map_name(id),
        _ => false,
    };
    if !valid {
        return StatusCode::NOT_FOUND.into_response();
    }
    let assets = st.api.config.server.data_dir.join("assets");
    let file = format!("{id}.webp");
    let bytes = match tokio::fs::read(assets.join(CUSTOM_DIR).join(&kind).join(&file)).await {
        Ok(b) => b,
        Err(_) => match tokio::fs::read(assets.join(&kind).join(&file)).await {
            Ok(b) => b,
            Err(_) => return StatusCode::NOT_FOUND.into_response(),
        },
    };
    let manifest = read_manifest(&st).await;
    let etag = format!("\"{}-{}\"", manifest.version, bytes.len());
    let cache = if q.v.is_some_and(|v| v == manifest.version && v != 0) {
        "public, max-age=31536000, immutable"
    } else {
        "public, no-cache"
    };
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    let mut res = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Body::from(bytes).into_response()
    };
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/webp"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    res
}

/// `/media/site/hero-<digits>.jpg` (the landing page banner; `.webp` for an animated one an operator put into the
/// folder by hand), `logo-<digits>.png` and `font-<digits>.woff2` (theme). The name changes with every upload, so it
/// is cached for a year.
async fn site_file(st: &AppState, file: &str) -> Response {
    let hero = |ext: &str| {
        file.strip_prefix("hero-")
            .and_then(|f| f.strip_suffix(ext))
            .is_some_and(|n| {
                !n.is_empty() && n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit())
            })
    };
    let content_type = if hero(".jpg") {
        "image/jpeg"
    } else if hero(".webp") {
        "image/webp"
    } else if crate::api::theme::site_file_ok(file) && file.ends_with(".png") {
        "image/png"
    } else if crate::api::theme::site_file_ok(file) {
        "font/woff2"
    } else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let path = st
        .api
        .config
        .server
        .data_dir
        .join("assets")
        .join("site")
        .join(file);
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut res = Body::from(bytes).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    res
}

/// `/media/emblem/<realm>/<guild_id>.webp?v=<emblem_id>`: a guild emblem, converted from the realm database on first
/// use and cached for 5 minutes. With the current `v` the response is immutable (a new emblem changes `v`).
pub async fn emblem(
    State(st): State<AppState>,
    Path((realm_id, file)): Path<(String, String)>,
    Query(q): Query<V>,
) -> Response {
    let Some(guild_id) = file
        .strip_suffix(".webp")
        .filter(|id| !id.is_empty() && id.len() <= 10 && id.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|id| id.parse::<u32>().ok())
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let enabled = st.api.config.realm(&realm_id).is_some_and(|r| r.enabled);
    let Some(pools) = st.api.realms.get(&realm_id).filter(|_| enabled) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let read = pools.read.clone();
    let loaded = st
        .api
        .cache
        .get(
            &format!("emblem:{realm_id}:{guild_id}"),
            std::time::Duration::from_secs(300),
            || async move {
                let Some((id, data)) = midgard_rathena::public::guild_emblem(&read, guild_id)
                    .await
                    .map_err(|e| e.to_string())?
                else {
                    return Ok::<_, String>(None);
                };
                let webp =
                    tokio::task::spawn_blocking(move || midgard_assets::emblem::emblem_webp(&data))
                        .await
                        .map_err(|e| e.to_string())?;
                Ok(webp.map(|w| (id, w)))
            },
        )
        .await;
    let Ok(loaded) = loaded else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some((emblem_id, webp)) = loaded.value.as_ref().clone() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let cache = if q.v == Some(u64::from(emblem_id)) {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=300"
    };
    let mut res = Body::from(webp).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/webp"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    res
}
