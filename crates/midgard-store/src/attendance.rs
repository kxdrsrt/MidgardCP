//! Daily attendance (migration 0014): one claim per account and local day; the reward goes to the web inbox (item)
//! or the ledger (points) in the same transaction as the claim.

use sqlx::PgPool;
use time::Date;
use uuid::Uuid;

use crate::StoreError;

pub use crate::reward::Reward;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClaimRow {
    pub day: Date,
    pub streak: i32,
    pub step: i32,
    pub reward: serde_json::Value,
}

/// The account's claims from `since` on, newest first.
pub async fn since(
    pool: &PgPool,
    account_id: Uuid,
    since: Date,
) -> Result<Vec<ClaimRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT day, streak, step, reward FROM attendance_claim WHERE account_id = $1 AND day >= $2 ORDER BY day DESC",
    )
    .bind(account_id)
    .bind(since)
    .fetch_all(pool)
    .await?)
}

/// The latest claim and the number of claims.
pub async fn progress(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<(Option<ClaimRow>, i64), StoreError> {
    let last = sqlx::query_as(
        "SELECT day, streak, step, reward FROM attendance_claim WHERE account_id = $1 ORDER BY day DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?;
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM attendance_claim WHERE account_id = $1")
            .bind(account_id)
            .fetch_one(pool)
            .await?;
    Ok((last, total))
}

/// Which calendar step the next claim on `today` pays: `(streak, step)`. With `reset_on_miss` a missed day starts the
/// calendar over; otherwise every claim moves one step on.
pub fn next_step(
    last: Option<&ClaimRow>,
    total: i64,
    today: Date,
    len: usize,
    reset_on_miss: bool,
) -> (i32, i32) {
    let streak = match last {
        Some(l) if today.previous_day() == Some(l.day) => l.streak + 1,
        Some(l) if l.day == today => l.streak,
        _ => 1,
    };
    let len = len.max(1) as i64;
    let step = if reset_on_miss {
        (i64::from(streak) - 1) % len
    } else {
        total % len
    };
    (streak, step as i32)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claimed {
    Paid {
        streak: i32,
        step: i32,
        reward: Reward,
    },
    AlreadyClaimed,
}

/// Claims `today` and pays the calendar's reward. Items become one inbox entry (`source = attendance`), points one
/// ledger posting. A second claim for the same day — also a parallel one — gets `AlreadyClaimed` and pays nothing.
pub async fn claim(
    pool: &PgPool,
    account_id: Uuid,
    today: Date,
    calendar: &[Reward],
    reset_on_miss: bool,
) -> Result<Claimed, StoreError> {
    if calendar.is_empty() {
        return Ok(Claimed::AlreadyClaimed);
    }
    let mut tx = pool.begin().await?;
    // Serialises the claims of one account (two tabs, double click).
    sqlx::query("SELECT id FROM account WHERE id = $1 FOR UPDATE")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    let last: Option<ClaimRow> = sqlx::query_as(
        "SELECT day, streak, step, reward FROM attendance_claim WHERE account_id = $1 ORDER BY day DESC LIMIT 1",
    )
    .bind(account_id)
    .fetch_optional(&mut *tx)
    .await?;
    if last.as_ref().is_some_and(|l| l.day >= today) {
        return Ok(Claimed::AlreadyClaimed);
    }
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM attendance_claim WHERE account_id = $1")
            .bind(account_id)
            .fetch_one(&mut *tx)
            .await?;
    let (streak, step) = next_step(last.as_ref(), total, today, calendar.len(), reset_on_miss);
    let reward = calendar[step as usize].clone();
    let key = format!("attendance:{account_id}:{today}");
    let Some(paid) = crate::reward::pay_in(
        &mut tx,
        account_id,
        "attendance",
        &today.to_string(),
        &reward,
        Some(&key),
    )
    .await?
    else {
        return Ok(Claimed::AlreadyClaimed);
    };
    let reward_json = serde_json::to_value(&reward).unwrap_or_default();
    sqlx::query(
        "INSERT INTO attendance_claim (account_id, day, streak, step, reward, escrow_id, ledger_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(account_id)
    .bind(today)
    .bind(streak)
    .bind(step)
    .bind(&reward_json)
    .bind(paid.escrow_id)
    .bind(paid.ledger_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Claimed::Paid {
        streak,
        step,
        reward,
    })
}
