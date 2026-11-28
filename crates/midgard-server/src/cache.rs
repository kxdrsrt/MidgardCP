//! Small in-process cache for public pages (rankings, who is online, castles).
//!
//! - One load per key at a time: concurrent requests wait for it instead of all hitting the game database.
//! - Hits only take a short synchronous lock. While a key is reloaded, the others get the last value at once instead
//!   of queueing behind the reload; only a key without any value makes them wait.
//! - If a reload fails, the last value is served (marked by its age) – a realm database restart does not empty the
//!   ranking pages.
//! - Keys come from validated input only (realm ids, ranking kinds, known class ids), so the map stays small.

use std::any::Any;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use time::OffsetDateTime;

#[derive(Default)]
struct Slot {
    entry: Mutex<Option<Entry>>,
    loading: tokio::sync::Mutex<()>,
}

#[derive(Clone)]
struct Entry {
    loaded: Instant,
    at: OffsetDateTime,
    value: Arc<dyn Any + Send + Sync>,
}

#[derive(Default)]
pub struct Cache {
    slots: Mutex<HashMap<String, Arc<Slot>>>,
}

/// A cached value and when it was computed.
pub struct Cached<T> {
    pub value: Arc<T>,
    pub at: OffsetDateTime,
}

impl Cache {
    pub async fn get<T, E, F, Fut>(&self, key: &str, ttl: Duration, load: F) -> Result<Cached<T>, E>
    where
        T: Send + Sync + 'static,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, E>>,
        E: std::fmt::Display,
    {
        let slot = {
            let mut slots = self.slots.lock().expect("lock");
            match slots.get(key) {
                Some(slot) => slot.clone(),
                None => slots.entry(key.to_string()).or_default().clone(),
            }
        };
        let current = || {
            let entry = slot.entry.lock().expect("lock");
            let e = entry.as_ref()?;
            let value = e.value.clone().downcast::<T>().ok()?;
            Some((e.loaded.elapsed() < ttl, Cached { value, at: e.at }))
        };
        let _loading = match current() {
            Some((true, hit)) => return Ok(hit),
            Some((false, stale)) => match slot.loading.try_lock() {
                Ok(guard) => guard,
                Err(_) => return Ok(stale),
            },
            None => slot.loading.lock().await,
        };
        if let Some((true, hit)) = current() {
            return Ok(hit);
        }
        match load().await {
            Ok(v) => {
                let value = Arc::new(v);
                let at = OffsetDateTime::now_utc();
                *slot.entry.lock().expect("lock") = Some(Entry {
                    loaded: Instant::now(),
                    at,
                    value: value.clone(),
                });
                Ok(Cached { value, at })
            }
            Err(e) => match current() {
                Some((_, old)) => {
                    tracing::warn!(key, "reload failed, serving the value from {}: {e}", old.at);
                    Ok(old)
                }
                None => Err(e),
            },
        }
    }

    /// Drops a key, so the next `get` loads it again (after a change that must show at once).
    pub fn forget(&self, key: &str) {
        self.slots.lock().expect("lock").remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[tokio::test]
    async fn one_load_for_concurrent_requests_and_stale_on_error() {
        let cache = Arc::new(Cache::default());
        let loads = Arc::new(AtomicU32::new(0));
        let mut tasks = Vec::new();
        for _ in 0..20 {
            let (cache, loads) = (cache.clone(), loads.clone());
            tasks.push(tokio::spawn(async move {
                cache
                    .get("k", Duration::from_secs(60), || async {
                        loads.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        Ok::<_, String>(7u32)
                    })
                    .await
                    .unwrap()
                    .value
            }));
        }
        for t in tasks {
            assert_eq!(*t.await.unwrap(), 7);
        }
        assert_eq!(loads.load(Ordering::SeqCst), 1);

        let stale = cache
            .get("k", Duration::ZERO, || async {
                Err::<u32, _>("database down")
            })
            .await
            .unwrap();
        assert_eq!(*stale.value, 7, "last value instead of an error");
        let missing = cache
            .get("other", Duration::ZERO, || async {
                Err::<u32, _>("database down")
            })
            .await;
        assert!(missing.is_err());
    }

    #[tokio::test]
    async fn others_get_the_last_value_while_a_reload_runs() {
        let cache = Arc::new(Cache::default());
        cache
            .get("k", Duration::ZERO, || async { Ok::<_, String>(1u32) })
            .await
            .unwrap();
        let (started, release) = (
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(tokio::sync::Notify::new()),
        );
        let reload = tokio::spawn({
            let (cache, started, release) = (cache.clone(), started.clone(), release.clone());
            async move {
                cache
                    .get("k", Duration::ZERO, || async move {
                        started.notify_one();
                        release.notified().await;
                        Ok::<_, String>(2u32)
                    })
                    .await
                    .unwrap()
                    .value
            }
        });
        started.notified().await;

        let during = tokio::time::timeout(
            Duration::from_secs(1),
            cache.get("k", Duration::ZERO, || async {
                Err::<u32, _>("a second load must not start".to_string())
            }),
        )
        .await
        .expect("does not queue behind the reload")
        .unwrap();
        assert_eq!(*during.value, 1);

        release.notify_one();
        assert_eq!(*reload.await.unwrap(), 2);
        let after = cache
            .get("k", Duration::from_secs(60), || async {
                Err::<u32, _>("fresh".to_string())
            })
            .await
            .unwrap();
        assert_eq!(*after.value, 2);
    }
}
