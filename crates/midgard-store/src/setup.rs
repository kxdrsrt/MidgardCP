//! First boot: while no administrator exists, a one-time setup token is created. Only its BLAKE2b hash is
//! stored; the token itself is returned once so the caller can log it. Valid for 24 hours.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use blake2::{Blake2b, Digest, digest::consts::U32};
use rand::RngCore;
use sqlx::PgPool;

use crate::StoreError;

const TOKEN_HOURS: i32 = 24;

pub fn hash_token(token: &str) -> Vec<u8> {
    Blake2b::<U32>::digest(token.as_bytes()).to_vec()
}

fn new_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub async fn admin_exists(pool: &PgPool) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM account WHERE is_admin AND status = 'active')",
    )
    .fetch_one(pool)
    .await?)
}

/// Returns a fresh token if setup is still open and no valid token exists (or `force` is set).
/// `None` means: an administrator exists, or a valid token was issued before (it is not shown again).
pub async fn ensure_token(pool: &PgPool, force: bool) -> Result<Option<String>, StoreError> {
    if admin_exists(pool).await? {
        return Ok(None);
    }
    let mut tx = pool.begin().await?;
    // Serialises concurrent starts of several instances.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('midgardcp.setup'))")
        .execute(&mut *tx)
        .await?;
    let valid: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM setup_state WHERE consumed_at IS NULL AND expires_at > now())")
            .fetch_one(&mut *tx)
            .await?;
    if valid && !force {
        tx.rollback().await?;
        return Ok(None);
    }
    let token = new_token();
    sqlx::query(
        "INSERT INTO setup_state (id, token_hash, created_at, expires_at, consumed_at) \
         VALUES (1, $1, now(), now() + make_interval(hours => $2), NULL) \
         ON CONFLICT (id) DO UPDATE SET token_hash = EXCLUDED.token_hash, created_at = now(), \
         expires_at = EXCLUDED.expires_at, consumed_at = NULL",
    )
    .bind(hash_token(&token))
    .bind(TOKEN_HOURS)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(token))
}

/// Checks a token without consuming it (the setup page calls this before showing the form).
pub async fn token_valid(pool: &PgPool, token: &str) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM setup_state WHERE token_hash = $1 AND consumed_at IS NULL AND expires_at > now())",
    )
    .bind(hash_token(token))
    .fetch_one(pool)
    .await?)
}

/// Consumes the setup token and creates the first administrator in one transaction.
/// `Ok(None)` if the token is wrong, used or expired, or an administrator exists already.
pub async fn complete(
    pool: &PgPool,
    token: &str,
    email: &str,
    display_name: &str,
    password_hash: &str,
    locale: &str,
) -> Result<Option<uuid::Uuid>, StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('midgardcp.setup'))")
        .execute(&mut *tx)
        .await?;
    let admin: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM account WHERE is_admin)")
        .fetch_one(&mut *tx)
        .await?;
    let used = sqlx::query(
        "UPDATE setup_state SET consumed_at = now() WHERE token_hash = $1 AND consumed_at IS NULL AND expires_at > now()",
    )
    .bind(hash_token(token))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if admin || used != 1 {
        tx.rollback().await?;
        return Ok(None);
    }
    let id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, email, display_name, password_hash, locale, is_admin, email_verified_at) \
         VALUES ($1, $2, $3, $4, $5, true, now())",
    )
    .bind(id)
    .bind(email)
    .bind(display_name)
    .bind(password_hash)
    .bind(locale)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO account_role (account_id, role_id) VALUES ($1, 'admin')")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(id))
}
