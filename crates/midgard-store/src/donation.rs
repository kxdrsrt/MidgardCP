//! Donations (migration 0023): a payment buys a package of credits. `credit` books them exactly once (under the
//! payment's row lock and the ledger key `donation:<id>`); `adjust` follows refunds and chargebacks and books credits
//! back as far as the balance allows, keeping the rest as `shortfall` for staff.

use sqlx::{PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::StoreError;
use crate::ledger::{self, Posted, Posting};

/// Dispute states in which the money is not (or no longer) withheld from the server owner.
const DISPUTE_HARMLESS: &[&str] = &[
    "won",
    "prevented",
    "warning_needs_response",
    "warning_under_review",
    "warning_closed",
];

/// Credits that should be booked back: all of them while a chargeback withholds the money, otherwise the refunded
/// share (rounded up – no credits stay for refunded money).
pub fn reversal_target(credits: i64, amount: i64, refunded: i64, dispute: Option<&str>) -> i64 {
    if dispute.is_some_and(|d| !DISPUTE_HARMLESS.contains(&d)) {
        return credits;
    }
    if amount <= 0 || refunded <= 0 {
        return 0;
    }
    let share = (i128::from(credits) * i128::from(refunded.min(amount)) + i128::from(amount) - 1)
        / i128::from(amount);
    i64::try_from(share).unwrap_or(credits).min(credits)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Payment {
    pub id: Uuid,
    pub account_id: Uuid,
    pub provider: String,
    pub external_id: Option<String>,
    pub external_ref: Option<String>,
    pub package: String,
    pub amount: i64,
    pub currency: String,
    pub credits: i64,
    pub state: String,
    pub refunded_amount: i64,
    pub dispute: Option<String>,
    pub reversed: i64,
    pub shortfall: i64,
    pub paid_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

const COLUMNS: &str = "id, account_id, provider, external_id, external_ref, package, amount, currency, credits, \
     state, refunded_amount, dispute, reversed, shortfall, paid_at, created_at";

pub struct NewPayment<'a> {
    pub account_id: Uuid,
    pub provider: &'a str,
    pub package: &'a str,
    pub amount: i64,
    pub currency: &'a str,
    pub credits: i64,
}

pub async fn create(pool: &PgPool, p: &NewPayment<'_>) -> Result<Uuid, StoreError> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO payment (id, account_id, provider, package, amount, currency, credits) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(p.account_id)
    .bind(p.provider)
    .bind(p.package)
    .bind(p.amount)
    .bind(p.currency)
    .bind(p.credits)
    .execute(pool)
    .await?;
    Ok(id)
}

/// The provider's id for the payment (Stripe: Checkout Session), once.
pub async fn set_external_id(pool: &PgPool, id: Uuid, external_id: &str) -> Result<(), StoreError> {
    sqlx::query("UPDATE payment SET external_id = $2, updated_at = now() WHERE id = $1 AND external_id IS NULL")
        .bind(id)
        .bind(external_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// The provider's payment under an invoice that is still open (NOWPayments: the newest payment the buyer started),
/// so the reconciler knows what to ask about.
pub async fn set_external_ref(
    pool: &PgPool,
    id: Uuid,
    external_ref: &str,
) -> Result<(), StoreError> {
    sqlx::query("UPDATE payment SET external_ref = $2, updated_at = now() WHERE id = $1 AND state = 'created'")
        .bind(id)
        .bind(external_ref)
        .execute(pool)
        .await?;
    Ok(())
}

/// Payments the account started in the last day that are neither paid nor over.
pub async fn open_count(pool: &PgPool, account_id: Uuid) -> Result<i64, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(*) FROM payment WHERE account_id = $1 AND state = 'created' \
         AND created_at > now() - interval '1 day'",
    )
    .bind(account_id)
    .fetch_one(pool)
    .await?)
}

pub async fn get(pool: &PgPool, id: Uuid) -> Result<Option<Payment>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM payment WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn by_external_id(
    pool: &PgPool,
    provider: &str,
    external_id: &str,
) -> Result<Option<Payment>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM payment WHERE provider = $1 AND external_id = $2"
    )))
    .bind(provider)
    .bind(external_id)
    .fetch_optional(pool)
    .await?)
}

