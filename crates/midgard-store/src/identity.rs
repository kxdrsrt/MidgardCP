//! Other accounts that sign in to a web account (migration 0017).

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct IdentityRow {
    pub provider: String,
    pub subject: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub created_at: time::OffsetDateTime,
    pub last_used_at: time::OffsetDateTime,
}

/// The web account an identity signs in to; updates what the provider said and when.
pub async fn account_for(
    pool: &PgPool,
    provider: &str,
    subject: &str,
    email: Option<&str>,
    display_name: Option<&str>,
) -> Result<Option<Uuid>, StoreError> {
    Ok(sqlx::query_scalar(
        "UPDATE account_identity SET last_used_at = now(), email = COALESCE($3, email), \
         display_name = COALESCE($4, display_name) WHERE provider = $1 AND subject = $2 RETURNING account_id",
    )
    .bind(provider)
    .bind(subject)
    .bind(email)
    .bind(display_name)
    .fetch_optional(pool)
    .await?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linked {
    Done,
    /// This identity signs in to another web account.
    TakenElsewhere,
    /// The account has an identity of this provider already.
    ProviderLinked,
}

pub async fn link(
    pool: &PgPool,
    account_id: Uuid,
    provider: &str,
    subject: &str,
    email: Option<&str>,
    display_name: Option<&str>,
) -> Result<Linked, StoreError> {
    let res = sqlx::query(
        "INSERT INTO account_identity (provider, subject, account_id, email, display_name) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT DO NOTHING",
    )
    .bind(provider)
    .bind(subject)
    .bind(account_id)
    .bind(email)
    .bind(display_name)
    .execute(pool)
    .await?;
    if res.rows_affected() == 1 {
        return Ok(Linked::Done);
    }
    let owner: Option<Uuid> = sqlx::query_scalar(
        "SELECT account_id FROM account_identity WHERE provider = $1 AND subject = $2",
    )
    .bind(provider)
    .bind(subject)
    .fetch_optional(pool)
    .await?;
    Ok(match owner {
        Some(o) if o == account_id => Linked::Done,
        Some(_) => Linked::TakenElsewhere,
        None => Linked::ProviderLinked,
    })
}

pub async fn list(pool: &PgPool, account_id: Uuid) -> Result<Vec<IdentityRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT provider, subject, email, display_name, created_at, last_used_at FROM account_identity \
         WHERE account_id = $1 ORDER BY provider",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlinked {
    Done,
    NotLinked,
    /// It is the last way to sign in (no password, no other identity, no sign-in by e-mail).
    LastSignIn,
}

/// Removes an identity unless the account would be left without a way to sign in. `mail_sign_in`: the site lets
/// confirmed addresses sign in by e-mail link or code.
pub async fn unlink(
    pool: &PgPool,
    account_id: Uuid,
    provider: &str,
    mail_sign_in: bool,
) -> Result<Unlinked, StoreError> {
    let mut tx = pool.begin().await?;
    let (has_password, verified): (bool, bool) = sqlx::query_as(
        "SELECT password_hash IS NOT NULL, email_verified_at IS NOT NULL FROM account WHERE id = $1 FOR UPDATE",
    )
    .bind(account_id)
    .fetch_one(&mut *tx)
    .await?;
    let has_password = has_password || (mail_sign_in && verified);
    let others: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM account_identity WHERE account_id = $1 AND provider <> $2",
    )
    .bind(account_id)
    .bind(provider)
    .fetch_one(&mut *tx)
    .await?;
    if !has_password && others == 0 {
        return Ok(Unlinked::LastSignIn);
    }
    let n = sqlx::query("DELETE FROM account_identity WHERE account_id = $1 AND provider = $2")
        .bind(account_id)
        .bind(provider)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    Ok(if n == 1 {
        Unlinked::Done
    } else {
        Unlinked::NotLinked
    })
}

/// A new web account without a password, signed in through `provider` (the address is confirmed when the provider
/// confirmed it). `None` if the address has an account already or the identity is linked to another one.
#[allow(clippy::too_many_arguments)]
pub async fn create_account(
    pool: &PgPool,
    email: &str,
    email_verified: bool,
    display_name: &str,
    locale: &str,
    provider: &str,
    subject: &str,
    provider_email: Option<&str>,
    master: Option<(&str, &str)>,
) -> Result<Option<Uuid>, StoreError> {
    let id = Uuid::now_v7();
    let mut tx = pool.begin().await?;
    // `master`: user name and password hash of a master account.
    let n = sqlx::query(
        "INSERT INTO account (id, email, display_name, locale, email_verified_at, username, password_hash) \
         VALUES ($1, $2, $3, $4, CASE WHEN $5 THEN now() END, $6, $7) ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(email)
    .bind(display_name)
    .bind(locale)
    .bind(email_verified)
    .bind(master.map(|m| m.0))
    .bind(master.map(|m| m.1))
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n != 1 {
        return Ok(None);
    }
    let n = sqlx::query(
        "INSERT INTO account_identity (provider, subject, account_id, email, display_name) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT DO NOTHING",
    )
    .bind(provider)
    .bind(subject)
    .bind(id)
    .bind(provider_email)
    .bind(display_name)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // The identity was linked elsewhere meanwhile: make nothing (dropping `tx` rolls back the account).
    if n != 1 {
        return Ok(None);
    }
    tx.commit().await?;
    Ok(Some(id))
}
