use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use midgard_core::{Config, GameMode, RealmConfig};
use midgard_rathena::{ProbeReport, Problem, RealmPools, Severity, probe};
use midgard_yaml::{ItemDb, MobDb, RealmSettings, detect_mode};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::app::{AppState, router};

pub fn load_config(file: Option<&Path>) -> Result<Config> {
    let default = Path::new("midgard.toml");
    let file = file.or_else(|| default.exists().then_some(default));
    Ok(Config::load(file)?)
}

pub async fn serve(config: Config) -> Result<ExitCode> {
    let key = config.security.secret_key()?;
    let mailer = crate::mail::Mailer::from_config(
        &config.mail,
        config.server.public_url.as_deref().unwrap_or_default(),
    )
    .context("mail")?;
    let pg = midgard_store::connect_lazy(&config.database).context("database")?;
    if config.database.migrate_on_start {
        midgard_store::migrate(&pg).await.context("migrations")?;
    }
    if let Some(token) = midgard_store::setup::ensure_token(&pg, false).await? {
        let url = config
            .server
            .public_url
            .as_deref()
            .unwrap_or("http://<host>");
        tracing::warn!("no administrator yet. SETUP TOKEN (valid 24 h, shown once): {token}");
        tracing::warn!("open {url}/setup and enter the token");
    }

    let mut realms = Vec::new();
    for r in config.realms.iter().filter(|r| r.enabled) {
        realms.push(RealmPools::connect_lazy(r)?);
    }
    let realms = Arc::new(realms);
    spawn_probes(pg.clone(), realms.clone(), config.realms.clone());

    let listener = tokio::net::TcpListener::bind(&config.server.bind)
        .await
        .with_context(|| format!("bind {}", config.server.bind))?;
    tracing::info!("listening on {}", config.server.bind);
    crate::asset_import::clean_leftovers(&config.server.data_dir);
    let api = Arc::new(crate::api::ApiShared::new(
        config.clone(),
        key,
        mailer,
        &realms,
    ));
    {
        let api = api.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                tick.tick().await;
                api.limits.housekeeping();
            }
        });
    }
    let state = AppState { pg, realms, api };
    crate::status::spawn(state.clone());
    crate::api::asset_upload::spawn_client_watch(state.clone());
    crate::asset_mirror::spawn(state.clone());
    crate::api::inbox::spawn_jobs(state.clone());
    crate::api::wallet::spawn_check(state.clone());
    crate::api::vote::spawn_jobs(state.clone());
    crate::api::seasons::spawn_jobs(state.clone());
    crate::api::tickets::spawn_jobs(state.clone());
    crate::signup::spawn_jobs(state.clone());
    crate::api::donations::spawn_jobs(state.clone());
    let app = router(state);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await?;
    Ok(ExitCode::SUCCESS)
}

/// Adds what the realm's rAthena configuration says (if its data directory is available) to a probe report.
fn apply_settings(report: &mut ProbeReport, cfg: &RealmConfig) -> Option<RealmSettings> {
    let root = cfg.data.as_ref()?.local_dir()?;
    let settings = RealmSettings::read(root);
    if cfg.delivery == midgard_core::DeliveryMode::Rodex && !settings.rodex_enabled {
        report.delivery_ready = false;
        report.problems.insert(
            0,
            Problem {
                severity: Severity::Error,
                code: "rodex_disabled_in_conf",
                message: "delivery = rodex, but the server has feature.rodex: off; use delivery = \"claim\"".into(),
            },
        );
    }
    Some(settings)
}

/// Probes every realm once at start and stores the report; a realm that is down is only logged.
fn spawn_probes(pg: sqlx::PgPool, realms: Arc<Vec<RealmPools>>, configs: Vec<RealmConfig>) {
    let configs: Vec<RealmConfig> = configs.into_iter().filter(|c| c.enabled).collect();
    tokio::spawn(async move {
        // Realm data first: the probe reads the realm's rAthena configuration from it.
        for cfg in &configs {
            sync_logged(cfg).await;
        }
        spawn_periodic_sync(&configs);
        for pools in realms.iter() {
            let Some(cfg) = configs.iter().find(|c| c.id == pools.id).cloned() else {
                continue;
            };
            let (pg, pools) = (pg.clone(), pools.clone());
            // Again after a failure (the database may start later) and regularly (schema or grants may change).
            tokio::spawn(async move {
                loop {
                    let ok = probe_once(&pg, &pools, &cfg).await;
                    let wait = if ok { PROBE_EVERY } else { PROBE_RETRY };
                    tokio::time::sleep(wait).await;
                }
            });
        }
    });
}

const PROBE_EVERY: std::time::Duration = std::time::Duration::from_secs(15 * 60);
const PROBE_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

