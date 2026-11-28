//! Web currencies (`event_points`, `vote_points`, `credits`): balances and history from the ledger, and an hourly
//! check that the cached balances match the ledger.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use midgard_store::ledger;
use serde::Serialize;
use utoipa::ToSchema;

use super::admin::rfc3339;
use super::{ApiResult, Authed, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
const CHECK_EVERY: Duration = Duration::from_secs(3600);

#[derive(Serialize, ToSchema)]
pub struct BalanceView {
    currency: String,
    balance: i64,
}

#[derive(Serialize, ToSchema)]
pub struct PostingView {
    currency: String,
    /// Positive = credit.
    amount: i64,
    balance_after: i64,
    /// `attendance`, `vote`, `staff`, `shop`, …
    reason: String,
    created_at: String,
}

#[derive(Serialize, ToSchema)]
pub struct WalletView {
    balances: Vec<BalanceView>,
    /// The newest 50 postings.
    history: Vec<PostingView>,
}

/// Balances and the newest postings.
#[utoipa::path(get, path = "/me/wallet", tag = "account", operation_id = "wallet",
    responses((status = OK, body = WalletView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in")))]
pub async fn wallet(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<WalletView>> {
    let balances = ledger::balances(&st.pg, auth.account.id)
        .await?
        .into_iter()
        .map(|(currency, balance)| BalanceView { currency, balance })
        .collect();
    let history = ledger::history(&st.pg, auth.account.id, 50)
        .await?
        .into_iter()
        .map(|r| PostingView {
            currency: r.currency,
            amount: r.amount,
            balance_after: r.balance_after,
            reason: r.reason,
            created_at: rfc3339(r.created_at),
        })
        .collect();
    Ok(Json(WalletView { balances, history }))
}

pub fn spawn_check(st: AppState) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(CHECK_EVERY).await;
            match ledger::mismatches(&st.pg).await {
                Ok(m) if m.is_empty() => {}
                Ok(m) => {
                    for (account, currency, wallet, sum) in m {
                        tracing::error!(%account, %currency, wallet, ledger = sum, "wallet balance differs from the ledger");
                    }
                }
                Err(e) => tracing::warn!("ledger check: {e}"),
            }
        }
    });
}
