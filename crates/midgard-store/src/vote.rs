//! Vote for points (migration 0015): vote tokens, callbacks and their outcome. A credit locks the account row, so
//! retried or parallel callbacks for one account are decided one after the other against the cooldown.

use std::time::Duration;

use rand::Rng;
use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;
use crate::reward::{self, Reward};

const TOKEN_CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// The account's vote token (created on first use): 12 characters A–Z/2–9, what GTop100 allows in `pingUsername`.
pub async fn token_for(pool: &PgPool, account_id: Uuid) -> Result<String, StoreError> {
    let token: String = {
        let mut rng = rand::rng();
        (0..12)
            .map(|_| TOKEN_CHARS[rng.random_range(0..TOKEN_CHARS.len())] as char)
            .collect()
    };
    sqlx::query(
        "INSERT INTO vote_token (account_id, token) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(account_id)
    .bind(&token)
    .execute(pool)
    .await?;
    Ok(
        sqlx::query_scalar("SELECT token FROM vote_token WHERE account_id = $1")
            .bind(account_id)
            .fetch_one(pool)
            .await?,
    )
}

/// One callback from a vote site.
pub struct Callback<'a> {
    pub site_id: &'a str,
    /// What the site sent back as the voter (our token).
    pub voter: &'a str,
    pub voter_ip: Option<&'a str>,
    pub source_ip: Option<&'a str>,
    /// `Err(reason)` if the site reports that the vote did not count.
    pub counted: Result<(), &'a str>,
    pub cooldown: Duration,
    pub reward: &'a Reward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Credited,
    Cooldown,
    UnknownVoter,
    Failed,
    NoReward,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Credited => "credited",
            Self::Cooldown => "cooldown",
            Self::UnknownVoter => "unknown_voter",
            Self::Failed => "failed",
            Self::NoReward => "no_reward",
        }
    }
}

/// Records a callback and pays the reward unless the account was credited for this site within the cooldown.
pub async fn record(pool: &PgPool, c: &Callback<'_>) -> Result<Outcome, StoreError> {
    let token = c.voter.trim().to_ascii_uppercase();
    let mut tx = pool.begin().await?;
    let account: Option<Uuid> =
        sqlx::query_scalar("SELECT account_id FROM vote_token WHERE token = $1")
            .bind(&token)
            .fetch_optional(&mut *tx)
            .await?;
    let mut detail: Option<String> = None;
    let mut paid = None;
    let outcome = match (account, c.counted) {
        (None, _) => Outcome::UnknownVoter,
        (Some(_), Err(reason)) => {
            detail = Some(reason.chars().take(200).collect());
            Outcome::Failed
        }
        (Some(account), Ok(())) => {
            sqlx::query("SELECT id FROM account WHERE id = $1 FOR UPDATE")
                .bind(account)
                .execute(&mut *tx)
                .await?;
            let recent: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM vote_event WHERE account_id = $1 AND site_id = $2 \
                 AND result = 'credited' AND created_at > now() - make_interval(secs => $3))",
            )
            .bind(account)
            .bind(c.site_id)
            .bind(c.cooldown.as_secs_f64())
            .fetch_one(&mut *tx)
            .await?;
            if recent {
                Outcome::Cooldown
            } else {
                paid = reward::pay_in(&mut tx, account, "vote", c.site_id, c.reward, None).await?;
                if paid.is_some() {
                    Outcome::Credited
                } else {
                    Outcome::NoReward
                }
            }
        }
    };
    sqlx::query(
        "INSERT INTO vote_event (site_id, account_id, voter, voter_ip, source_ip, result, detail, escrow_id, ledger_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(c.site_id)
    .bind(account)
    .bind(token.chars().take(64).collect::<String>())
    .bind(c.voter_ip.map(|s| s.chars().take(64).collect::<String>()))
    .bind(c.source_ip)
    .bind(outcome.as_str())
    .bind(detail)
    .bind(paid.and_then(|p| p.escrow_id))
    .bind(paid.and_then(|p| p.ledger_id))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(outcome)
}

/// When the account was last credited per site.
pub async fn last_credited(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<(String, time::OffsetDateTime)>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT site_id, MAX(created_at) FROM vote_event WHERE account_id = $1 AND result = 'credited' GROUP BY site_id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct EventRow {
    pub id: i64,
    pub site_id: String,
    pub account_id: Option<Uuid>,
    pub display_name: Option<String>,
    pub voter: Option<String>,
    pub voter_ip: Option<String>,
    pub source_ip: Option<String>,
    pub result: String,
    pub detail: Option<String>,
    pub created_at: time::OffsetDateTime,
}

/// The newest callbacks (staff log).
pub async fn recent(pool: &PgPool, limit: i64) -> Result<Vec<EventRow>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT e.id, e.site_id, e.account_id, a.display_name, e.voter, e.voter_ip, e.source_ip, e.result, e.detail, \
         e.created_at FROM vote_event e LEFT JOIN account a ON a.id = e.account_id ORDER BY e.id DESC LIMIT $1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// Drops the addresses of callbacks older than `days` (the rows stay as vote history).
pub async fn prune_ips(pool: &PgPool, days: i32) -> Result<u64, StoreError> {
    Ok(sqlx::query(
        "UPDATE vote_event SET voter_ip = NULL, source_ip = NULL \
         WHERE created_at < now() - make_interval(days => $1) AND (voter_ip IS NOT NULL OR source_ip IS NOT NULL)",
    )
    .bind(days)
    .execute(pool)
    .await?
    .rows_affected())
}
