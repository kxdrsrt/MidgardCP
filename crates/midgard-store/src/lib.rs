//! MidgardCP's own database (PostgreSQL). rAthena data lives elsewhere (`midgard-rathena`).

pub mod accounts;
pub mod api_key;
pub mod attendance;
pub mod castles;
pub mod content;
pub mod donation;
pub mod escrow;
pub mod fluxcp;
pub mod identity;
pub mod ledger;
pub mod login_code;
pub mod news;
pub mod passkey;
pub mod privacy;
pub mod profiles;
pub mod reward;
pub mod roles;
pub mod season;
pub mod setup;
pub mod shop;
pub mod site;
pub mod staff;
pub mod status;
pub mod tickets;
pub mod vote;

use std::str::FromStr;
use std::time::Duration;

use midgard_core::config::DatabaseConfig;
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database.url is not set")]
    NoUrl,
    #[error(transparent)]
    Config(#[from] midgard_core::ConfigError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// Something the locks rule out happened anyway.
    #[error("invariant broken: {0}")]
    Invariant(&'static str),
}

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub fn connect_lazy(cfg: &DatabaseConfig) -> Result<PgPool, StoreError> {
    let url = cfg.url.as_deref().ok_or(StoreError::NoUrl)?;
    let mut opts = PgConnectOptions::from_str(url)?;
    if let Some(pw) = cfg.secret().resolve()? {
        opts = opts.password(&pw);
    }
    Ok(pool_options()
        .max_connections(16)
        .acquire_timeout(Duration::from_secs(3))
        .connect_lazy_with(opts))
}

/// Pool settings for MidgardCP's own database. A future dropped while `BEGIN` is on the wire leaves the server in a
/// transaction sqlx does not know about; the next user's statements would then run inside it and could be rolled back
/// later, after they were reported as done (a released inbox item whose delivery is in the game). So every connection
/// is checked when it leaves the pool (instead of sqlx's ping): in a single simple-protocol statement, `now()` (the
/// transaction's start) equals `statement_timestamp()` unless an older transaction is still open; such a connection is
/// dropped, and the server rolls the transaction back.
pub fn pool_options() -> PgPoolOptions {
    PgPoolOptions::new()
        .test_before_acquire(false)
        .before_acquire(|conn, _| {
            Box::pin(async move {
                // Simple query protocol: with Parse/Bind/Execute, `statement_timestamp()` moves on with every message.
                let row = sqlx::raw_sql("SELECT now() = statement_timestamp()")
                    .fetch_one(&mut *conn)
                    .await?;
                let clean: bool = sqlx::Row::try_get(&row, 0)?;
                if !clean {
                    tracing::warn!("dropping a pooled connection left inside a transaction");
                }
                Ok(clean)
            })
        })
}

/// Runs pending migrations. sqlx takes an advisory lock, so only one instance migrates at a time.
pub async fn migrate(pool: &PgPool) -> Result<(), StoreError> {
    MIGRATOR.run(pool).await?;
    Ok(())
}
