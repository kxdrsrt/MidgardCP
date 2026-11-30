//! Profile pictures of master accounts. One picture per account: cut to a square, scaled to 256 px and encoded again
//! on the server (PNG if it has transparency, JPEG otherwise), so nothing of the upload is served. The file name is
//! random and changes with every upload, so the URL can be cached for good. The forum takes the picture from here.

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use base64::Engine as _;
use midgard_store::accounts;
use rand::RngCore;

use super::auth::{SessionView, reload, view};
use super::{ApiError, ApiResult, Authed, Problem};
use crate::app::AppState;

const SIZE: u32 = 256;
/// What a browser sends for the upload (it cuts and scales before sending, so this is generous).
pub const MAX_UPLOAD_BYTES: usize = 2 * 1024 * 1024;

/// `<32 hex>.png` or `.jpg`.
pub fn is_file_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        matches!(ext, "png" | "jpg")
            && stem.len() == 32
            && stem
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub fn path(file: &str) -> String {
    format!("/media/avatar/{file}")
}

fn dir(st: &AppState) -> std::path::PathBuf {
    st.api.config.server.data_dir.join("assets").join("avatar")
}

/// Decodes an upload (PNG, JPEG, WebP or GIF, at most 4000 × 4000), cuts the middle square, scales it to 256 px.
/// `None`: not a supported image.
pub fn process(bytes: &[u8]) -> Option<(Vec<u8>, &'static str)> {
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
    let has_alpha = img.color().has_alpha() && img.to_rgba8().pixels().any(|p| p.0[3] < 255);
    let img = img.resize_to_fill(SIZE, SIZE, image::imageops::FilterType::Lanczos3);
    let mut out = Vec::new();
    if has_alpha {
        let enc = image::codecs::png::PngEncoder::new(&mut out);
        img.to_rgba8().write_with_encoder(enc).ok()?;
        Some((out, "png"))
    } else {
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
        img.to_rgb8().write_with_encoder(enc).ok()?;
        Some((out, "jpg"))
    }
}

/// The bytes of an image given as base64 or as a `data:` URL (the sign-up forms send the picture inside the JSON).
pub fn decode_data(text: &str) -> Option<Vec<u8>> {
    let raw = text.split_once("base64,").map_or(text, |(_, b)| b).trim();
    base64::engine::general_purpose::STANDARD.decode(raw).ok()
}

/// A provider's profile picture, processed like an upload and given back as a `data:` URL (the sign-up form shows it
/// and sends it back as its picture). The URL comes from the provider (sealed into the pending sign-up), never from the
/// browser. `None` if it cannot be had in time or is no supported image.
pub async fn fetch_as_data_url(st: &AppState, url: &str) -> Option<String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let mut res = st
        .api
        .http
        .get(url)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.ok()? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_UPLOAD_BYTES {
            return None;
        }
    }
    let (out, ext) = tokio::task::spawn_blocking(move || process(&bytes))
        .await
        .ok()??;
    let mime = if ext == "png" {
        "image/png"
    } else {
        "image/jpeg"
    };
    Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(out)
    ))
}

/// Checks the picture of a sign-up form before the account is made: `Ok(None)` without one.
pub fn prepare(text: Option<&str>) -> ApiResult<Option<(Vec<u8>, &'static str)>> {
    let Some(t) = text.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if t.len() > MAX_UPLOAD_BYTES * 2 {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large"));
    }
    decode_data(t)
        .and_then(|b| process(&b))
        .map(Some)
        .ok_or_else(|| ApiError::bad("image_invalid"))
}

