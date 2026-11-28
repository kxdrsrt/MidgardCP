//! Web currencies (migration 0014). Every change is a ledger row; `wallet` caches the balance and is updated in the
//! same transaction while its row is locked, so two postings for one account never interleave.

use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::StoreError;

pub struct Posting<'a> {
    pub account_id: Uuid,
    pub currency: &'a str,
    /// Positive = credit, negative = debit.
    pub amount: i64,
    pub reason: &'a str,
    pub ref_type: Option<&'a str>,
    pub ref_id: Option<&'a str>,
    /// Same key twice = booked once (callbacks, retries).
    pub idem_key: Option<&'a str>,
    pub created_by: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Posted {
    Booked {
        id: i64,
        balance: i64,
    },
    /// The idempotency key was booked before; nothing changed.
    Duplicate,
    /// A debit larger than the balance; nothing changed.
    Insufficient {
        balance: i64,
    },
}

/// Books one posting inside the caller's transaction. On anything but `Booked` nothing was written.
pub async fn post_in(conn: &mut PgConnection, p: &Posting<'_>) -> Result<Posted, StoreError> {
    sqlx::query(
        "INSERT INTO wallet (account_id, currency) VALUES ($1, $2) ON CONFLICT (account_id, currency) DO NOTHING",
    )
    .bind(p.account_id)
    .bind(p.currency)
    .execute(&mut *conn)
    .await?;
    let balance: i64 = sqlx::query_scalar(
        "SELECT balance FROM wallet WHERE account_id = $1 AND currency = $2 FOR UPDATE",
    )
    .bind(p.account_id)
    .bind(p.currency)
    .fetch_one(&mut *conn)
    .await?;
    // Checked under the lock: a parallel posting with the same key and account has committed or not started.
    if let Some(key) = p.idem_key {
        let seen: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM ledger_entry WHERE idem_key = $1)")
                .bind(key)
                .fetch_one(&mut *conn)
                .await?;
        if seen {
            return Ok(Posted::Duplicate);
        }
    }
    let Some(after) = balance.checked_add(p.amount).filter(|b| *b >= 0) else {
        return Ok(Posted::Insufficient { balance });
    };
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO ledger_entry (account_id, currency, amount, balance_after, reason, ref_type, ref_id, idem_key, \
         created_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
    )
    .bind(p.account_id)
    .bind(p.currency)
    .bind(p.amount)
    .bind(after)
    .bind(p.reason)
    .bind(p.ref_type)
    .bind(p.ref_id)
    .bind(p.idem_key)
    .bind(p.created_by)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query("UPDATE wallet SET balance = $3 WHERE account_id = $1 AND currency = $2")
        .bind(p.account_id)
        .bind(p.currency)
        .bind(after)
        .execute(&mut *conn)
        .await?;
    Ok(Posted::Booked { id, balance: after })
}

/// Books one posting in its own transaction.
pub async fn post(pool: &PgPool, p: &Posting<'_>) -> Result<Posted, StoreError> {
    let mut tx = pool.begin().await?;
    let r = post_in(&mut tx, p).await?;
    if matches!(r, Posted::Booked { .. }) {
        tx.commit().await?;
    } else {
        tx.rollback().await?;
    }
    Ok(r)
}

/// Balances of an account (only currencies it ever had).
pub async fn balances(pool: &PgPool, account_id: Uuid) -> Result<Vec<(String, i64)>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT currency, balance FROM wallet WHERE account_id = $1 ORDER BY currency",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct LedgerRow {
    pub id: i64,
    pub currency: String,
    pub amount: i64,
    pub balance_after: i64,
    pub reason: String,
    pub ref_type: Option<String>,
    pub ref_id: Option<String>,
    pub created_at: time::OffsetDateTime,
}

/// The newest postings of an account.
pub async fn history(
    pool: &PgPool,
    account_id: Uuid,
    limit: i64,
) -> Result<Vec<LedgerRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT id, currency, amount, balance_after, reason, ref_type, ref_id, created_at FROM ledger_entry \
         WHERE account_id = $1 ORDER BY id DESC LIMIT $2",
    )
    .bind(account_id)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// Wallets whose cached balance differs from the ledger sum (should be none; a hit is an alarm).
pub async fn mismatches(pool: &PgPool) -> Result<Vec<(Uuid, String, i64, i64)>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT w.account_id, w.currency, w.balance, COALESCE(SUM(l.amount), 0)::bigint AS ledger \
         FROM wallet w LEFT JOIN ledger_entry l ON l.account_id = w.account_id AND l.currency = w.currency \
         GROUP BY w.account_id, w.currency, w.balance HAVING w.balance <> COALESCE(SUM(l.amount), 0)",
    )
    .fetch_all(pool)
    .await?)
}
