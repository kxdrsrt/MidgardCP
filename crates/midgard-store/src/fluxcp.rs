//! FluxCP import bookkeeping (migration 0026): which news and pages came over, and credit balances waiting for their
//! game account to be linked. A balance is booked once: the ledger key `fluxcp:<realm>:<game account>` guards it
//! even if two links or imports race.

use std::collections::HashSet;

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;
use crate::ledger::{self, Posted, Posting};

pub async fn imported(
    pool: &PgPool,
    realm: &str,
    kind: &str,
) -> Result<HashSet<String>, StoreError> {
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT source_id FROM fluxcp_import WHERE realm_id = $1 AND kind = $2")
            .bind(realm)
            .bind(kind)
            .fetch_all(pool)
            .await?;
    Ok(ids.into_iter().collect())
}

pub async fn remember(
    pool: &PgPool,
    realm: &str,
    kind: &str,
    source_id: &str,
    target: &str,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO fluxcp_import (realm_id, kind, source_id, target) VALUES ($1, $2, $3, $4) \
         ON CONFLICT DO NOTHING",
    )
    .bind(realm)
    .bind(kind)
    .bind(source_id)
    .bind(target)
    .execute(pool)
    .await?;
    Ok(())
}

/// Game accounts that already have a staged balance (claimed or not).
pub async fn staged(pool: &PgPool, realm: &str) -> Result<HashSet<i32>, StoreError> {
    let ids: Vec<i32> =
        sqlx::query_scalar("SELECT game_account_id FROM fluxcp_credit WHERE realm_id = $1")
            .bind(realm)
            .fetch_all(pool)
            .await?;
    Ok(ids.into_iter().collect())
}

/// Stages balances; game accounts staged before keep their first balance. Returns how many were new.
pub async fn stage(pool: &PgPool, realm: &str, balances: &[(i32, i64)]) -> Result<u64, StoreError> {
    let (ids, amounts): (Vec<i32>, Vec<i64>) = balances.iter().copied().unzip();
    Ok(sqlx::query(
        "INSERT INTO fluxcp_credit (realm_id, game_account_id, balance) \
         SELECT $1, a, b FROM unnest($2::int[], $3::bigint[]) AS t(a, b) WHERE b > 0 ON CONFLICT DO NOTHING",
    )
    .bind(realm)
    .bind(ids)
    .bind(amounts)
    .execute(pool)
    .await?
    .rows_affected())
}

/// Unclaimed balances whose game account is linked: `(game account, web account)`.
pub async fn claimable(pool: &PgPool, realm: &str) -> Result<Vec<(i32, Uuid)>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT c.game_account_id, l.account_id FROM fluxcp_credit c \
         JOIN game_account_link l ON l.realm_id = c.realm_id AND l.game_account_id = c.game_account_id \
         WHERE c.realm_id = $1 AND c.claimed_at IS NULL ORDER BY c.game_account_id",
    )
    .bind(realm)
    .fetch_all(pool)
    .await?)
}

/// Books the staged balance of this game account to `account` as `credits`; `None` if there is none (left).
pub async fn claim(
    pool: &PgPool,
    realm: &str,
    game_account_id: i32,
    account: Uuid,
) -> Result<Option<i64>, StoreError> {
    let mut tx = pool.begin().await?;
    let balance: Option<i64> = sqlx::query_scalar(
        "SELECT balance FROM fluxcp_credit WHERE realm_id = $1 AND game_account_id = $2 AND claimed_at IS NULL \
         FOR UPDATE",
    )
    .bind(realm)
    .bind(game_account_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(balance) = balance else {
        return Ok(None);
    };
    let reference = format!("{realm}:{game_account_id}");
    let key = format!("fluxcp:{reference}");
    let posted = ledger::post_in(
        &mut tx,
        &Posting {
            account_id: account,
            currency: "credits",
            amount: balance,
            reason: "fluxcp_import",
            ref_type: Some("fluxcp"),
            ref_id: Some(&reference),
            idem_key: Some(&key),
            created_by: None,
        },
    )
    .await?;
    sqlx::query(
        "UPDATE fluxcp_credit SET claimed_by = $3, claimed_at = now() WHERE realm_id = $1 AND game_account_id = $2",
    )
    .bind(realm)
    .bind(game_account_id)
    .bind(account)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(matches!(posted, Posted::Booked { .. }).then_some(balance))
}
