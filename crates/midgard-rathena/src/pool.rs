use std::str::FromStr;
use std::time::Duration;

use midgard_core::{ConfigError, RealmConfig};
use sqlx::MySqlPool;
use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};

#[derive(Debug, thiserror::Error)]
pub enum RealmError {
    #[error("realm {realm}: {source}")]
    Config { realm: String, source: ConfigError },
    #[error("realm {realm}: invalid database URL: {source}")]
    Url { realm: String, source: sqlx::Error },
    #[error("realm {realm}: {source}")]
    Db { realm: String, source: sqlx::Error },
}

/// Connection pools of one realm. Pools connect lazily, so a realm that is down does not stop MidgardCP.
#[derive(Debug, Clone)]
pub struct RealmPools {
    pub id: String,
    pub read: MySqlPool,
    pub write: Option<MySqlPool>,
    pub log: Option<MySqlPool>,
}

impl RealmPools {
    pub fn connect_lazy(cfg: &RealmConfig) -> Result<Self, RealmError> {
        let id = cfg.id.clone();
        let secret = cfg
            .db
            .secret()
            .resolve()
            .map_err(|source| RealmError::Config {
                realm: id.clone(),
                source,
            })?;
        let read = pool(&id, &cfg.db.url, secret.as_deref())?;
        let write = match &cfg.db.write_url {
            Some(url) => {
                let pw = cfg
                    .db
                    .write_secret()
                    .resolve()
                    .map_err(|source| RealmError::Config {
                        realm: id.clone(),
                        source,
                    })?;
                Some(pool(&id, url, pw.as_deref())?)
            }
            None => None,
        };
        let log = match &cfg.db.log_url {
            Some(url) => Some(pool(&id, url, secret.as_deref())?),
            None => None,
        };
        Ok(Self {
            id,
            read,
            write,
            log,
        })
    }

    /// The pool for log tables (the main one if no separate log database is configured).
    pub fn logs(&self) -> &MySqlPool {
        self.log.as_ref().unwrap_or(&self.read)
    }

    pub async fn ping(&self) -> Result<(), RealmError> {
        sqlx::query("SELECT 1")
            .execute(&self.read)
            .await
            .map(|_| ())
            .map_err(|source| RealmError::Db {
                realm: self.id.clone(),
                source,
            })
    }
}

fn pool(realm: &str, url: &str, password: Option<&str>) -> Result<MySqlPool, RealmError> {
    let url = url.replacen("mariadb://", "mysql://", 1);
    let mut opts = MySqlConnectOptions::from_str(&url).map_err(|source| RealmError::Url {
        realm: realm.into(),
        source,
    })?;
    if let Some(pw) = password {
        opts = opts.password(pw);
    }
    // rAthena tables are latin1/utf8 with mixed collations; names are compared as bytes by the server.
    Ok(pool_options(SERVER_IDLE_TIMEOUT)
        .max_connections(8)
        .acquire_timeout(Duration::from_secs(3))
        .connect_lazy_with(opts))
}

/// MariaDB closes a connection of ours after this much silence (`wait_timeout`); the pool drops idle ones earlier.
pub const SERVER_IDLE_TIMEOUT: Duration = Duration::from_secs(600);

/// Pool settings for realm databases, for futures dropped mid-flight (a client gone, a killed task):
/// - sqlx may then wait on release for a reply that never comes and the pool slot is gone for good. With a session
///   `wait_timeout` the server closes such a connection, the wait ends, and the slot comes back.
/// - A future dropped while `BEGIN` is on the wire leaves a transaction sqlx does not know about; the next user's
///   writes (a delivery tombstone!) would run inside it and be rolled back later. Every connection leaving the pool
///   gets a `ROLLBACK` (a no-op outside a transaction; it also replaces sqlx's liveness ping).
pub fn pool_options(server_idle: Duration) -> MySqlPoolOptions {
    let secs = server_idle.as_secs().max(2);
    MySqlPoolOptions::new()
        .idle_timeout(Some(Duration::from_secs(secs / 2)))
        .test_before_acquire(false)
        .before_acquire(|conn, _| {
            Box::pin(async move {
                sqlx::query("ROLLBACK").execute(&mut *conn).await?;
                Ok(true)
            })
        })
        .after_connect(move |conn, _| {
            Box::pin(async move {
                sqlx::query("SET SESSION wait_timeout = ?")
                    .bind(secs)
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
}