/// The payment a provider reference (Stripe: PaymentIntent) belongs to.
pub async fn by_ref(
    pool: &PgPool,
    provider: &str,
    external_ref: &str,
) -> Result<Option<Uuid>, StoreError> {
    Ok(
        sqlx::query_scalar("SELECT id FROM payment WHERE provider = $1 AND external_ref = $2")
            .bind(provider)
            .bind(external_ref)
            .fetch_optional(pool)
            .await?,
    )
}

/// Started (with a provider id) in the last `max_age_days` and still open: the reconciler asks the provider about them.
pub async fn open(
    pool: &PgPool,
    provider: &str,
    max_age_days: i32,
    limit: i64,
) -> Result<Vec<Payment>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM payment WHERE provider = $1 AND state = 'created' AND external_id IS NOT NULL \
         AND created_at > now() - make_interval(days => $3) ORDER BY created_at LIMIT $2"
    )))
    .bind(provider)
    .bind(limit)
    .bind(max_age_days)
    .fetch_all(pool)
    .await?)
}

pub async fn of_account(
    pool: &PgPool,
    account_id: Uuid,
    limit: i64,
) -> Result<Vec<Payment>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM payment WHERE account_id = $1 AND state <> 'created' \
         ORDER BY created_at DESC LIMIT $2"
    )))
    .bind(account_id)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// Recent payments of every account with the buyer's name (staff); `flagged` = only refunds, disputes, shortfalls.
pub async fn recent(
    pool: &PgPool,
    flagged: bool,
    limit: i64,
) -> Result<Vec<(Payment, String)>, StoreError> {
    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        p: Payment,
        display_name: String,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT p.id, p.account_id, p.provider, p.external_id, p.external_ref, p.package, p.amount, p.currency, \
         p.credits, p.state, p.refunded_amount, p.dispute, p.reversed, p.shortfall, p.paid_at, p.created_at, \
         a.display_name FROM payment p JOIN account a ON a.id = p.account_id \
         WHERE p.state <> 'created' AND (NOT $1 OR p.refunded_amount > 0 OR p.dispute IS NOT NULL OR p.shortfall > 0) \
         ORDER BY p.created_at DESC LIMIT $2"
    )
    .bind(flagged)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.p, r.display_name)).collect())
}

