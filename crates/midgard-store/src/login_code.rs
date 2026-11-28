//! Sign-in codes sent by e-mail (migration 0005).

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

/// A new code replaces older unused ones of the account.
pub async fn create(
    pool: &PgPool,
    account: Uuid,
    code_hash: &[u8],
    link_hash: &[u8],
    minutes: i32,
) -> Result<(), StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE login_code SET used_at = now() WHERE account_id = $1 AND used_at IS NULL")
        .bind(account)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO login_code (id, account_id, code_hash, link_hash, expires_at) \
         VALUES ($1, $2, $3, $4, now() + make_interval(mins => $5))",
    )
    .bind(Uuid::now_v7())
    .bind(account)
    .bind(code_hash)
    .bind(link_hash)
    .bind(minutes)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Failed attempts on the account's codes in the last 24 hours (all codes together).
pub async fn failures_today(pool: &PgPool, account: Uuid) -> Result<i64, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(sum(attempts), 0)::bigint FROM login_code \
         WHERE account_id = $1 AND created_at > now() - interval '24 hours'",
    )
    .bind(account)
    .fetch_one(pool)
    .await?)
}

#[derive(Debug, PartialEq, Eq)]
pub enum CodeCheck {
    Ok,
    Wrong,
    /// No usable code (none, expired, used, or too many attempts on it).
    Missing,
}

/// Uses the current code if `code_hash` matches; otherwise counts a failed attempt. A code allows `max_attempts`
/// tries. The row lock serialises concurrent tries on the same code.
pub async fn check(
    pool: &PgPool,
    account: Uuid,
    code_hash: &[u8],
    max_attempts: i32,
) -> Result<CodeCheck, StoreError> {
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, Vec<u8>)> = sqlx::query_as(
        "SELECT id, code_hash FROM login_code WHERE account_id = $1 AND used_at IS NULL AND expires_at > now() \
         AND attempts < $2 ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
    )
    .bind(account)
    .bind(max_attempts)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, stored)) = row else {
        return Ok(CodeCheck::Missing);
    };
    let ok = subtle::ConstantTimeEq::ct_eq(stored.as_slice(), code_hash).into();
    if ok {
        sqlx::query("UPDATE login_code SET used_at = now() WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("UPDATE login_code SET attempts = attempts + 1 WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(if ok { CodeCheck::Ok } else { CodeCheck::Wrong })
}

/// Uses a sign-in link: the account it signs in to, if the link is current and unused (it uses the code too).
pub async fn use_link(pool: &PgPool, link_hash: &[u8]) -> Result<Option<Uuid>, StoreError> {
    Ok(sqlx::query_scalar(
        "UPDATE login_code SET used_at = now() WHERE link_hash = $1 AND used_at IS NULL AND expires_at > now() \
         RETURNING account_id",
    )
    .bind(link_hash)
    .fetch_optional(pool)
    .await?)
}

/// A sign-up waiting for its link or code.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Signup {
    pub email: String,
    pub display_name: String,
    pub locale: String,
    /// The provider identity to link when the account is made (sign-up after Steam) …
    pub provider: Option<String>,
    pub subject: Option<String>,
    /// … but only in the browser whose cookie hashes to this.
    pub bind_hash: Option<Vec<u8>>,
    /// Master account: login name, password hash and the sealed game-account data (see `account.signup_secret`).
    pub username: Option<String>,
    pub password_hash: Option<String>,
    pub secret: Option<Vec<u8>>,
}

/// What a sign-up by link makes: the master account's name, password hash and sealed game-account data.
pub struct SignupMaster<'a> {
    pub username: &'a str,
    pub password_hash: &'a str,
    pub secret: Option<&'a [u8]>,
}

/// Stores a sign-up; a new one replaces older unused ones for the address.
#[allow(clippy::too_many_arguments)]
pub async fn create_signup(
    pool: &PgPool,
    email: &str,
    display_name: &str,
    locale: &str,
    identity: Option<(&str, &str, &[u8])>,
    master: Option<SignupMaster<'_>>,
    link_hash: &[u8],
    code_hash: &[u8],
    minutes: i32,
) -> Result<(), StoreError> {
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE signup_link SET used_at = now() WHERE email = $1 AND used_at IS NULL")
        .bind(email)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO signup_link (id, email, display_name, locale, provider, subject, bind_hash, link_hash, code_hash, \
         expires_at, username, password_hash, secret) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, now() + make_interval(mins => $10), $11, $12, $13)",
    )
    .bind(Uuid::now_v7())
    .bind(email)
    .bind(display_name)
    .bind(locale)
    .bind(identity.map(|i| i.0))
    .bind(identity.map(|i| i.1))
    .bind(identity.map(|i| i.2))
    .bind(link_hash)
    .bind(code_hash)
    .bind(minutes)
    .bind(master.as_ref().map(|m| m.username))
    .bind(master.as_ref().map(|m| m.password_hash))
    .bind(master.as_ref().and_then(|m| m.secret))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Uses a sign-up link.
pub async fn use_signup_link(
    pool: &PgPool,
    link_hash: &[u8],
) -> Result<Option<Signup>, StoreError> {
    Ok(sqlx::query_as(
        "UPDATE signup_link SET used_at = now() WHERE link_hash = $1 AND used_at IS NULL AND expires_at > now() \
         RETURNING email::text AS email, display_name, locale, provider, subject, bind_hash, username::text AS username, password_hash, secret",
    )
    .bind(link_hash)
    .fetch_optional(pool)
    .await?)
}

/// Uses the current sign-up code for the address, or counts a failed try (same limits as sign-in codes).
pub async fn use_signup_code(
    pool: &PgPool,
    email: &str,
    code_hash: &[u8],
    max_attempts: i32,
) -> Result<(CodeCheck, Option<Signup>), StoreError> {
    let mut tx = pool.begin().await?;
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        code_hash: Vec<u8>,
        #[sqlx(flatten)]
        signup: Signup,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, code_hash, email::text, display_name, locale, provider, subject, bind_hash, username::text AS username, password_hash, secret FROM signup_link WHERE email = $1 AND used_at IS NULL \
         AND expires_at > now() AND attempts < $2 ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
    )
    .bind(email)
    .bind(max_attempts)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(Row {
        id,
        code_hash: stored,
        signup,
    }) = row
    else {
        return Ok((CodeCheck::Missing, None));
    };
    let ok: bool = subtle::ConstantTimeEq::ct_eq(stored.as_slice(), code_hash).into();
    let sql = if ok {
        "UPDATE signup_link SET used_at = now() WHERE id = $1"
    } else {
        "UPDATE signup_link SET attempts = attempts + 1 WHERE id = $1"
    };
    sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(if ok {
        (CodeCheck::Ok, Some(signup))
    } else {
        (CodeCheck::Wrong, None)
    })
}
