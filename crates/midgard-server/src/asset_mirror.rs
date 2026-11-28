//! Optional mirror of the client pictures in an S3-compatible bucket (`[assets.s3]`, docs/06 §2).
//!
//! The volume stays the source: imports (also `midgardcp assets import` in another process) and single uploads write
//! `<data_dir>/assets`, and this job copies what changed to the bucket – the picture browsers see, so an uploaded
//! one replaces the imported one under the same key. It compares content hashes with the last run
//! (`assets/.mirror.json`), uploads only what changed and deletes what is gone. Browsers switch to the bucket
//! (`Manifest.media_base`) only once the current asset version is completely there; until then they load `/media`.
//! Guild emblems, site files and character pictures stay on the server.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use blake2::{Blake2s256, Digest};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::app::AppState;
use crate::assets::CUSTOM_DIR;
use crate::s3::Bucket;

/// Kinds of pictures that go to the bucket, as under `/media/<kind>/`.
const KINDS: [&str; 4] = ["item", "collection", "mob", "map"];
const STATE_FILE: &str = ".mirror.json";
/// Every URL carries `?v=<asset version>`, which changes with every import or upload.
const CACHE: &str = "public, max-age=31536000, immutable";
const PARALLEL: usize = 16;
const EVERY: Duration = Duration::from_secs(30);

/// What browsers need to know: where the bucket is public and which asset version it holds completely.
pub struct Status {
    pub public_url: String,
    synced: AtomicU64,
}

impl Status {
    pub fn new(public_url: &str) -> Self {
        Self {
            public_url: public_url.trim_end_matches('/').to_string(),
            synced: AtomicU64::new(0),
        }
    }