/// `created → failed/expired`; a payment that went through meanwhile stays paid.
pub async fn close(pool: &PgPool, id: Uuid, state: &str) -> Result<bool, StoreError> {
    let n = sqlx::query(
        "UPDATE payment SET state = $2, updated_at = now() WHERE id = $1 AND state = 'created' \
         AND $2 IN ('failed', 'expired')",
    )
    .bind(id)
    .bind(state)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credited {
    Done {
        account_id: Uuid,
        credits: i64,
        balance: i64,
    },
    /// Booked before (another delivery, the return page or the reconciler won).
    Already,
    NotFound,
}

/// Books the package's credits once. The caller has checked with the provider that this exact payment was paid.
pub async fn credit(
    pool: &PgPool,
    id: Uuid,
    external_ref: Option<&str>,
) -> Result<Credited, StoreError> {
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, i64, Option<i64>)> = sqlx::query_as(
        "SELECT account_id, credits, ledger_id FROM payment WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((account_id, credits, ledger_id)) = row else {
        return Ok(Credited::NotFound);
    };
    if ledger_id.is_some() {
        return Ok(Credited::Already);
    }
    let reference = id.to_string();
    let key = format!("donation:{id}");
    let (ledger_id, balance) = match ledger::post_in(
        &mut tx,
        &Posting {
            account_id,
            currency: "credits",
            amount: credits,
            reason: "donation",
            ref_type: Some("payment"),
            ref_id: Some(&reference),
            idem_key: Some(&key),
            created_by: None,
        },
    )
    .await?
    {
        Posted::Booked { id, balance } => (id, balance),
        Posted::Duplicate | Posted::Insufficient { .. } => {
            return Err(StoreError::Invariant("donation booked twice"));
        }
    };
    sqlx::query(
        "UPDATE payment SET state = 'paid', ledger_id = $2, external_ref = COALESCE($3, external_ref), \
         paid_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(ledger_id)
    .bind(external_ref)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Credited::Done {
        account_id,
        credits,
        balance,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adjusted {
    NotFound,
    /// Not paid (no credits were given): the status is kept, nothing booked.
    NotPaid,
    Done {
        account_id: Uuid,
        /// Credits taken (positive) or given back (negative) now.
        booked: i64,
        shortfall: i64,
    },
}

/// Applies the provider's current refund total and/or dispute status to the payment it belongs to and books the
/// difference to what should be reversed.
pub async fn adjust(
    pool: &PgPool,
    provider: &str,
    external_ref: &str,
    refunded_amount: Option<i64>,
    dispute: Option<&str>,
) -> Result<Adjusted, StoreError> {
    let mut tx = pool.begin().await?;
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        account_id: Uuid,
        state: String,
        amount: i64,
        credits: i64,
        refunded_amount: i64,
        dispute: Option<String>,
        reversed: i64,
        adjustments: i32,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT id, account_id, state, amount, credits, refunded_amount, dispute, reversed, adjustments \
         FROM payment WHERE provider = $1 AND external_ref = $2 FOR UPDATE",
    )
    .bind(provider)
    .bind(external_ref)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(r) = row else {
        return Ok(Adjusted::NotFound);
    };
    // Refund totals only grow; an older event arriving late must not shrink them.
    let refunded = refunded_amount.map_or(r.refunded_amount, |n| n.max(r.refunded_amount));
    let dispute = dispute.map(str::to_string).or(r.dispute);
    if r.state != "paid" {
        sqlx::query("UPDATE payment SET refunded_amount = $2, dispute = $3, updated_at = now() WHERE id = $1")
            .bind(r.id)
            .bind(refunded)
            .bind(&dispute)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(Adjusted::NotPaid);
    }
    let target = reversal_target(r.credits, r.amount, refunded, dispute.as_deref());
    let mut reversed = r.reversed;
    let mut adjustments = r.adjustments;
    let due = target - reversed;
    if due > 0 {
        let taken = take(&mut tx, r.account_id, r.id, &mut adjustments, due).await?;
        reversed += taken;
    } else if due < 0 {
        book(&mut tx, r.account_id, r.id, &mut adjustments, -due).await?;
        reversed += due;
    }
    let shortfall = (target - reversed).max(0);
    sqlx::query(
        "UPDATE payment SET refunded_amount = $2, dispute = $3, reversed = $4, shortfall = $5, adjustments = $6, \
         updated_at = now() WHERE id = $1",
    )
    .bind(r.id)
    .bind(refunded)
    .bind(&dispute)
    .bind(reversed)
    .bind(shortfall)
    .bind(adjustments)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Adjusted::Done {
        account_id: r.account_id,
        booked: reversed - r.reversed,
        shortfall,
    })
}

fn posting<'a>(
    account_id: Uuid,
    amount: i64,
    reason: &'a str,
    reference: &'a str,
    key: &'a str,
) -> Posting<'a> {
    Posting {
        account_id,
        currency: "credits",
        amount,
        reason,
        ref_type: Some("payment"),
        ref_id: Some(reference),
        idem_key: Some(key),
        created_by: None,
    }
}

/// Takes up to `due` credits (what the balance allows); returns how many. The wallet row stays locked inside the
/// transaction, so the balance a refused debit reports is still the balance for the second try.
async fn take(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    id: Uuid,
    adjustments: &mut i32,
    due: i64,
) -> Result<i64, StoreError> {
    let reference = id.to_string();
    let mut want = due;
    while want > 0 {
        let key = format!("donation-adj:{id}:{}", *adjustments + 1);
        match ledger::post_in(
            tx,
            &posting(account_id, -want, "donation_reversal", &reference, &key),
        )
        .await?
        {
            Posted::Booked { .. } => {
                *adjustments += 1;
                return Ok(want);
            }
            Posted::Insufficient { balance } if balance < want => want = balance,
            Posted::Insufficient { .. } | Posted::Duplicate => {
                return Err(StoreError::Invariant("donation reversal under lock"));
            }
        }
    }
    Ok(0)
}

/// Gives `amount` credits back (a chargeback was won).
async fn book(
    tx: &mut Transaction<'_, Postgres>,
    account_id: Uuid,
    id: Uuid,
    adjustments: &mut i32,
    amount: i64,
) -> Result<(), StoreError> {
    *adjustments += 1;
    let reference = id.to_string();
    let key = format!("donation-adj:{id}:{adjustments}");
    match ledger::post_in(
        tx,
        &posting(account_id, amount, "donation_restored", &reference, &key),
    )
    .await?
    {
        Posted::Booked { .. } => Ok(()),
        _ => Err(StoreError::Invariant("donation restore under lock")),
    }
}