/// Writes a processed picture, makes it the account's picture and removes the one it replaces.
pub async fn save(
    st: &AppState,
    account_id: uuid::Uuid,
    (bytes, ext): (Vec<u8>, &'static str),
) -> ApiResult<String> {
    let mut token = [0u8; 16];
    rand::rng().fill_bytes(&mut token);
    let file = format!(
        "{}.{ext}",
        token.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let dir = dir(st);
    let io = |_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage");
    tokio::fs::create_dir_all(&dir).await.map_err(io)?;
    tokio::fs::write(dir.join(&file), &bytes)
        .await
        .map_err(io)?;
    let old = accounts::set_avatar(&st.pg, account_id, Some(&file)).await?;
    remove(st, old.as_deref()).await;
    Ok(file)
}

pub async fn remove(st: &AppState, file: Option<&str>) {
    if let Some(f) = file.filter(|f| is_file_name(f)) {
        let _ = tokio::fs::remove_file(dir(st).join(f)).await;
    }
}

/// Reads a stored picture (for the media route and the forum).
pub async fn read(st: &AppState, file: &str) -> Option<Vec<u8>> {
    if !is_file_name(file) {
        return None;
    }
    tokio::fs::read(dir(st).join(file)).await.ok()
}

pub fn content_type(file: &str) -> &'static str {
    if file.ends_with(".png") {
        "image/png"
    } else {
        "image/jpeg"
    }
}

/// Sets the profile picture (raw image body, PNG/JPEG/WebP/GIF up to 2 MiB). The browser sends it already cut square.
#[utoipa::path(put, path = "/me/avatar", tag = "me", operation_id = "avatar_set",
    request_body(content = Vec<u8>, content_type = "image/*", description = "The image file"),
    responses((status = OK, body = SessionView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in"),
        (status = PAYLOAD_TOO_LARGE, description = "More than 2 MiB"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "`image_invalid`")))]
pub async fn set(
    State(st): State<AppState>,
    auth: Authed,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Json<SessionView>> {
    let is_image = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("image/"));
    if !is_image {
        return Err(ApiError::bad("image_invalid"));
    }
    let bytes = axum::body::to_bytes(body, MAX_UPLOAD_BYTES)
        .await
        .map_err(|_| ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "too_large"))?;
    let processed = tokio::task::spawn_blocking(move || process(&bytes))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| ApiError::bad("image_invalid"))?;
    save(&st, auth.account.id, processed).await?;
    let account = reload(&st, auth.account.id).await?;
    Ok(Json(view(
        &st,
        Some((&account, true, &auth.session.csrf_token)),
    )))
}

/// Removes the profile picture.
#[utoipa::path(delete, path = "/me/avatar", tag = "me", operation_id = "avatar_delete",
    responses((status = OK, body = SessionView, description = "Removed"),
        (status = UNAUTHORIZED, body = Problem, content_type = "application/problem+json", description = "Not signed in")))]
pub async fn delete(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<SessionView>> {
    let old = accounts::set_avatar(&st.pg, auth.account.id, None).await?;
    remove(&st, old.as_deref()).await;
    let account = reload(&st, auth.account.id).await?;
    Ok(Json(view(
        &st,
        Some((&account, true, &auth.session.csrf_token)),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32, alpha: u8) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 60, 20, alpha]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn pictures_become_small_squares() {
        let (out, ext) = process(&png(900, 300, 255)).unwrap();
        assert_eq!(ext, "jpg");
        let back = image::load_from_memory(&out).unwrap();
        assert_eq!((back.width(), back.height()), (SIZE, SIZE));
        let (out, ext) = process(&png(100, 100, 80)).unwrap();
        assert_eq!(ext, "png", "transparency is kept");
        assert_eq!(image::guess_format(&out).unwrap(), image::ImageFormat::Png);
        assert!(process(b"not an image").is_none());
    }

    #[test]
    fn data_urls_and_file_names() {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png(10, 10, 255));
        assert!(
            prepare(Some(&format!("data:image/png;base64,{b64}")))
                .unwrap()
                .is_some()
        );
        assert!(prepare(Some(&b64)).unwrap().is_some());
        assert!(prepare(None).unwrap().is_none());
        assert!(prepare(Some("garbage!")).is_err());
        assert!(is_file_name("0123456789abcdef0123456789abcdef.jpg"));
        for bad in [
            "../x.jpg",
            "0123.jpg",
            "0123456789abcdef0123456789abcdeg.jpg",
            "0123456789abcdef0123456789abcdef.gif",
        ] {
            assert!(!is_file_name(bad), "{bad}");
        }
    }
}