async fn probe_once(pg: &sqlx::PgPool, pools: &RealmPools, cfg: &RealmConfig) -> bool {
    match probe::probe(
        &pools.id,
        &pools.read,
        pools.logs(),
        cfg.delivery,
        cfg.packetver,
    )
    .await
    {
        Ok(mut report) => {
            apply_settings(&mut report, cfg);
            for p in report
                .problems
                .iter()
                .filter(|p| p.severity >= Severity::Warning)
            {
                tracing::warn!(realm = %pools.id, code = p.code, "{}", p.message);
            }
            tracing::info!(realm = %pools.id, status = report.status, "realm probed");
            let json = serde_json::to_value(&report).unwrap_or_default();
            let stored = sqlx::query(
                "INSERT INTO realm_capability (realm_id, report, probed_at) VALUES ($1, $2, now()) \
                 ON CONFLICT (realm_id) DO UPDATE SET report = EXCLUDED.report, probed_at = now()",
            )
            .bind(&pools.id)
            .bind(json)
            .execute(pg)
            .await;
            if let Err(e) = stored {
                tracing::warn!(realm = %pools.id, "could not store probe: {e}");
            }
            true
        }
        Err(e) => {
            tracing::warn!(realm = %pools.id, "realm not reachable (next try in 1 min): {e}");
            false
        }
    }
}

async fn sync_logged(cfg: &RealmConfig) {
    match crate::realm_data::sync_realm(cfg).await {
        Ok(Some(s)) if s.changed => {
            tracing::info!(realm = %cfg.id, commit = %s.commit, "realm data updated")
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(realm = %cfg.id, "realm data not synced: {e:#}"),
    }
}

fn spawn_periodic_sync(configs: &[RealmConfig]) {
    for cfg in configs {
        let Some(midgard_core::config::RealmData::Git {
            interval_minutes, ..
        }) = &cfg.data
        else {
            continue;
        };
        if *interval_minutes == 0 {
            continue;
        }
        let every = std::time::Duration::from_secs(u64::from(*interval_minutes) * 60);
        let cfg = cfg.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            tick.tick().await;
            loop {
                tick.tick().await;
                sync_logged(&cfg).await;
            }
        });
    }
}

pub async fn realm_sync(config: &Config, id: &str) -> Result<ExitCode> {
    let cfg = config
        .realm(id)
        .with_context(|| format!("unknown realm {id:?}"))?;
    match crate::realm_data::sync_realm(cfg).await? {
        Some(s) => {
            let dir = cfg
                .data
                .as_ref()
                .and_then(|d| d.local_dir())
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            println!(
                "{} at {} ({})",
                dir,
                &s.commit[..s.commit.len().min(12)],
                if s.changed { "updated" } else { "unchanged" }
            );
            Ok(ExitCode::SUCCESS)
        }
        None => bail!("realm {id} does not use data.source = \"git\""),
    }
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! { _ = ctrl_c => {}, _ = term => {} }
    tracing::info!("shutting down");
}

pub async fn migrate(config: &Config) -> Result<ExitCode> {
    let pg = midgard_store::connect_lazy(&config.database)?;
    midgard_store::migrate(&pg).await?;
    println!("migrations applied");
    Ok(ExitCode::SUCCESS)
}

pub async fn setup_token(config: &Config, force: bool) -> Result<ExitCode> {
    let pg = midgard_store::connect_lazy(&config.database)?;
    midgard_store::migrate(&pg).await?;
    if midgard_store::setup::admin_exists(&pg).await? {
        bail!("an administrator exists; setup is closed");
    }
    match midgard_store::setup::ensure_token(&pg, force).await? {
        Some(token) => {
            println!("{token}");
            Ok(ExitCode::SUCCESS)
        }
        None => bail!("a valid setup token exists already; use --force to replace it"),
    }
}

