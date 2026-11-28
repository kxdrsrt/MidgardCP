//! Stripe (docs/12-landscape.md §5, checked against docs.stripe.com 2026-11-27): Checkout Sessions in `payment` mode,
//! webhook signatures (`Stripe-Signature: t=…,v1=…`, HMAC-SHA256 over `t.body` with the endpoint secret, 5 minutes
//! tolerance, only `v1`), and the objects refunds and disputes point to. Credits are only ever booked after reading
//! the Checkout Session from the API, never from a webhook body alone.

use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::app::AppState;

const API: &str = "https://api.stripe.com";
const TIMEOUT: Duration = Duration::from_secs(15);
/// Stripe's libraries accept signatures up to five minutes old.
pub const TOLERANCE_SECS: i64 = 300;

/// Checks a webhook delivery. `now` in Unix seconds.
pub fn verify(header: &str, body: &[u8], secret: &str, now: i64) -> Result<(), &'static str> {
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", v)) => timestamp = v.parse::<i64>().ok(),
            // Other schemes (`v0` test signatures, debug entries) are ignored: no downgrade.
            Some(("v1", v)) => signatures.extend(hex::decode(v).ok()),
            _ => {}
        }
    }
    let t = timestamp.ok_or("signature_invalid")?;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|_| "signature_invalid")?;
    mac.update(t.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    let expected = mac.finalize().into_bytes();
    if !signatures
        .iter()
        .any(|s| bool::from(s.as_slice().ct_eq(expected.as_slice())))
    {
        return Err("signature_invalid");
    }
    if (now - t).abs() > TOLERANCE_SECS {
        return Err("signature_expired");
    }
    Ok(())
}

pub struct Client {
    base: String,
    key: String,
}

impl Client {
    /// `None` when `[donations.stripe]` is missing or its secret key cannot be read.
    pub fn from(st: &AppState) -> Option<Self> {
        let c = st.api.config.donations.stripe.as_ref()?;
        let key = c
            .secret_key()
            .resolve()
            .ok()
            .flatten()
            .filter(|k| !k.is_empty())?;
        Some(Self {
            base: c.endpoint_base.clone().unwrap_or_else(|| API.into()),
            key,
        })
    }

    async fn get<T: for<'de> Deserialize<'de>>(
        &self,
        st: &AppState,
        path: &str,
    ) -> Result<T, &'static str> {
        let res = st
            .api
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.key)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|_| "payment_unreachable")?;
        if !res.status().is_success() {
            return Err("payment_refused");
        }
        res.json().await.map_err(|_| "payment_refused")
    }

    /// A hosted Checkout page for one payment. The payment id is the idempotency key, the `client_reference_id`
    /// and in the metadata, so a retried request makes no second session and every session points back to it.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_session(
        &self,
        st: &AppState,
        payment_id: &str,
        amount: i64,
        currency: &str,
        name: &str,
        success_url: &str,
        cancel_url: &str,
    ) -> Result<CreatedSession, &'static str> {
        let amount = amount.to_string();
        let form = [
            ("mode", "payment"),
            ("line_items[0][quantity]", "1"),
            ("line_items[0][price_data][currency]", currency),
            ("line_items[0][price_data][unit_amount]", amount.as_str()),
            ("line_items[0][price_data][product_data][name]", name),
            ("client_reference_id", payment_id),
            ("metadata[payment_id]", payment_id),
            ("success_url", success_url),
            ("cancel_url", cancel_url),
        ];
        let res = st
            .api
            .http
            .post(format!("{}/v1/checkout/sessions", self.base))
            .bearer_auth(&self.key)
            .header("Idempotency-Key", payment_id)
            .timeout(TIMEOUT)
            .form(&form)
            .send()
            .await
            .map_err(|_| "payment_unreachable")?;
        if !res.status().is_success() {
            tracing::warn!(status = %res.status(), "stripe refused the checkout session");
            return Err("payment_refused");
        }
        res.json().await.map_err(|_| "payment_refused")
    }

    pub async fn session(&self, st: &AppState, id: &str) -> Result<Session, &'static str> {
        self.get(st, &format!("/v1/checkout/sessions/{}", path_id(id)?))
            .await
    }

    pub async fn charge(&self, st: &AppState, id: &str) -> Result<Charge, &'static str> {
        self.get(st, &format!("/v1/charges/{}", path_id(id)?)).await
    }

    pub async fn dispute(&self, st: &AppState, id: &str) -> Result<Dispute, &'static str> {
        self.get(st, &format!("/v1/disputes/{}", path_id(id)?))
            .await
    }
}

/// Stripe ids are `prefix_` plus letters and digits; anything else never goes into a URL.
fn path_id(id: &str) -> Result<&str, &'static str> {
    if !id.is_empty()
        && id.len() <= 255
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        Ok(id)
    } else {
        Err("payment_refused")
    }
}

#[derive(Debug, Deserialize)]
pub struct CreatedSession {
    pub id: String,
    pub url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Session {
    pub id: String,
    /// `paid`, `unpaid`, `no_payment_required`.
    pub payment_status: String,
    /// `open`, `complete`, `expired`.
    pub status: Option<String>,
    pub amount_total: Option<i64>,
    pub currency: Option<String>,
    pub client_reference_id: Option<String>,
    pub payment_intent: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Charge {
    pub payment_intent: Option<String>,
    pub amount_refunded: i64,
}

#[derive(Debug, Deserialize)]
pub struct Dispute {
    pub payment_intent: Option<String>,
    pub status: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign(secret: &str, t: i64, body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(format!("{t}.").as_bytes());
        mac.update(body);
        hex::encode(mac.finalize().into_bytes())
    }

    #[test]
    fn only_a_fresh_v1_signature_over_the_exact_body_counts() {
        let body = br#"{"id":"evt_1","type":"checkout.session.completed"}"#;
        let (secret, t) = ("whsec_test", 1_800_000_000);
        let good = sign(secret, t, body);
        assert_eq!(
            verify(&format!("t={t},v1={good}"), body, secret, t + 10),
            Ok(())
        );
        // Several v1 entries (secret rolled): one valid is enough; debug entries are ignored.
        let header = format!(
            "t={t},v1={},v1={good},v0={good},secret=whsec_x",
            "00".repeat(32)
        );
        assert_eq!(verify(&header, body, secret, t), Ok(()));
        assert_eq!(
            verify(&format!("t={t},v1={good}"), b"{}", secret, t),
            Err("signature_invalid")
        );
        assert_eq!(
            verify(&format!("t={t},v1={good}"), body, "whsec_other", t),
            Err("signature_invalid")
        );
        assert_eq!(
            verify(&format!("t={t},v0={good}"), body, secret, t),
            Err("signature_invalid")
        );
        assert_eq!(
            verify(&format!("v1={good}"), body, secret, t),
            Err("signature_invalid")
        );
        assert_eq!(
            verify(&format!("t={},v1={good}", t + 1), body, secret, t),
            Err("signature_invalid"),
            "the timestamp is signed"
        );
        assert_eq!(
            verify(
                &format!("t={t},v1={good}"),
                body,
                secret,
                t + TOLERANCE_SECS + 1
            ),
            Err("signature_expired")
        );
    }
}