    /// The bucket's public URL if it holds `version` completely, else `/media`.
    pub fn media_base(&self, version: u64) -> &str {
        if version != 0 && self.synced.load(Ordering::Acquire) == version {
            &self.public_url
        } else {
            "/media"
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    target: String,
    /// Asset version the bucket holds completely (0: not yet).
    version: u64,
    /// Key → content hash of what the bucket holds.
    files: BTreeMap<String, String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub uploaded: usize,
    pub deleted: usize,
    pub failed: usize,
}

fn read_state(assets: &Path, target: &str) -> State {
    std::fs::read(assets.join(STATE_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<State>(&b).ok())
        .filter(|s| s.target == target)
        .unwrap_or_else(|| State {
            target: target.to_string(),
            ..State::default()
        })
}

fn write_state(assets: &Path, state: &State) -> std::io::Result<()> {
    let tmp = assets.join(format!("{STATE_FILE}.tmp"));
    std::fs::write(&tmp, serde_json::to_vec(state).unwrap_or_default())?;
    std::fs::rename(tmp, assets.join(STATE_FILE))
}

/// Key → file of every picture browsers would get from `/media` (uploaded ones over imported ones).
fn wanted(assets: &Path) -> BTreeMap<String, PathBuf> {
    let mut out = BTreeMap::new();
    for base in [assets.to_path_buf(), assets.join(CUSTOM_DIR)] {
        for kind in KINDS {
            let Ok(rd) = std::fs::read_dir(base.join(kind)) else {
                continue;
            };
            for e in rd.filter_map(Result::ok) {
                let name = e.file_name().to_string_lossy().into_owned();
                let Some(id) = name.strip_suffix(".webp") else {
                    continue;
                };
                let valid = if kind == "map" {
                    midgard_assets::is_map_name(id)
                } else {
                    !id.is_empty() && id.len() <= 10 && id.bytes().all(|b| b.is_ascii_digit())
                };
                if valid {
                    out.insert(format!("{kind}/{name}"), e.path());
                }
            }
        }
    }
    out
}

fn hash(bytes: &[u8]) -> String {
    hex::encode(Blake2s256::digest(bytes))
}

/// One pass: brings the bucket to the current files. Partial progress is kept, so the next pass continues there.
pub async fn sync_once(st: &AppState, bucket: &Bucket, status: &Status) -> Result<Report, String> {
    let assets = st.api.config.server.data_dir.join("assets");
    let version = crate::assets::read_manifest(st).await.version;
    if version == 0 {
        return Ok(Report::default());
    }
    let target = bucket.target();
    let (mut state, wanted) = {
        let assets = assets.clone();
        tokio::task::spawn_blocking(move || (read_state(&assets, &target), wanted(&assets)))
            .await
            .map_err(|e| e.to_string())?
    };
    if state.version == version && state.files.len() == wanted.len() {
        status.synced.store(version, Ordering::Release);
    }
    let mut report = Report::default();
    // Read and hash on the blocking pool, upload what differs, PARALLEL at a time.
    let known = Arc::new(state.files.clone());
    let todo: Vec<(String, PathBuf)> = wanted.iter().map(|(k, p)| (k.clone(), p.clone())).collect();
    let uploads = futures_util::stream::iter(todo.into_iter().map(|(key, path)| {
        let known = known.clone();
        async move {
            let read = tokio::task::spawn_blocking(move || {
                let bytes = std::fs::read(&path)?;
                let h = hash(&bytes);
                Ok::<_, std::io::Error>((bytes, h))
            })
            .await;
            let (bytes, h) = match read {
                Ok(Ok(v)) => v,
                // Removed meanwhile: the next pass deletes it.
                Ok(Err(_)) => return (key, None, Ok(false)),
                Err(e) => return (key, None, Err(e.to_string())),
            };
            if known.get(&key) == Some(&h) {
                return (key, Some(h), Ok(false));
            }
            let res = bucket.put(&key, bytes, "image/webp", CACHE).await;
            (key, Some(h), res.map(|()| true))
        }
    }))
    .buffer_unordered(PARALLEL)
    .collect::<Vec<_>>()
    .await;
    let mut errors = Vec::new();
    for (key, h, res) in uploads {
        match (res, h) {
            (Ok(true), Some(h)) => {
                report.uploaded += 1;
                state.files.insert(key, h);
            }
            (Ok(_), _) => {}
            (Err(e), _) => {
                report.failed += 1;
                // The bucket may hold the old picture or none: upload it again next time.
                state.files.remove(&key);
                errors.push(e);
            }
        }
    }
    let gone: Vec<String> = state
        .files
        .keys()
        .filter(|k| !wanted.contains_key(*k))
        .cloned()
        .collect();
    let deletes = futures_util::stream::iter(gone.into_iter().map(|key| async move {
        let res = bucket.delete(&key).await;
        (key, res)
    }))
    .buffer_unordered(PARALLEL)
    .collect::<Vec<_>>()
    .await;
    for (key, res) in deletes {
        match res {
            Ok(()) => {
                report.deleted += 1;
                state.files.remove(&key);
            }
            Err(e) => {
                report.failed += 1;
                errors.push(e);
            }
        }
    }
    // Complete only if nothing failed and no import or upload happened meanwhile.
    let still = crate::assets::read_manifest(st).await.version == version;
    state.version = if errors.is_empty() && still {
        version
    } else {
        0
    };
    let done = state.version;
    let assets2 = assets.clone();
    tokio::task::spawn_blocking(move || write_state(&assets2, &state))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{STATE_FILE}: {e}"))?;
    if done == version {
        status.synced.store(version, Ordering::Release);
    }
    if let Some(first) = errors.first() {
        return Err(format!(
            "{} of the changes failed, e.g. {first}",
            errors.len()
        ));
    }
    Ok(report)
}

/// Runs a pass every 30 s (quick when nothing changed); after errors it waits longer, up to 15 minutes.
pub fn spawn(st: AppState) {
    let (Some(cfg), Some(status)) = (st.api.config.asset_bucket().cloned(), st.api.mirror.clone())
    else {
        return;
    };
    let secret = match cfg.secret_access_key() {
        Ok(Some(s)) if !s.is_empty() => s,
        _ => {
            tracing::error!(
                "assets.s3: the secret access key is missing; pictures stay on this server"
            );
            return;
        }
    };
    let bucket = Bucket::new(&cfg, secret, st.api.http.clone());
    tokio::spawn(async move {
        let mut wait = EVERY;
        loop {
            match sync_once(&st, &bucket, &status).await {
                Ok(r) => {
                    if r.uploaded + r.deleted > 0 {
                        tracing::info!(
                            "assets.s3: {} uploaded, {} deleted ({})",
                            r.uploaded,
                            r.deleted,
                            bucket.target()
                        );
                    }
                    wait = EVERY;
                }
                Err(e) => {
                    tracing::warn!("assets.s3: {e}; trying again in {} s", wait.as_secs());
                    wait = (wait * 2).min(Duration::from_secs(15 * 60));
                }
            }
            tokio::time::sleep(wait).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browsers_switch_only_to_a_complete_version() {
        let s = Status::new("https://cdn.example.org/cp/");
        assert_eq!(s.media_base(5), "/media");
        s.synced.store(5, Ordering::Release);
        assert_eq!(s.media_base(5), "https://cdn.example.org/cp");
        assert_eq!(s.media_base(6), "/media", "a newer import is not there yet");
        assert_eq!(s.media_base(0), "/media");
    }

    #[test]
    fn uploaded_pictures_win_and_odd_files_stay_out() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path();
        for (p, body) in [
            ("item/501.webp", "imported"),
            ("custom/item/501.webp", "uploaded"),
            ("custom/mob/1002.webp", "uploaded mob"),
            ("map/prt_fild08.webp", "map"),
            ("item/x.webp", "not an id"),
            ("item/502.png", "not webp"),
            ("site/hero-1.jpg", "stays"),
        ] {
            std::fs::create_dir_all(a.join(p).parent().unwrap()).unwrap();
            std::fs::write(a.join(p), body).unwrap();
        }
        let w = wanted(a);
        assert_eq!(
            w.keys().collect::<Vec<_>>(),
            ["item/501.webp", "map/prt_fild08.webp", "mob/1002.webp"]
        );
        assert_eq!(std::fs::read(&w["item/501.webp"]).unwrap(), b"uploaded");
    }
}