pub async fn realm_probe(config: &Config, id: &str, json: bool) -> Result<ExitCode> {
    let cfg = config
        .realm(id)
        .with_context(|| format!("unknown realm {id:?}"))?;
    let pools = RealmPools::connect_lazy(cfg)?;
    let mut report = probe::probe(
        &cfg.id,
        &pools.read,
        pools.logs(),
        cfg.delivery,
        cfg.packetver,
    )
    .await
    .with_context(|| format!("realm {id}: database not reachable"))?;
    let settings = apply_settings(&mut report, cfg);
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "realm {} ({}), {} on {}",
            report.realm, report.status, report.database, report.server_version
        );
        let c = &report.capabilities;
        println!(
            "  rodex {}  enchantgrade {}  random options {}  vip {}  odinguard {}  receipt {}  claim {}",
            c.rodex, c.enchantgrade, c.random_options, c.vip, c.odinguard, c.receipt, c.claim
        );
        println!(
            "  log tables: {}",
            if c.logs.is_empty() {
                "-".into()
            } else {
                c.logs.join(", ")
            }
        );
        if let Some(s) = settings {
            println!(
                "  rathena conf: RODEX {}, mail_return_days {}, MVP log {}",
                if s.rodex_enabled { "on" } else { "off" },
                s.mail_return_days,
                if s.mvp_log {
                    "on"
                } else {
                    "off (MVP ranking empty)"
                }
            );
        }
        println!(
            "  delivery {:?}: {}",
            report.delivery,
            if report.delivery_ready {
                "ready"
            } else {
                "NOT ready"
            }
        );
        println!(
            "  without transactions (MyISAM): {}",
            report.non_transactional.len()
        );
        for p in &report.problems {
            println!("  [{:?}] {}: {}", p.severity, p.code, p.message);
        }
    }
    Ok(if report.status == "degraded" || !report.delivery_ready {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

#[derive(Serialize)]
struct YamlReport {
    root: String,
    mode: GameMode,
    items: usize,
    monsters: usize,
    mvps: usize,
    item_files: Vec<midgard_yaml::FileInfo>,
    mob_files: Vec<midgard_yaml::FileInfo>,
    missing_imports: Vec<String>,
    /// Imports rAthena would also skip because they cannot be parsed: (file, error).
    failed_imports: Vec<(String, String)>,
    /// Drops that name an item AegisName that is not in the item database.
    unknown_drop_items: Vec<String>,
    settings: RealmSettings,
    millis: u128,
}

pub fn yaml_check(
    realm: Option<&RealmConfig>,
    path: Option<&Path>,
    mode: Option<&str>,
    json: bool,
) -> Result<ExitCode> {
    let root = match (realm, path) {
        (_, Some(p)) => p.to_path_buf(),
        (Some(r), None) => r
            .data
            .as_ref()
            .and_then(|d| d.local_dir())
            .with_context(|| {
                format!(
                    "realm {} has no local data directory (data.path / data.checkout)",
                    r.id
                )
            })?
            .to_path_buf(),
        (None, None) => bail!("give a realm id or --path"),
    };
    let mode = match mode {
        Some("renewal") => GameMode::Renewal,
        Some(_) => GameMode::PreRenewal,
        None => realm
            .and_then(|r| r.mode)
            .or_else(|| detect_mode(&root))
            .context("cannot detect renewal/pre-renewal (no src/config/renewal.hpp); use --mode")?,
    };

    let start = Instant::now();
    let items = ItemDb::load(&root, mode)?;
    let mobs = MobDb::load(&root, mode)?;
    let millis = start.elapsed().as_millis();

    let mut unknown: Vec<String> = mobs
        .mobs
        .iter()
        .flat_map(|m| m.drops.iter().chain(&m.mvp_drops))
        .filter(|d| items.by_aegis(&d.item).is_none())
        .map(|d| d.item.clone())
        .collect();
    unknown.sort();
    unknown.dedup();

    let report = YamlReport {
        root: root.display().to_string(),
        mode,
        items: items.items.len(),
        monsters: mobs.mobs.len(),
        mvps: mobs.mobs.iter().filter(|m| m.is_mvp()).count(),
        missing_imports: items
            .source
            .missing_imports
            .iter()
            .chain(&mobs.source.missing_imports)
            .map(|p| p.display().to_string())
            .collect(),
        failed_imports: items
            .source
            .failed_imports
            .iter()
            .chain(&mobs.source.failed_imports)
            .map(|(p, e)| (p.display().to_string(), e.clone()))
            .collect(),
        item_files: items.source.files.clone(),
        mob_files: mobs.source.files.clone(),
        unknown_drop_items: unknown,
        settings: RealmSettings::read(&root),
        millis,
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "{} ({:?}): {} items, {} monsters ({} MVPs) in {} ms",
            report.root, mode, report.items, report.monsters, report.mvps, report.millis
        );
        for f in report.item_files.iter().chain(&report.mob_files) {
            println!(
                "  {:<32} {:<8} v{:<2} {:>6} entries, {:>4} updates",
                f.path.display(),
                f.header_type.as_deref().unwrap_or("?"),
                f.version.unwrap_or(0),
                f.entries,
                f.updates
            );
        }
        for m in &report.missing_imports {
            println!("  missing import: {m}");
        }
        println!(
            "  conf: RODEX {}, mail_return_days {}, MVP log {}",
            if report.settings.rodex_enabled {
                "on"
            } else {
                "off"
            },
            report.settings.mail_return_days,
            if report.settings.mvp_log {
                "on"
            } else {
                "off (MVP ranking empty)"
            }
        );
        for (file, err) in &report.failed_imports {
            println!(
                "  FAILED import (rAthena skips it too): {file}\n    {}",
                err.lines().next().unwrap_or("")
            );
        }
        if !report.unknown_drop_items.is_empty() {
            println!(
                "  drops with unknown items: {}",
                report.unknown_drop_items.join(", ")
            );
        }
    }
    Ok(if report.failed_imports.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    })
}

