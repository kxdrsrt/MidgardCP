//! The web inbox. All state changes are conditional updates (`… WHERE state = …`): exactly one caller wins.

use std::time::Duration;

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claimed {
    pub delivery_id: Uuid,
    pub lease_token: Uuid,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EscrowRow {
    pub id: Uuid,
    pub account_id: Uuid,
    pub item: serde_json::Value,
    pub state: String,
    pub delivery_id: Option<Uuid>,
    pub realm_id: Option<String>,
    pub target: Option<String>,
    pub game_account_id: Option<i32>,
    pub char_id: Option<i32>,
}

pub async fn create<'e>(
    db: impl sqlx::PgExecutor<'e>,
    account_id: Uuid,
    source: &str,
    item: &serde_json::Value,
) -> Result<Uuid, StoreError> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO escrow_item (id, account_id, source, item) VALUES ($1, $2, $3, $4)")
        .bind(id)
        .bind(account_id)
        .bind(source)
        .bind(item)
        .execute(db)
        .await?;
    Ok(id)
}

/// An inbox entry as the owner sees it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InboxRow {
    pub id: Uuid,
    pub source: String,
    pub item: serde_json::Value,
    pub state: String,
    pub realm_id: Option<String>,
    pub target: Option<String>,
    pub game_account_id: Option<i32>,
    pub char_id: Option<i32>,
    pub note: Option<String>,
    pub created_at: time::OffsetDateTime,
    pub updated_at: time::OffsetDateTime,
}

