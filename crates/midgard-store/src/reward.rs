//! A reward the website pays (attendance, vote, later seasons): an item stack into the web inbox, or points into
//! the ledger. Paid inside the caller's transaction, so the reason for paying and the payment commit together.

use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::StoreError;
use crate::ledger::{self, Posted, Posting};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reward {
    Item { nameid: u32, amount: u32 },
    Points { currency: String, amount: i64 },
}

/// Where a payment went: the inbox entry or the ledger row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paid {
    pub escrow_id: Option<Uuid>,
    pub ledger_id: Option<i64>,
}

/// Pays `reward` to `account_id`. `None` if a points posting with `idem_key` was booked before (nothing written).
pub async fn pay_in(
    conn: &mut PgConnection,
    account_id: Uuid,
    source: &str,
    source_ref: &str,
    reward: &Reward,
    idem_key: Option<&str>,
) -> Result<Option<Paid>, StoreError> {
    match reward {
        Reward::Item { nameid, amount } => {
            let id = crate::escrow::create(
                &mut *conn,
                account_id,
                source,
                &serde_json::json!({ "nameid": nameid, "amount": amount }),
            )
            .await?;
            sqlx::query("UPDATE escrow_item SET source_ref = $2 WHERE id = $1")
                .bind(id)
                .bind(source_ref)
                .execute(&mut *conn)
                .await?;
            Ok(Some(Paid {
                escrow_id: Some(id),
                ledger_id: None,
            }))
        }
        Reward::Points { currency, amount } => {
            match ledger::post_in(
                conn,
                &Posting {
                    account_id,
                    currency,
                    amount: *amount,
                    reason: source,
                    ref_type: Some(source),
                    ref_id: Some(source_ref),
                    idem_key,
                    created_by: None,
                },
            )
            .await?
            {
                Posted::Booked { id, .. } => Ok(Some(Paid {
                    escrow_id: None,
                    ledger_id: Some(id),
                })),
                Posted::Duplicate | Posted::Insufficient { .. } => Ok(None),
            }
        }
    }
}