/// Minimal HTTP GET so the distroless image needs no curl.
pub async fn healthcheck(url: &str) -> Result<ExitCode> {
    let rest = url.strip_prefix("http://").context("only http:// URLs")?;
    let (hostport, path) = rest
        .split_once('/')
        .map(|(h, p)| (h, format!("/{p}")))
        .unwrap_or((rest, "/".into()));
    let connect = tokio::net::TcpStream::connect(hostport);
    let mut stream = tokio::time::timeout(std::time::Duration::from_secs(3), connect).await??;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {hostport}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        stream.read_to_end(&mut buf),
    )
    .await??;
    let ok = buf.starts_with(b"HTTP/1.1 200") || buf.starts_with(b"HTTP/1.0 200");
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

pub fn assets_render_resources(client: &Path, out: &Path) -> Result<ExitCode> {
    let started = std::time::Instant::now();
    let fs = midgard_assets::client::ClientFs::open(client)?;
    let r = midgard_assets::client::export_render_resources(&fs, out)?;
    if !r.missing_lua.is_empty() {
        eprintln!(
            "note: the client has no {} (older clients lack some; zrenderer may not draw every job)",
            r.missing_lua.join(", ")
        );
    }
    println!(
        "{} files ({:.0} MiB) -> {} ({:.1} s); mount it as zrenderer's resources folder",
        r.files,
        r.bytes as f64 / 1048576.0,
        out.display(),
        started.elapsed().as_secs_f64()
    );
    Ok(ExitCode::SUCCESS)
}

pub fn assets_pack(client: &Path, item_info: &[String], out: &Path) -> Result<ExitCode> {
    let started = std::time::Instant::now();
    let r = crate::asset_import::pack(client, item_info, out)?;
    let size = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    if r.encrypted_entries > 0 {
        eprintln!(
            "warning: {} encrypted entries skipped; use the unencrypted master client",
            r.encrypted_entries
        );
    }
    println!(
        "{} archives, itemInfo {}, {} pictures, {} monster sprites ({} not drawn) -> {} ({:.0} MiB, {:.1} s); upload it on the staff page \"Client assets\"",
        r.archives.len(),
        r.item_info.join(", "),
        r.pictures,
        r.monsters,
        r.monsters_not_rendered,
        out.display(),
        size as f64 / 1048576.0,
        started.elapsed().as_secs_f64()
    );
    Ok(ExitCode::SUCCESS)
}

pub fn assets_import(
    config: &Config,
    client: Option<&Path>,
    from: Option<&Path>,
    item_info: &[String],
    encoding: &str,
) -> Result<ExitCode> {
    let encoding = midgard_assets::encoding_rs::Encoding::for_label(encoding.as_bytes())
        .with_context(|| {
            format!("unknown encoding {encoding:?} (e.g. euc-kr, windows-1252, utf-8)")
        })?;
    let out = config.server.data_dir.join("assets");
    let s = match (client, from) {
        (Some(client), _) => {
            let (c, s) = crate::asset_import::run_client(
                &out,
                &config.server.data_dir.join("tmp"),
                client,
                item_info,
                encoding,
                &|| {},
            )?;
            println!(
                "client {}: {} archives ({}), itemInfo {}, {} monster sprites not drawn",
                client.display(),
                c.archives.len(),
                c.archives.join(", "),
                c.item_info.join(", "),
                c.monsters_not_rendered
            );
            if c.encrypted_entries > 0 {
                eprintln!(
                    "warning: {} encrypted entries skipped; use the unencrypted master client",
                    c.encrypted_entries
                );
            }
            s
        }
        (None, Some(from)) => {
            let files: Vec<std::path::PathBuf> =
                item_info.iter().map(std::path::PathBuf::from).collect();
            crate::asset_import::run(&out, from, &files, encoding)?
        }
        (None, None) => anyhow::bail!("--client or --from"),
    };
    println!(
        "{} items in itemInfo: {} icons, {} pictures, {} map pictures, {} monster pictures, {} without icon file, {} unreadable ({:.1} s) -> {}",
        s.items,
        s.icons,
        s.pictures,
        s.maps,
        s.mobs,
        s.missing_icons,
        s.unreadable,
        s.seconds,
        out.display()
    );
    Ok(ExitCode::SUCCESS)
}
