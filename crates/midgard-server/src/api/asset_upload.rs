//! Client assets from the staff pages (permission `site.manage`): upload the ZIP that `midgardcp assets pack` (or
//! `scripts/extract-client-assets.sh`) writes, or import straight from the client folder in `assets.client_dir`
//! (also by itself when the client changes). The server imports in the background (about a minute for a full
//! client). One import at a time; the status is kept in memory.

use axum::Json;
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use tokio::io::AsyncWriteExt;
use utoipa::{IntoParams, ToSchema};

use super::admin::{Staff, audit, rfc3339};
use super::{ApiError, ApiResult, ClientIp, Problem};
use crate::app::AppState;
use crate::asset_import::{ClientImport, ImportSummary, UnzipStats};

pub const UPLOAD_PATH: &str = "/api/v1/admin/assets/import";
const ERR: &str = "application/problem+json";

#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct AssetJob {
    /// `idle`, `running`, `done` or `failed`.
    state: String,
    /// While running: `upload`, `unzip`, `client` (reading the client folder) or `import`.
    step: Option<String>,
    /// `upload`, `client` (button) or `auto` (the client folder changed).
    source: Option<String>,
    started_at: Option<String>,
    finished_at: Option<String>,
    by: Option<String>,
    /// Bytes received.
    size: u64,
    unzip: Option<UnzipStats>,
    /// Import from the client folder: archives and itemInfo files used.
    client: Option<ClientImport>,
    summary: Option<ImportSummary>,
    error: Option<String>,
}

/// Marks the job running, or `import_running` if one is.
fn begin(st: &AppState, by: &str, source: &str, step: &str) -> ApiResult<()> {
    let mut job = st.api.asset_job.lock().unwrap_or_else(|p| p.into_inner());
    if job.state == "running" {
        return Err(ApiError::conflict("import_running"));
    }
    *job = AssetJob {
        state: "running".into(),
        step: Some(step.into()),
        source: Some(source.into()),
        started_at: Some(now()),
        by: Some(by.to_string()),
        ..AssetJob::default()
    };
    Ok(())
}

fn finish(st: &AppState, summary: ImportSummary) {
    st.api.cache.forget("item-text");
    tracing::info!(
        icons = summary.icons,
        mobs = summary.mobs,
        maps = summary.maps,
        "client assets imported"
    );
    update(st, |j| {
        j.state = "done".into();
        j.step = None;
        j.finished_at = Some(now());
        j.summary = Some(summary);
    });
}

fn now() -> String {
    rfc3339(OffsetDateTime::now_utc())
}

fn update(st: &AppState, f: impl FnOnce(&mut AssetJob)) {
    let mut job = st.api.asset_job.lock().unwrap_or_else(|p| p.into_inner());
    f(&mut job);
}

/// Marks the job failed and removes the partial file when the upload ends early (the client went away and the
/// handler was dropped mid-stream).
struct UploadGuard {
    st: AppState,
    zip: std::path::PathBuf,
    armed: bool,
}

impl Drop for UploadGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.zip);
            update(&self.st, |j| {
                j.state = "failed".into();
                j.step = None;
                j.finished_at = Some(now());
                j.error.get_or_insert_with(|| "upload interrupted".into());
            });
        }
    }
}

fn fail(st: &AppState, msg: String) {
    update(st, |j| {
        j.state = "failed".into();
        j.step = None;
        j.finished_at = Some(now());
        j.error = Some(msg);
    });
}

fn snapshot(st: &AppState) -> AssetJob {
    let job = st
        .api
        .asset_job
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    if job.state.is_empty() {
        AssetJob {
            state: "idle".into(),
            ..job
        }
    } else {
        job
    }
}