/// The account's inbox: waiting entries first, then the last 50 delivered ones.
pub async fn list_for_account(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<InboxRow>, StoreError> {
    Ok(sqlx::query_as(
        "(SELECT id, source, item, state, realm_id, target, game_account_id, char_id, note, created_at, updated_at \
          FROM escrow_item WHERE account_id = $1 AND state IN ('pending', 'delivering', 'in_game', 'needs_review') \
          ORDER BY created_at) \
         UNION ALL \
         (SELECT id, source, item, state, realm_id, target, game_account_id, char_id, note, created_at, updated_at \
          FROM escrow_item WHERE account_id = $1 AND state IN ('received', 'revoked', 'expired') \
          ORDER BY updated_at DESC LIMIT 50)",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

/// A note for the owner (why they got it, why a delivery did not go through).
pub async fn set_note(pool: &PgPool, id: Uuid, note: &str) -> Result<(), StoreError> {
    sqlx::query("UPDATE escrow_item SET note = $2, updated_at = now() WHERE id = $1")
        .bind(id)
        .bind(note)
        .execute(pool)
        .await?;
    Ok(())
}

/// Staff takes a waiting entry back (`pending → revoked`). `false` if it is not waiting (any more) or not the
/// account's — a delivery that started in between wins.
pub async fn revoke(
    pool: &PgPool,
    id: Uuid,
    account_id: Uuid,
    note: &str,
) -> Result<bool, StoreError> {
    let n = sqlx::query(
        "UPDATE escrow_item SET state = 'revoked', note = $3, updated_at = now() \
         WHERE id = $1 AND account_id = $2 AND state = 'pending'",
    )
    .bind(id)
    .bind(account_id)
    .bind(note)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

pub async fn get(pool: &PgPool, id: Uuid) -> Result<Option<EscrowRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT id, account_id, item, state, delivery_id, realm_id, target, game_account_id, char_id \
         FROM escrow_item WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

/// Step 1 (docs/02 §5.3): `pending → delivering` with a **new** delivery id, fixed target and a lease.
/// `None` if the item is not pending or not the caller's.
#[allow(clippy::too_many_arguments)]
pub async fn claim(
    pool: &PgPool,
    id: Uuid,
    account_id: Uuid,
    realm_id: &str,
    target: &str,
    game_account_id: i32,
    char_id: Option<i32>,
    lease: Duration,
) -> Result<Option<Claimed>, StoreError> {
    let claimed = Claimed {
        delivery_id: Uuid::now_v7(),
        lease_token: Uuid::new_v4(),
    };
    let n = sqlx::query(
        "UPDATE escrow_item SET state = 'delivering', delivery_id = $3, realm_id = $4, target = $5, \
         game_account_id = $6, char_id = $7, lease_until = now() + make_interval(secs => $8), lease_token = $9, \
         updated_at = now() WHERE id = $1 AND account_id = $2 AND state = 'pending'",
    )
    .bind(id)
    .bind(account_id)
    .bind(claimed.delivery_id)
    .bind(realm_id)
    .bind(target)
    .bind(game_account_id)
    .bind(char_id)
    .bind(lease.as_secs_f64())
    .bind(claimed.lease_token)
    .execute(pool)
    .await?
    .rows_affected();
    Ok((n == 1).then_some(claimed))
}

/// Step 3: `delivering → in_game`, only for the holder of the lease.
pub async fn finish(pool: &PgPool, id: Uuid, lease_token: Uuid) -> Result<bool, StoreError> {
    let n = sqlx::query(
        "UPDATE escrow_item SET state = 'in_game', lease_until = NULL, lease_token = NULL, updated_at = now() \
         WHERE id = $1 AND state = 'delivering' AND lease_token = $2",
    )
    .bind(id)
    .bind(lease_token)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Back to `pending` after a failed write (before anything was committed in the game database) or after a
/// successful tombstone. The delivery id is dropped; the next claim gets a new one.
pub async fn release(
    pool: &PgPool,
    id: Uuid,
    delivery_id: Uuid,
    note: &str,
) -> Result<bool, StoreError> {
    let n = sqlx::query(
        "UPDATE escrow_item SET state = 'pending', delivery_id = NULL, realm_id = NULL, target = NULL, \
         game_account_id = NULL, char_id = NULL, lease_until = NULL, lease_token = NULL, note = $3, \
         updated_at = now() WHERE id = $1 AND delivery_id = $2 AND state IN ('delivering', 'in_game')",
    )
    .bind(id)
    .bind(delivery_id)
    .bind(note)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Moves a delivery found in the game database to `in_game` / `received` without the lease (reconciliation).
pub async fn settle(
    pool: &PgPool,
    id: Uuid,
    delivery_id: Uuid,
    from: &[&str],
    to: &str,
) -> Result<bool, StoreError> {
    settle_with_note(pool, id, delivery_id, from, to, None).await
}

pub async fn settle_with_note(
    pool: &PgPool,
    id: Uuid,
    delivery_id: Uuid,
    from: &[&str],
    to: &str,
    note: Option<&str>,
) -> Result<bool, StoreError> {
    let from: Vec<String> = from.iter().map(|s| s.to_string()).collect();
    let n = sqlx::query(
        "UPDATE escrow_item SET state = $3, lease_until = NULL, lease_token = NULL, \
         note = COALESCE($5, note), updated_at = now() \
         WHERE id = $1 AND delivery_id = $2 AND state = ANY($4)",
    )
    .bind(id)
    .bind(delivery_id)
    .bind(to)
    .bind(&from)
    .bind(note)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Deliveries of the given realms whose lease ran out (the worker died or hangs).
pub async fn expired_leases(
    pool: &PgPool,
    realm_ids: &[String],
    limit: i64,
) -> Result<Vec<EscrowRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT id, account_id, item, state, delivery_id, realm_id, target, game_account_id, char_id \
         FROM escrow_item WHERE state = 'delivering' AND lease_until < now() AND realm_id = ANY($1) \
         ORDER BY lease_until LIMIT $2",
    )
    .bind(realm_ids)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// `in_game` deliveries of the given realms, least recently checked first. Callers [`touch`] every row they visit,
/// so rows that wait for a long time (courier claims) cannot starve the others.
pub async fn in_game(
    pool: &PgPool,
    realm_ids: &[String],
    limit: i64,
) -> Result<Vec<EscrowRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT id, account_id, item, state, delivery_id, realm_id, target, game_account_id, char_id \
         FROM escrow_item WHERE state = 'in_game' AND realm_id = ANY($1) \
         ORDER BY checked_at NULLS FIRST, updated_at LIMIT $2",
    )
    .bind(realm_ids)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

pub async fn touch(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query("UPDATE escrow_item SET checked_at = now() WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn log_attempt(
    pool: &PgPool,
    id: Uuid,
    delivery_id: Uuid,
    realm_id: &str,
    result: &str,
    detail: Option<&str>,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO delivery_attempt (escrow_item_id, delivery_id, realm_id, result, detail) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(delivery_id)
    .bind(realm_id)
    .bind(result)
    .bind(detail)
    .execute(pool)
    .await?;
    Ok(())
}

/// Test helper and admin tool: let a lease run out now.
pub async fn expire_lease_now(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query("UPDATE escrow_item SET lease_until = now() - interval '1 second' WHERE id = $1 AND state = 'delivering'")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Minimal account creation until M2 brings registration.
pub async fn create_account(
    pool: &PgPool,
    email: &str,
    display_name: &str,
) -> Result<Uuid, StoreError> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO account (id, email, display_name) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(email)
        .bind(display_name)
        .execute(pool)
        .await?;
    Ok(id)
}