/// Records a webhook delivery; `false` if this event id was seen before.
pub async fn record_event(
    pool: &PgPool,
    provider: &str,
    event_id: &str,
    kind: &str,
) -> Result<bool, StoreError> {
    let n = sqlx::query(
        "INSERT INTO webhook_event (provider, event_id, kind) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(provider)
    .bind(event_id)
    .bind(kind)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

pub async fn event_result(
    pool: &PgPool,
    provider: &str,
    event_id: &str,
    payment_id: Option<Uuid>,
    result: &str,
) -> Result<(), StoreError> {
    sqlx::query("UPDATE webhook_event SET payment_id = $3, result = $4 WHERE provider = $1 AND event_id = $2")
        .bind(provider)
        .bind(event_id)
        .bind(payment_id)
        .bind(result)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::reversal_target;

    #[test]
    fn refunds_take_their_share_rounded_up_and_disputes_take_all_until_won() {
        assert_eq!(reversal_target(500, 1000, 0, None), 0);
        assert_eq!(reversal_target(500, 1000, 500, None), 250);
        assert_eq!(
            reversal_target(500, 1000, 1, None),
            1,
            "no credits for refunded money"
        );
        assert_eq!(reversal_target(500, 1000, 1000, None), 500);
        assert_eq!(reversal_target(500, 1000, 5000, None), 500);
        assert_eq!(reversal_target(500, 1000, 0, Some("needs_response")), 500);
        assert_eq!(reversal_target(500, 1000, 0, Some("lost")), 500);
        assert_eq!(reversal_target(500, 1000, 500, Some("won")), 250);
        assert_eq!(
            reversal_target(500, 1000, 0, Some("warning_needs_response")),
            0
        );
    }
}

/// What an account gave in `currency`, as far as the money stayed: paid payments minus refunds, without those a
/// chargeback withholds.
pub async fn donated(pool: &PgPool, account_id: Uuid, currency: &str) -> Result<i64, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount - LEAST(refunded_amount, amount)), 0)::bigint FROM payment \
         WHERE account_id = $1 AND currency = $2 AND state = 'paid' AND (dispute IS NULL OR dispute = ANY($3))",
    )
    .bind(account_id)
    .bind(currency)
    .bind(DISPUTE_HARMLESS)
    .fetch_one(pool)
    .await?)
}

/// Donors with a linked Discord account and what they gave in `currency` (see [`donated`]).
pub async fn discord_donors(
    pool: &PgPool,
    currency: &str,
) -> Result<Vec<(Uuid, String, i64)>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT i.account_id, i.subject, t.total FROM account_identity i JOIN ( \
           SELECT account_id, SUM(amount - LEAST(refunded_amount, amount))::bigint AS total FROM payment \
           WHERE currency = $1 AND state = 'paid' AND (dispute IS NULL OR dispute = ANY($2)) GROUP BY account_id \
         ) t ON t.account_id = i.account_id WHERE i.provider = 'discord' AND t.total > 0",
    )
    .bind(currency)
    .bind(DISPUTE_HARMLESS)
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DonorRole {
    pub account_id: Uuid,
    pub discord_id: String,
    pub role_id: Option<String>,
    pub synced_at: OffsetDateTime,
}

/// The Discord roles given so far.
pub async fn donor_roles(pool: &PgPool) -> Result<Vec<DonorRole>, StoreError> {
    Ok(
        sqlx::query_as("SELECT account_id, discord_id, role_id, synced_at FROM discord_donor_role")
            .fetch_all(pool)
            .await?,
    )
}

/// Records the role given (`None`: wanted, but not a member of the server).
pub async fn set_donor_role(
    pool: &PgPool,
    account_id: Uuid,
    discord_id: &str,
    role_id: Option<&str>,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO discord_donor_role (account_id, discord_id, role_id) VALUES ($1, $2, $3) \
         ON CONFLICT (account_id) DO UPDATE SET discord_id = $2, role_id = $3, synced_at = now()",
    )
    .bind(account_id)
    .bind(discord_id)
    .bind(role_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn clear_donor_role(pool: &PgPool, account_id: Uuid) -> Result<(), StoreError> {
    sqlx::query("DELETE FROM discord_donor_role WHERE account_id = $1")
        .bind(account_id)
        .execute(pool)
        .await?;
    Ok(())
}