/// The running or last import.
#[utoipa::path(get, path = "/admin/assets/import", tag = "admin", operation_id = "asset_import_status",
    responses((status = OK, body = AssetJob, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn status(State(st): State<AppState>, s: Staff) -> ApiResult<Json<AssetJob>> {
    s.need("site.manage")?;
    Ok(Json(snapshot(&st)))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UploadQuery {
    /// Code page of item names and descriptions when they are not UTF-8 (default `euc-kr`).
    encoding: Option<String>,
}

/// Uploads a client asset ZIP (request body, `application/zip`) and starts the import. The answer comes once the
/// file is stored; follow the import with the GET.
#[utoipa::path(post, path = "/admin/assets/import", tag = "admin", operation_id = "asset_import",
    params(UploadQuery),
    request_body(content = Vec<u8>, content_type = "application/zip", description = "ZIP from scripts/extract-client-assets.sh"),
    responses((status = ACCEPTED, body = AssetJob, description = "Stored; the import runs"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "An import is already running"),
        (status = PAYLOAD_TOO_LARGE, body = Problem, content_type = ERR, description = "Larger than `server.asset_upload_mb`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "Unknown encoding or empty body")))]
pub async fn upload(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> ApiResult<(StatusCode, Json<AssetJob>)> {
    s.need("site.manage")?;
    let encoding = midgard_assets::encoding_rs::Encoding::for_label(
        q.encoding.as_deref().unwrap_or("euc-kr").as_bytes(),
    )
    .ok_or(ApiError::bad("encoding_invalid"))?;
    begin(&st, s.name(), "upload", "upload")?;
    let tmp = st.api.config.server.data_dir.join("tmp");
    let stamp = OffsetDateTime::now_utc().unix_timestamp_nanos();
    let zip = tmp.join(format!("assets-{stamp}.zip"));
    let mut guard = UploadGuard {
        st: st.clone(),
        zip: zip.clone(),
        armed: true,
    };
    let max = st.api.config.server.asset_upload_mb * 1024 * 1024;
    let stored = async {
        tokio::fs::create_dir_all(&tmp)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let mut file = tokio::fs::File::create(&zip)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let mut stream = body.into_data_stream();
        let mut size = 0u64;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| {
                tracing::info!("asset upload interrupted: {e}");
                (StatusCode::BAD_REQUEST, "upload interrupted".to_string())
            })?;
            size += chunk.len() as u64;
            if size > max {
                return Err((StatusCode::PAYLOAD_TOO_LARGE, "too large".to_string()));
            }
            file.write_all(&chunk)
                .await
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
        file.flush()
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        Ok(size)
    }
    .await;
    let size = match stored {
        Ok(0) => {
            update(&st, |j| j.error = Some("empty upload".into()));
            return Err(ApiError::bad("upload_empty"));
        }
        Ok(n) => n,
        Err((code, msg)) => {
            update(&st, |j| j.error = Some(msg));
            return Err(match code {
                StatusCode::PAYLOAD_TOO_LARGE => ApiError::new(code, "upload_too_large"),
                StatusCode::BAD_REQUEST => ApiError::new(code, "upload_interrupted"),
                _ => ApiError::new(code, "internal"),
            });
        }
    };
    update(&st, |j| {
        j.size = size;
        j.step = Some("unzip".into());
    });
    audit(
        &st,
        &s,
        "admin.assets_import",
        "assets",
        None,
        ip,
        json!({ "bytes": size }),
    )
    .await?;
    guard.armed = false;

    let job_state = st.clone();
    tokio::spawn(async move {
        let st = job_state;
        let dir = tmp.join(format!("assets-{stamp}"));
        let assets = st.api.config.server.data_dir.join("assets");
        let st2 = st.clone();
        let result =
            tokio::task::spawn_blocking(move || -> anyhow::Result<(UnzipStats, ImportSummary)> {
                let result = crate::asset_import::unzip(&zip, &dir).and_then(|unzip| {
                    update(&st2, |j| {
                        j.unzip = Some(unzip.clone());
                        j.step = Some("import".into());
                    });
                    Ok((
                        unzip,
                        crate::asset_import::run(&assets, &dir, &[], encoding)?,
                    ))
                });
                let _ = std::fs::remove_file(&zip);
                let _ = std::fs::remove_dir_all(&dir);
                result
            })
            .await;
        match result {
            Ok(Ok((unzip, summary))) => {
                update(&st, |j| j.unzip = Some(unzip));
                finish(&st, summary);
            }
            Ok(Err(e)) => {
                tracing::warn!("client asset import failed: {e:#}");
                fail(&st, format!("{e:#}"));
            }
            Err(e) => fail(&st, e.to_string()),
        }
    });
    Ok((StatusCode::ACCEPTED, Json(snapshot(&st))))
}

/// Largest single picture upload.
pub const CUSTOM_MAX_BYTES: usize = 2 * 1024 * 1024;
/// Prefix of the single picture routes (body limit in `app.rs`).
pub const CUSTOM_PATH: &str = "/api/v1/admin/assets/custom/";

#[derive(Debug, Serialize, ToSchema)]
pub struct CustomPicture {
    /// `item` (icon), `collection` (item picture) or `mob`.
    kind: String,
    id: u32,
    bytes: u64,
    updated_at: Option<String>,
}

fn custom_kind(kind: &str) -> ApiResult<(u32, u32)> {
    crate::assets::CUSTOM_KINDS
        .iter()
        .find(|(k, ..)| *k == kind)
        .map(|&(_, w, h)| (w, h))
        .ok_or(ApiError::not_found())
}

fn custom_dir(st: &AppState) -> std::path::PathBuf {
    st.api
        .config
        .server
        .data_dir
        .join("assets")
        .join(crate::assets::CUSTOM_DIR)
}

/// Pictures uploaded one by one, newest first.
#[utoipa::path(get, path = "/admin/assets/custom", tag = "admin", operation_id = "custom_pictures",
    responses((status = OK, body = Vec<CustomPicture>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn custom_list(
    State(st): State<AppState>,
    s: Staff,
) -> ApiResult<Json<Vec<CustomPicture>>> {
    s.need("site.manage")?;
    let dir = custom_dir(&st);
    let list = tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        for (kind, ..) in crate::assets::CUSTOM_KINDS {
            let Ok(rd) = std::fs::read_dir(dir.join(kind)) else {
                continue;
            };
            for e in rd.filter_map(Result::ok) {
                let name = e.file_name().to_string_lossy().into_owned();
                let Some(id) = name
                    .strip_suffix(".webp")
                    .and_then(|n| n.parse::<u32>().ok())
                else {
                    continue;
                };
                let meta = e.metadata().ok();
                let modified = meta.as_ref().and_then(|m| m.modified().ok());
                out.push((
                    modified,
                    CustomPicture {
                        kind: (*kind).to_string(),
                        id,
                        bytes: meta.map_or(0, |m| m.len()),
                        updated_at: modified.map(|t| rfc3339(OffsetDateTime::from(t))),
                    },
                ));
            }
        }
        out.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
        out.into_iter().map(|(_, p)| p).collect::<Vec<_>>()
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    Ok(Json(list))
}

/// Uploads a picture (PNG, BMP, GIF or WebP as the request body) for an item icon (`item`, up to 64×64), item
/// picture (`collection`, up to 256×256) or monster (`mob`, up to 512×512). It replaces the imported picture and stays
/// when the client is imported again. Without alpha channel, magenta (#FF00FF) is transparent as in the client.
#[utoipa::path(put, path = "/admin/assets/custom/{kind}/{id}", tag = "admin", operation_id = "custom_picture_put",
    params(("kind" = String, Path, description = "`item`, `collection` or `mob`"), ("id" = u32, Path, description = "Item or monster id")),
    request_body(content = Vec<u8>, content_type = "image/png", description = "PNG, BMP, GIF or WebP"),
    responses((status = OK, body = CustomPicture, description = "Stored"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown kind"),
        (status = PAYLOAD_TOO_LARGE, body = Problem, content_type = ERR, description = "`picture_too_large`: larger than 2 MiB"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`picture_invalid` or `picture_dimensions`")))]
pub async fn custom_put(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    axum::extract::Path((kind, id)): axum::extract::Path<(String, String)>,
    body: Body,
) -> ApiResult<Json<CustomPicture>> {
    s.need("site.manage")?;
    let max = custom_kind(&kind)?;
    let id = custom_id(&id)?;
    let bytes = axum::body::to_bytes(body, CUSTOM_MAX_BYTES)
        .await
        .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "picture_too_large"))?;
    let webp =
        tokio::task::spawn_blocking(move || midgard_assets::custom::picture_webp(&bytes, max))
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?
            .map_err(|e| match e {
                midgard_assets::custom::PictureError::Format => ApiError::bad("picture_invalid"),
                midgard_assets::custom::PictureError::TooLarge { .. } => {
                    ApiError::bad("picture_dimensions")
                }
            })?;
    let dir = custom_dir(&st).join(&kind);
    let assets = st.api.config.server.data_dir.join("assets");
    let file = dir.join(format!("{id}.webp"));
    let len = webp.len() as u64;
    let stored = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, &webp)?;
        std::fs::rename(&tmp, &file)?;
        crate::assets::touch_manifest(&assets)
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    stored.map_err(|e| {
        tracing::warn!("custom picture: {e}");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage")
    })?;
    audit(
        &st,
        &s,
        "admin.picture_uploaded",
        "assets",
        None,
        ip,
        json!({ "kind": kind, "id": id, "bytes": len }),
    )
    .await?;
    Ok(Json(CustomPicture {
        kind,
        id,
        bytes: len,
        updated_at: Some(now()),
    }))
}

/// Removes an uploaded picture; the imported one (if any) shows again.
#[utoipa::path(delete, path = "/admin/assets/custom/{kind}/{id}", tag = "admin", operation_id = "custom_picture_delete",
    params(("kind" = String, Path, description = "`item`, `collection` or `mob`"), ("id" = u32, Path, description = "Item or monster id")),
    responses((status = NO_CONTENT, description = "Removed"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "No such picture")))]
pub async fn custom_delete(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    axum::extract::Path((kind, id)): axum::extract::Path<(String, String)>,
) -> ApiResult<StatusCode> {
    s.need("site.manage")?;
    custom_kind(&kind)?;
    let id = custom_id(&id)?;
    let file = custom_dir(&st).join(&kind).join(format!("{id}.webp"));
    let assets = st.api.config.server.data_dir.join("assets");
    let removed = tokio::task::spawn_blocking(move || -> std::io::Result<bool> {
        match std::fs::remove_file(&file) {
            Ok(()) => crate::assets::touch_manifest(&assets).map(|()| true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage"))?;
    if !removed {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "admin.picture_removed",
        "assets",
        None,
        ip,
        json!({ "kind": kind, "id": id }),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn custom_id(id: &str) -> ApiResult<u32> {
    id.parse::<u32>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or(ApiError::not_found())
}

/// File that remembers what the last import from the client folder saw (see [`fingerprint`]).
const CLIENT_SOURCE: &str = "client-source.json";
/// How often the client folder is checked for changes (`assets.auto_import`).
const WATCH_EVERY: std::time::Duration = std::time::Duration::from_secs(600);

/// What identifies the client's state without reading the archives: `DATA.INI`, and size and change time of every
/// listed archive and itemInfo file. Loose files in `data/` are not watched.
fn fingerprint(cfg: &midgard_core::config::AssetsConfig) -> Option<Vec<String>> {
    use midgard_assets::client::find_ci;
    let dir = cfg.client_dir.as_deref()?;
    let ini_path = find_ci(dir, "DATA.INI")?;
    let ini = std::fs::read(&ini_path).ok()?;
    let stat = |p: &std::path::Path| {
        std::fs::metadata(p).ok().map(|m| {
            let t = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            format!("{} {t}", m.len())
        })
    };
    let mut out = vec![format!(
        "DATA.INI {}",
        String::from_utf8_lossy(&ini).replace(['\r', '\n'], " ")
    )];
    for name in midgard_assets::client::data_ini_archives(&ini) {
        let s = find_ci(dir, &name)
            .and_then(|p| stat(&p))
            .unwrap_or_else(|| "missing".into());
        out.push(format!("{name} {s}"));
    }
    let infos: Vec<std::path::PathBuf> = if cfg.item_info.is_empty() {
        let system = find_ci(dir, "System");
        system
            .and_then(|s| std::fs::read_dir(s).ok())
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name().is_some_and(|n| {
                            n.to_string_lossy().to_lowercase().starts_with("iteminfo")
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        cfg.item_info.iter().map(|f| dir.join(f)).collect()
    };
    for p in infos {
        out.push(format!(
            "{} {}",
            p.display(),
            stat(&p).unwrap_or_else(|| "missing".into())
        ));
    }
    out.sort();
    Some(out)
}

fn stored_fingerprint(st: &AppState) -> Option<Vec<String>> {
    let path = st
        .api
        .config
        .server
        .data_dir
        .join("assets")
        .join(CLIENT_SOURCE);
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Runs an import from `assets.client_dir` in the background; the job must be marked running ([`begin`]).
fn spawn_client_import(st: AppState) {
    tokio::spawn(async move {
        let cfg = st.api.config.assets.clone();
        let assets = st.api.config.server.data_dir.join("assets");
        let tmp = st.api.config.server.data_dir.join("tmp");
        let encoding = midgard_assets::encoding_rs::Encoding::for_label(
            cfg.encoding.as_deref().unwrap_or("euc-kr").as_bytes(),
        )
        .unwrap_or(midgard_assets::encoding_rs::EUC_KR);
        let st2 = st.clone();
        let result = tokio::task::spawn_blocking(
            move || -> anyhow::Result<(ClientImport, ImportSummary)> {
                let dir = cfg
                    .client_dir
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("assets.client_dir is not set"))?;
                let before = fingerprint(&cfg);
                update(&st2, |j| j.step = Some("client".into()));
                let r = crate::asset_import::run_client(
                    &assets,
                    &tmp,
                    &dir,
                    &cfg.item_info,
                    encoding,
                    &|| {
                        update(&st2, |j| j.step = Some("import".into()));
                    },
                )?;
                if let Some(fp) = before {
                    let path = assets.join(CLIENT_SOURCE);
                    let _ =
                        std::fs::write(path, serde_json::to_vec_pretty(&fp).unwrap_or_default());
                }
                Ok(r)
            },
        )
        .await;
        match result {
            Ok(Ok((client, summary))) => {
                update(&st, |j| j.client = Some(client));
                finish(&st, summary);
            }
            Ok(Err(e)) => {
                tracing::warn!("import from the client folder failed: {e:#}");
                fail(&st, format!("{e:#}"));
            }
            Err(e) => fail(&st, e.to_string()),
        }
    });
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ClientSource {
    /// `assets.client_dir` is set.
    configured: bool,
    dir: Option<String>,
    auto_import: bool,
    /// Configured itemInfo files (empty: the only `System/iteminfo*` file).
    item_info: Vec<String>,
    /// Archives in `DATA.INI`, the first wins.
    archives: Vec<String>,
    /// The folder or its `DATA.INI` cannot be read.
    error: Option<String>,
    /// `DATA.INI`, an archive or an itemInfo file changed since the last import from the folder (or there was none).
    changed: bool,
}

/// The client folder on the server (`assets.client_dir`), if one is set.
#[utoipa::path(get, path = "/admin/assets/client", tag = "admin", operation_id = "asset_client",
    responses((status = OK, body = ClientSource, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)")))]
pub async fn client_source(State(st): State<AppState>, s: Staff) -> ApiResult<Json<ClientSource>> {
    s.need("site.manage")?;
    let st2 = st.clone();
    tokio::task::spawn_blocking(move || {
        let cfg = &st2.api.config.assets;
        let Some(dir) = cfg.client_dir.as_deref() else {
            return Json(ClientSource {
                configured: false,
                dir: None,
                auto_import: false,
                item_info: Vec::new(),
                archives: Vec::new(),
                error: None,
                changed: false,
            });
        };
        let ini =
            midgard_assets::client::find_ci(dir, "DATA.INI").and_then(|p| std::fs::read(p).ok());
        let fp = fingerprint(cfg);
        Json(ClientSource {
            configured: true,
            dir: Some(dir.display().to_string()),
            auto_import: cfg.auto_import,
            item_info: cfg.item_info.clone(),
            archives: ini
                .as_deref()
                .map(midgard_assets::client::data_ini_archives)
                .unwrap_or_default(),
            error: ini
                .is_none()
                .then(|| format!("{}: no DATA.INI", dir.display())),
            changed: fp.is_some() && fp != stored_fingerprint(&st2),
        })
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))
}

/// Imports from the client folder on the server (`assets.client_dir`) in the background; follow it with
/// `GET /admin/assets/import`.
#[utoipa::path(post, path = "/admin/assets/client/import", tag = "admin", operation_id = "asset_client_import",
    responses((status = ACCEPTED, body = AssetJob, description = "The import runs"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`site.manage`)"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "An import is already running"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`client_not_configured`")))]
pub async fn client_import(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
) -> ApiResult<(StatusCode, Json<AssetJob>)> {
    s.need("site.manage")?;
    if st.api.config.assets.client_dir.is_none() {
        return Err(ApiError::bad("client_not_configured"));
    }
    begin(&st, s.name(), "client", "client")?;
    audit(
        &st,
        &s,
        "admin.assets_client_import",
        "assets",
        None,
        ip,
        json!({}),
    )
    .await?;
    spawn_client_import(st.clone());
    Ok((StatusCode::ACCEPTED, Json(snapshot(&st))))
}

/// `assets.auto_import`: imports when the client folder changed (checked a minute after start, then every 10
/// minutes). Skipped while another import runs.
pub fn spawn_client_watch(st: AppState) {
    let cfg = &st.api.config.assets;
    if cfg.client_dir.is_none() || !cfg.auto_import {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        loop {
            let st2 = st.clone();
            let changed = tokio::task::spawn_blocking(move || {
                let fp = fingerprint(&st2.api.config.assets);
                fp.is_some() && fp != stored_fingerprint(&st2)
            })
            .await
            .unwrap_or(false);
            if changed && begin(&st, "automatic", "auto", "client").is_ok() {
                tracing::info!("the client folder changed: importing its assets");
                spawn_client_import(st.clone());
            }
            tokio::time::sleep(WATCH_EVERY).await;
        }
    });
}
