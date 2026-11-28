//! Character pictures (paperdoll) from a zrenderer sidecar (docs/06-assets-and-rendering.md §5, zrenderer is MIT).
//!
//! The look of a character and a pose (one of the game's eight directions; standing, walking or sitting) become a
//! render request on a fixed canvas, so every picture lines up. Walking is an animated PNG (all frames). Pictures are kept under `<data_dir>/assets/look/<hash>.png`; the hash covers the request
//! and the asset manifest version, so a new client import draws them again.

use std::time::Duration;

use blake2::{Blake2s256, Digest};
use midgard_rathena::characters::Look;
use serde_json::{Value, json};

use crate::app::AppState;

/// Canvas `width x height + x + y` (feet at x, y): big enough for wings, tall hats and two-handed weapons.
pub const CANVAS: &str = "150x180+75+150";
const TIMEOUT: Duration = Duration::from_secs(15);
/// The largest picture accepted from the sidecar.
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum PreviewError {
    #[error("character pictures are off (preview.zrenderer_url)")]
    Off,
    #[error("zrenderer: {0}")]
    Sidecar(String),
}

/// What the character does in the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Motion {
    #[default]
    Stand,
    Walk,
    Sit,
}

/// Direction and motion. `dir` counts like the game: 0 = facing the viewer (south), 1 = south-west, 2 = west …
/// 4 = back to the viewer, 6 = east, 7 = south-east.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pose {
    pub dir: u8,
    pub motion: Motion,
}

impl Pose {
    /// From the query (`dir` 0–7, `pose` `stand`/`walk`/`sit`); both may be left out. `None` = invalid.
    pub fn from_query(dir: Option<u8>, motion: Option<&str>) -> Option<Pose> {
        let dir = dir.unwrap_or(0);
        let motion = match motion.unwrap_or("stand") {
            "stand" => Motion::Stand,
            "walk" => Motion::Walk,
            "sit" => Motion::Sit,
            _ => return None,
        };
        (dir < 8).then_some(Pose { dir, motion })
    }

    /// The player ACT action: eight directions per motion (0–7 stand, 8–15 walk, 16–23 sit).
    fn action(self) -> u8 {
        let base = match self.motion {
            Motion::Stand => 0,
            Motion::Walk => 8,
            Motion::Sit => 16,
        };
        base + self.dir
    }
}

/// The zrenderer request for a look in a pose.
pub fn request(look: &Look, pose: Pose) -> Value {
    let headgear: Vec<u16> = [look.head_top, look.head_mid, look.head_bottom]
        .into_iter()
        .filter(|&h| h > 0)
        .collect();
    let palette = |p: u16| if p == 0 { -1 } else { i32::from(p) };
    json!({
        "job": [look.class.to_string()],
        "gender": i32::from(look.male),
        "head": look.hair,
        "outfit": look.body,
        "headgear": headgear,
        "garment": look.robe,
        "weapon": look.weapon,
        "shield": look.shield,
        "bodyPalette": palette(look.clothes_color),
        "headPalette": palette(look.hair_color),
        "action": pose.action(),
        // Standing and sitting: one frame, head straight. Walking: every frame, an animated PNG.
        "frame": if pose.motion == Motion::Walk { -1 } else { 0 },
        "headdir": 0,
        "enableShadow": true,
        "canvas": CANVAS,
        "outputFormat": 0,
    })
}

fn cache_key(req: &Value, version: u64) -> String {
    let mut h = Blake2s256::new();
    h.update(req.to_string().as_bytes());
    h.update(version.to_le_bytes());
    hex(&h.finalize()[..16])
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The PNG for a look: from the cache, else from the sidecar (and then cached).
pub async fn picture(st: &AppState, look: &Look, pose: Pose) -> Result<Vec<u8>, PreviewError> {
    let cfg = &st.api.config.preview;
    let Some(base) = cfg.zrenderer_url.as_deref() else {
        return Err(PreviewError::Off);
    };
    let req = request(look, pose);
    let version = crate::assets::read_manifest(st).await.version;
    let dir = st.api.config.server.data_dir.join("assets").join("look");
    let file = dir.join(format!("{}.png", cache_key(&req, version)));
    if let Ok(png) = tokio::fs::read(&file).await {
        return Ok(png);
    }
    let token = cfg
        .token()
        .map_err(|e| PreviewError::Sidecar(e.to_string()))?
        .unwrap_or_default();
    let res = st
        .api
        .http
        .post(format!(
            "{}/render?downloadimage",
            base.trim_end_matches('/')
        ))
        .header("x-accesstoken", token)
        .timeout(TIMEOUT)
        .json(&req)
        .send()
        .await
        .map_err(|e| PreviewError::Sidecar(e.to_string()))?;
    if !res.status().is_success() {
        return Err(PreviewError::Sidecar(format!("HTTP {}", res.status())));
    }
    let png = res
        .bytes()
        .await
        .map_err(|e| PreviewError::Sidecar(e.to_string()))?;
    if png.len() > MAX_BYTES || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(PreviewError::Sidecar("the answer is not a PNG".into()));
    }
    // A failed write only costs a render next time.
    if tokio::fs::create_dir_all(&dir).await.is_ok() {
        let tmp = file.with_extension("tmp");
        if tokio::fs::write(&tmp, &png).await.is_ok() {
            let _ = tokio::fs::rename(&tmp, &file).await;
        }
    }
    Ok(png.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_becomes_a_render_request() {
        let look = Look {
            class: 4012,
            male: false,
            hair: 18,
            hair_color: 3,
            clothes_color: 0,
            body: 0,
            weapon: 11,
            shield: 0,
            head_top: 311,
            head_mid: 0,
            head_bottom: 125,
            robe: 1,
        };
        let r = request(&look, Pose::default());
        assert_eq!(r["job"], json!(["4012"]));
        assert_eq!((&r["gender"], &r["head"]), (&json!(0), &json!(18)));
        assert_eq!(r["headgear"], json!([311, 125]), "empty slots are left out");
        assert_eq!(
            (&r["bodyPalette"], &r["headPalette"]),
            (&json!(-1), &json!(3))
        );
        assert_ne!(
            cache_key(&r, 1),
            cache_key(&r, 2),
            "a new import draws again"
        );
        assert_eq!((&r["action"], &r["frame"]), (&json!(0), &json!(0)));
    }

    #[test]
    fn poses_pick_the_games_actions() {
        let look = Look {
            class: 0,
            male: true,
            hair: 1,
            hair_color: 0,
            clothes_color: 0,
            body: 0,
            weapon: 0,
            shield: 0,
            head_top: 0,
            head_mid: 0,
            head_bottom: 0,
            robe: 0,
        };
        let at = |dir, motion| {
            let r = request(&look, Pose::from_query(dir, motion).unwrap());
            (r["action"].as_i64().unwrap(), r["frame"].as_i64().unwrap())
        };
        assert_eq!(
            at(None, None),
            (0, 0),
            "default: standing, facing the viewer"
        );
        assert_eq!(at(Some(4), Some("stand")), (4, 0));
        assert_eq!(at(Some(2), Some("walk")), (10, -1), "walking is animated");
        assert_eq!(at(Some(7), Some("sit")), (23, 0));
        assert!(Pose::from_query(Some(8), None).is_none());
        assert!(Pose::from_query(None, Some("dance")).is_none());
        assert_ne!(
            cache_key(&request(&look, Pose::default()), 1),
            cache_key(&request(&look, Pose::from_query(Some(1), None).unwrap()), 1),
            "every direction has its own picture"
        );
    }
}
