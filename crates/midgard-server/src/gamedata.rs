//! A realm's item and monster data (`midgard_yaml::catalog::GameData`) and the client's item texts, loaded on
//! first use and cached; character pages, the database pages and the MCP tools share them.

use std::collections::HashMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use midgard_assets::ItemText;
use midgard_core::{GameMode, RealmConfig};
use midgard_yaml::catalog::GameData;

use crate::app::AppState;

const TTL: Duration = Duration::from_secs(15 * 60);

type Job = Box<dyn FnOnce() + Send>;

/// Runs `f` on the one thread that loads game data. Loading a realm parses ~25 MB of YAML values that are freed right
/// after, and glibc keeps freed memory in the arena of the thread that used it: on pool threads, loads close together
/// (several realms, reloads after the TTL) each kept their own ~20 MB. On one thread each load reuses the last one's
/// memory – measured in the container with two realms: 72 → 54 MiB.
async fn on_loader_thread<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    static LOADER: OnceLock<Sender<Job>> = OnceLock::new();
    let loader = LOADER.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        std::thread::Builder::new()
            .name("game-data".into())
            .spawn(move || {
                for job in rx {
                    job();
                }
            })
            .expect("start the game data thread");
        tx
    });
    let (tx, rx) = tokio::sync::oneshot::channel();
    loader
        .send(Box::new(move || {
            let _ = tx.send(std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)));
        }))
        .map_err(|_| "the game data thread stopped".to_string())?;
    match rx.await {
        Ok(Ok(v)) => Ok(v),
        _ => Err("loading game data failed".to_string()),
    }
}

/// `None` without realm data or when it does not load (logged).
pub async fn game_data(st: &AppState, cfg: &RealmConfig) -> Option<Arc<GameData>> {
    let dir = cfg.data.as_ref()?.local_dir()?.to_path_buf();
    let mode = cfg.mode;
    let id = cfg.id.clone();
    let loaded = st
        .api
        .cache
        .get(&format!("game-data:{id}"), TTL, || async move {
            on_loader_thread(move || {
                let mode = mode
                    .or_else(|| midgard_yaml::detect_mode(&dir))
                    .unwrap_or(GameMode::Renewal);
                GameData::load(&dir, mode).map_err(|e| e.to_string())
            })
            .await?
        })
        .await;
    match loaded {
        Ok(c) => Some(c.value),
        Err(e) => {
            tracing::warn!(realm = %id, "game data not loaded: {e}");
            None
        }
    }
}

/// Names and descriptions from the client (`midgardcp assets import`); empty before the first import.
pub async fn item_texts(st: &AppState) -> Arc<HashMap<u32, ItemText>> {
    let dir = st.api.config.server.data_dir.join("assets");
    st.api
        .cache
        .get("item-text", Duration::from_secs(5 * 60), || async move {
            on_loader_thread(move || midgard_assets::read_item_text(&dir).unwrap_or_default()).await
        })
        .await
        .map(|c| c.value)
        .unwrap_or_default()
}
