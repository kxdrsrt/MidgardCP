//! Server status: every `public.status_interval_seconds` the login/char/map ports of each realm are opened (TCP)
//! and the online count is read. The latest result is kept in memory for the status page; a sample goes to
//! Postgres on every state change and every 5 minutes (history, peaks, online since).

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use midgard_core::RealmConfig;
use midgard_rathena::public::{self, OnlineCount};
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::app::AppState;

const SAMPLE_EVERY: Duration = Duration::from_secs(5 * 60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const KEEP_DAYS: i32 = 90;

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ServerUp {
    /// `login`, `char` or `map`.
    pub server: String,
    pub up: bool,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct RealmStatus {
    pub id: String,
    pub name: String,
    /// `online` (every configured server answers), `degraded`, `offline`, or `unknown` (no ports configured or
    /// not checked yet).
    pub state: String,
    pub servers: Vec<ServerUp>,
    /// Players (without autotrade vendors and GMs); 0 while the map server is down. `None` = database not reachable.
    pub players: Option<u32>,
    pub autotraders: Option<u32>,
    pub peak_24h: Option<u32>,
    pub peak: Option<u32>,
    pub peak_at: Option<String>,
    /// Start of the current online period (RFC 3339).
    pub online_since: Option<String>,
    pub checked_at: Option<String>,
}

impl RealmStatus {
    fn initial(cfg: &RealmConfig) -> Self {
        Self {
            id: cfg.id.clone(),
            name: cfg.name.clone(),
            state: "unknown".into(),
            servers: Vec::new(),
            players: None,
            autotraders: None,
            peak_24h: None,
            peak: None,
            peak_at: None,
            online_since: None,
            checked_at: None,
        }
    }
}

/// The latest status of every enabled realm, in configuration order.
pub struct Board(RwLock<Vec<RealmStatus>>);

impl Board {
    pub fn new(realms: &[RealmConfig]) -> Self {
        Self(RwLock::new(
            realms
                .iter()
                .filter(|r| r.enabled)
                .map(RealmStatus::initial)
                .collect(),
        ))
    }

    pub fn snapshot(&self) -> Vec<RealmStatus> {
        self.0.read().expect("lock").clone()
    }

    fn put(&self, s: RealmStatus) {
        let mut all = self.0.write().expect("lock");
        if let Some(slot) = all.iter_mut().find(|r| r.id == s.id) {
            *slot = s;
        }
    }
}

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

/// Overall state from the configured servers.
pub fn overall(servers: &[ServerUp]) -> &'static str {
    match (servers.is_empty(), servers.iter().filter(|s| s.up).count()) {
        (true, _) => "unknown",
        (false, n) if n == servers.len() => "online",
        (false, 0) => "offline",
        _ => "degraded",
    }
}

async fn port_open(addr: &str) -> bool {
    matches!(
        tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect(addr)).await,
        Ok(Ok(_))
    )
}

struct Track {
    state: &'static str,
    last_sample: Option<Instant>,
    peak: Option<(i32, OffsetDateTime)>,
    online_since: Option<OffsetDateTime>,
    /// Castle → owner guild as last recorded (WoE history); empty until the first check.
    castles: HashMap<u32, u32>,
}

/// Per-realm state between checks.
pub struct Monitor {
    track: HashMap<String, Track>,
    /// Store samples and peaks (the web server); `false` only looks (the MCP server, which may run next to it).
    record: bool,
}

impl Default for Monitor {
    fn default() -> Self {
        Self {
            track: HashMap::new(),
            record: true,
        }
    }
}

impl Monitor {
    pub fn read_only() -> Self {
        Self {
            track: HashMap::new(),
            record: false,
        }
    }

    /// One check of every enabled realm.
    pub async fn tick(&mut self, st: &AppState) {
        for cfg in st.api.config.realms.iter().filter(|r| r.enabled) {
            if !self.track.contains_key(&cfg.id) {
                let since = midgard_store::status::online_since(&st.pg, &cfg.id)
                    .await
                    .ok()
                    .flatten();
                self.track.insert(
                    cfg.id.clone(),
                    Track {
                        state: "unknown",
                        last_sample: None,
                        peak: None,
                        online_since: since,
                        castles: HashMap::new(),
                    },
                );
            }
            let t = self.track.get_mut(&cfg.id).expect("inserted above");
            check(st, cfg, t, self.record).await;
        }
    }
}

pub fn spawn(st: AppState) {
    let every = Duration::from_secs(u64::from(st.api.config.public.status_interval_seconds));
    tokio::spawn(async move {
        let mut monitor = Monitor::default();
        let mut last_prune: Option<Instant> = None;
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            monitor.tick(&st).await;
            if last_prune.is_none_or(|t| t.elapsed() > Duration::from_secs(3600)) {
                last_prune = Some(Instant::now());
                if let Err(e) = midgard_store::status::prune(&st.pg, KEEP_DAYS).await {
                    tracing::warn!("status history not pruned: {e}");
                }
            }
        }
    });
}

async fn check(st: &AppState, cfg: &RealmConfig, t: &mut Track, record: bool) {
    let targets = cfg.status.as_ref().map(|s| s.targets()).unwrap_or_default();
    let ups = futures_util::future::join_all(targets.iter().map(|(_, addr)| port_open(addr))).await;
    let servers: Vec<ServerUp> = targets
        .iter()
        .zip(ups)
        .map(|((name, _), up)| ServerUp {
            server: (*name).to_string(),
            up,
        })
        .collect();
    let state = overall(&servers);
    let map_down = servers.iter().any(|s| s.server == "map" && !s.up);

    let count = match st.api.realms.get(&cfg.id) {
        Some(pools) => tokio::time::timeout(
            Duration::from_secs(5),
            public::online_count(&pools.read, cfg.online_gm_limit()),
        )
        .await
        .ok()
        .and_then(Result::ok),
        None => None,
    };
    // Stale `online = 1` rows survive a map server crash until the char server restarts.
    let count = count.map(|c| if map_down { OnlineCount::default() } else { c });
    let players = count.map(|c| c.players as i32);

    let now = OffsetDateTime::now_utc();
    if state == "online" && t.state != "online" && t.online_since.is_none() {
        t.online_since = Some(now);
    }
    if state != "online" {
        t.online_since = None;
    }
    let changed = state != t.state;
    // The first check after a start only learns the state; outages and recoveries after that go to Discord.
    if changed && record && t.state != "unknown" && state != "unknown" {
        crate::discord::notify(
            st,
            crate::discord::Event {
                kind: "realm",
                title: format!("{}: {state}", cfg.name),
                text: servers
                    .iter()
                    .map(|s| format!("{} {}", s.server, if s.up { "✓" } else { "✗" }))
                    .collect::<Vec<_>>()
                    .join(" · "),
                path: Some("/".into()),
                color: if state == "online" {
                    0x3ba55d
                } else {
                    0xd83c3e
                },
                mention: state != "online",
            },
        );
    }
    t.state = state;

    if record && (changed || t.last_sample.is_none_or(|at| at.elapsed() >= SAMPLE_EVERY)) {
        t.last_sample = Some(Instant::now());
        if let Err(e) = midgard_store::status::insert_sample(
            &st.pg,
            &cfg.id,
            state,
            players,
            count.map(|c| c.autotraders as i32),
        )
        .await
        {
            tracing::warn!(realm = %cfg.id, "status sample not stored: {e}");
        }
        if changed {
            tracing::info!(realm = %cfg.id, state, "realm status changed");
        }
    }
    if let Some(p) = players
        && record
        && t.peak.is_none_or(|(peak, _)| p > peak)
    {
        match midgard_store::status::raise_peak(&st.pg, &cfg.id, p).await {
            Ok(peak) => t.peak = Some(peak),
            Err(e) => tracing::warn!(realm = %cfg.id, "peak not stored: {e}"),
        }
    }
    if record {
        track_castles(st, cfg, t).await;
    }
    let peak_24h = midgard_store::status::peak_24h(&st.pg, &cfg.id)
        .await
        .ok()
        .flatten();

    st.api.status.put(RealmStatus {
        id: cfg.id.clone(),
        name: cfg.name.clone(),
        state: state.into(),
        servers,
        players: count.map(|c| c.players),
        autotraders: count.map(|c| c.autotraders),
        peak_24h: peak_24h.max(players).map(|p| p as u32),
        peak: t.peak.map(|(p, _)| p as u32),
        peak_at: t.peak.map(|(_, at)| rfc3339(at)),
        online_since: t.online_since.map(rfc3339),
        checked_at: Some(rfc3339(now)),
    });
}

/// Records castle owner changes (rAthena keeps no history). Only castles whose owner differs from the last check
/// reach Postgres; the first check of a process sends all of them, and the store ignores unchanged ones.
async fn track_castles(st: &AppState, cfg: &RealmConfig, t: &mut Track) {
    let Some(pools) = st.api.realms.get(&cfg.id) else {
        return;
    };
    let owners = match tokio::time::timeout(
        Duration::from_secs(5),
        public::castle_owners(&pools.read),
    )
    .await
    {
        Ok(Ok(o)) => o,
        _ => return,
    };
    for o in owners {
        if t.castles.get(&o.castle_id) == Some(&o.guild_id) {
            continue;
        }
        match midgard_store::castles::record(
            &st.pg,
            &cfg.id,
            o.castle_id as i32,
            o.guild_id as i32,
            o.guild_name.as_deref(),
        )
        .await
        {
            Ok(changed) => {
                if changed && t.castles.contains_key(&o.castle_id) {
                    tracing::info!(realm = %cfg.id, castle = o.castle_id, guild = o.guild_id, "castle changed hands");
                }
                t.castles.insert(o.castle_id, o.guild_id);
            }
            Err(e) => tracing::warn!(realm = %cfg.id, "castle owner not stored: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[bool]) -> Vec<ServerUp> {
        v.iter()
            .map(|&up| ServerUp {
                server: "x".into(),
                up,
            })
            .collect()
    }

    #[test]
    fn overall_state() {
        assert_eq!(overall(&s(&[])), "unknown");
        assert_eq!(overall(&s(&[true, true, true])), "online");
        assert_eq!(overall(&s(&[true, false, true])), "degraded");
        assert_eq!(overall(&s(&[false, false])), "offline");
    }

    #[tokio::test]
    async fn closed_port_is_down_within_the_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let open = listener.local_addr().unwrap().to_string();
        assert!(port_open(&open).await);
        drop(listener);
        // Tests run in parallel: another one may take the freed port before the check. A fresh port is tried then.
        let t = Instant::now();
        let mut closed = false;
        for _ in 0..10 {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = l.local_addr().unwrap().to_string();
            drop(l);
            if !port_open(&addr).await {
                closed = true;
                break;
            }
        }
        assert!(closed, "a freed port never read as closed");
        assert!(t.elapsed() < CONNECT_TIMEOUT * 10 + Duration::from_secs(1));
    }
}
