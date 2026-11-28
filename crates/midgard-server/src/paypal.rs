//! PayPal Checkout, Orders v2 (checked against developer.paypal.com and its OpenAPI schemas, 2026-11-27): an order
//! with `intent = CAPTURE` and the payer's approval page (`payer-action`), the capture after approval, refunds
//! (`seller_payable_breakdown.total_refunded_amount`) and disputes. Webhook deliveries are verified by posting them
//! back to `verify-webhook-signature` (the raw body, unchanged) – no certificate is fetched from a URL a request
//! names. As with Stripe, credits are only booked after reading the order from the API.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::AppState;

const LIVE: &str = "https://api-m.paypal.com";
const SANDBOX: &str = "https://api-m.sandbox.paypal.com";
const TIMEOUT: Duration = Duration::from_secs(20);

/// Decimals PayPal uses for a currency (it refuses decimals for these three).
pub fn digits(currency: &str) -> u32 {
    if matches!(currency, "jpy" | "huf" | "twd") {
        0
    } else {
        2
    }
}

/// Minor units → PayPal's decimal string (`1000`, `eur` → `10.00`).
pub fn to_value(minor: i64, currency: &str) -> String {
    let d = digits(currency);
    if d == 0 {
        return minor.to_string();
    }
    let unit = 10_i64.pow(d);
    format!(
        "{}.{:0width$}",
        minor / unit,
        minor % unit,
        width = d as usize
    )
}

/// PayPal's decimal string → minor units; `None` for anything that is not a plain non-negative amount with at most
/// the currency's decimals.
pub fn to_minor(value: &str, currency: &str) -> Option<i64> {
    let d = digits(currency) as usize;
    let (whole, frac) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) || frac.len() > d {
        return None;
    }
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let frac = format!("{frac:0<d$}");
    let whole: i64 = whole.parse().ok()?;
    let frac: i64 = if d == 0 { 0 } else { frac.parse().ok()? };
    whole.checked_mul(10_i64.pow(d as u32))?.checked_add(frac)
}

/// PayPal ids are letters, digits and `-`; anything else never goes into a URL.
fn path_id(id: &str) -> Result<&str, &'static str> {
    if !id.is_empty()
        && id.len() <= 255
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Ok(id)
    } else {
        Err("payment_refused")
    }
}

pub struct Client {
    base: String,
    client_id: String,
    secret: String,
    pub webhook_id: String,
}

/// Access tokens per API base and client, until shortly before they expire.
fn tokens() -> &'static Mutex<HashMap<String, (String, Instant)>> {
    static T: OnceLock<Mutex<HashMap<String, (String, Instant)>>> = OnceLock::new();
    T.get_or_init(Mutex::default)
}

impl Client {
    /// `None` when `[donations.paypal]` is missing or its secret cannot be read.
    pub fn from(st: &AppState) -> Option<Self> {
        let c = st.api.config.donations.paypal.as_ref()?;
        let secret = c
            .secret()
            .resolve()
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())?;
        if c.client_id.is_empty() || c.webhook_id.is_empty() {
            return None;
        }
        let base = c
            .endpoint_base
            .clone()
            .unwrap_or_else(|| (if c.sandbox { SANDBOX } else { LIVE }).into());
        Some(Self {
            base,
            client_id: c.client_id.clone(),
            secret,
            webhook_id: c.webhook_id.clone(),
        })
    }

    async fn token(&self, st: &AppState) -> Result<String, &'static str> {
        let key = format!("{}|{}", self.base, self.client_id);
        if let Some((t, until)) = tokens().lock().expect("lock").get(&key)
            && Instant::now() < *until
        {
            return Ok(t.clone());
        }
        #[derive(Deserialize)]
        struct Token {
            access_token: String,
            expires_in: u64,
        }
        let res = st
            .api
            .http
            .post(format!("{}/v1/oauth2/token", self.base))
            .basic_auth(&self.client_id, Some(&self.secret))
            .form(&[("grant_type", "client_credentials")])
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|_| "payment_unreachable")?;
        if !res.status().is_success() {
            tracing::warn!(status = %res.status(), "paypal refused the client credentials");
            return Err("payment_refused");
        }
        let t: Token = res.json().await.map_err(|_| "payment_refused")?;
        let until = Instant::now() + Duration::from_secs(t.expires_in.saturating_sub(120).max(60));
        tokens()
            .lock()
            .expect("lock")
            .insert(key, (t.access_token.clone(), until));
        Ok(t.access_token)
    }

    async fn call(
        &self,
        st: &AppState,
        method: reqwest::Method,
        path: &str,
        request_id: Option<&str>,
        body: Option<String>,
    ) -> Result<(reqwest::StatusCode, Value), &'static str> {
        let token = self.token(st).await?;
        let mut req = st
            .api
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(token)
            .header("Prefer", "return=representation")
            .timeout(TIMEOUT);
        if let Some(id) = request_id {
            req = req.header("PayPal-Request-Id", id);
        }
        if let Some(b) = body {
            req = req
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(b);
        }
        let res = req.send().await.map_err(|_| "payment_unreachable")?;
        let status = res.status();
        let v = res.json().await.unwrap_or(Value::Null);
        Ok((status, v))
    }

    async fn get<T: for<'de> Deserialize<'de>>(
        &self,
        st: &AppState,
        path: &str,
    ) -> Result<T, &'static str> {
        let (status, v) = self
            .call(st, reqwest::Method::GET, path, None, None)
            .await?;
        if !status.is_success() {
            return Err("payment_refused");
        }
        serde_json::from_value(v).map_err(|_| "payment_refused")
    }

    /// An order for one payment; the payment id is the request id (a retried request makes no second order), the
    /// purchase unit's `reference_id` and `custom_id`. Returns the order id and the approval page.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_order(
        &self,
        st: &AppState,
        payment_id: &str,
        amount: i64,
        currency: &str,
        description: &str,
        return_url: &str,
        cancel_url: &str,
    ) -> Result<(String, String), &'static str> {
        let body = json!({
            "intent": "CAPTURE",
            "purchase_units": [{
                "reference_id": payment_id,
                "custom_id": payment_id,
                "description": description,
                "amount": { "currency_code": currency.to_ascii_uppercase(), "value": to_value(amount, currency) },
            }],
            "payment_source": { "paypal": { "experience_context": {
                "return_url": return_url,
                "cancel_url": cancel_url,
                "user_action": "PAY_NOW",
                "shipping_preference": "NO_SHIPPING",
            }}},
        });
        let (status, v) = self
            .call(
                st,
                reqwest::Method::POST,
                "/v2/checkout/orders",
                Some(payment_id),
                Some(body.to_string()),
            )
            .await?;
        if !status.is_success() {
            tracing::warn!(%status, "paypal refused the order");
            return Err("payment_refused");
        }
        let id = v
            .get("id")
            .and_then(Value::as_str)
            .ok_or("payment_refused")?;
        let url = v
            .get("links")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find(|l| {
                matches!(
                    l.get("rel").and_then(Value::as_str),
                    Some("payer-action" | "approve")
                )
            })
            .and_then(|l| l.get("href").and_then(Value::as_str))
            .ok_or("payment_refused")?;
        Ok((id.to_string(), url.to_string()))
    }

    pub async fn order(&self, st: &AppState, id: &str) -> Result<Order, &'static str> {
        self.get(st, &format!("/v2/checkout/orders/{}", path_id(id)?))
            .await
    }

    /// Captures an approved order (idempotent through the request id); an order captured before is read instead.
    pub async fn capture(
        &self,
        st: &AppState,
        id: &str,
        request_id: &str,
    ) -> Result<Order, &'static str> {
        let path = format!("/v2/checkout/orders/{}/capture", path_id(id)?);
        let (status, v) = self
            .call(
                st,
                reqwest::Method::POST,
                &path,
                Some(request_id),
                Some("{}".into()),
            )
            .await?;
        if status.is_success() {
            return serde_json::from_value(v).map_err(|_| "payment_refused");
        }
        let issue = v
            .pointer("/details/0/issue")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if issue == "ORDER_ALREADY_CAPTURED" {
            return self.order(st, id).await;
        }
        tracing::warn!(%status, issue, "paypal did not capture the order");
        Err("payment_refused")
    }

    pub async fn capture_details(&self, st: &AppState, id: &str) -> Result<Capture, &'static str> {
        self.get(st, &format!("/v2/payments/captures/{}", path_id(id)?))
            .await
    }

    pub async fn refund(&self, st: &AppState, id: &str) -> Result<Refund, &'static str> {
        self.get(st, &format!("/v2/payments/refunds/{}", path_id(id)?))
            .await
    }

    pub async fn dispute(&self, st: &AppState, id: &str) -> Result<Dispute, &'static str> {
        self.get(st, &format!("/v1/customer/disputes/{}", path_id(id)?))
            .await
    }

    /// PayPal's own check of a webhook delivery. The event goes back exactly as received (re-serialising it can fail
    /// the check), so the request body is assembled around the raw bytes.
    pub async fn verify_webhook(
        &self,
        st: &AppState,
        headers: &HeaderMap,
        raw: &str,
    ) -> Result<bool, &'static str> {
        let h = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
        };
        let field = |v: &str| serde_json::to_string(v).unwrap_or_else(|_| "\"\"".into());
        let body = format!(
            "{{\"auth_algo\":{},\"cert_url\":{},\"transmission_id\":{},\"transmission_sig\":{},\"transmission_time\":{},\"webhook_id\":{},\"webhook_event\":{raw}}}",
            field(h("paypal-auth-algo")),
            field(h("paypal-cert-url")),
            field(h("paypal-transmission-id")),
            field(h("paypal-transmission-sig")),
            field(h("paypal-transmission-time")),
            field(&self.webhook_id),
        );
        let (status, v) = self
            .call(
                st,
                reqwest::Method::POST,
                "/v1/notifications/verify-webhook-signature",
                None,
                Some(body),
            )
            .await?;
        if !status.is_success() {
            return Err("payment_refused");
        }
        Ok(v.get("verification_status").and_then(Value::as_str) == Some("SUCCESS"))
    }
}

#[derive(Debug, Deserialize)]
pub struct Money {
    pub currency_code: String,
    pub value: String,
}

#[derive(Debug, Deserialize)]
pub struct Order {
    pub id: String,
    /// `CREATED`, `SAVED`, `APPROVED`, `VOIDED`, `COMPLETED`, `PAYER_ACTION_REQUIRED`.
    pub status: String,
    #[serde(default)]
    pub purchase_units: Vec<PurchaseUnit>,
}

#[derive(Debug, Deserialize)]
pub struct PurchaseUnit {
    pub reference_id: Option<String>,
    pub custom_id: Option<String>,
    pub payments: Option<Payments>,
}

#[derive(Debug, Deserialize)]
pub struct Payments {
    #[serde(default)]
    pub captures: Vec<Capture>,
}

#[derive(Debug, Deserialize)]
pub struct Capture {
    pub id: String,
    /// `COMPLETED`, `DECLINED`, `PARTIALLY_REFUNDED`, `PENDING`, `REFUNDED`, `FAILED`.
    pub status: String,
    pub amount: Option<Money>,
    pub supplementary_data: Option<Value>,
}

impl Capture {
    pub fn order_id(&self) -> Option<&str> {
        self.supplementary_data
            .as_ref()?
            .pointer("/related_ids/order_id")?
            .as_str()
    }
}

#[derive(Debug, Deserialize)]
pub struct Refund {
    pub seller_payable_breakdown: Option<Value>,
    #[serde(default)]
    pub links: Vec<Value>,
}

impl Refund {
    /// Everything refunded from the capture so far.
    pub fn total_refunded(&self) -> Option<Money> {
        serde_json::from_value(
            self.seller_payable_breakdown
                .as_ref()?
                .get("total_refunded_amount")?
                .clone(),
        )
        .ok()
    }

    /// The capture the refund belongs to (the `up` link).
    pub fn capture_id(&self) -> Option<String> {
        let href = self
            .links
            .iter()
            .find(|l| l.get("rel").and_then(Value::as_str) == Some("up"))?
            .get("href")?
            .as_str()?;
        let (path, id) = href.rsplit_once('/')?;
        path.ends_with("/v2/payments/captures")
            .then(|| id.to_string())
    }
}

#[derive(Debug, Deserialize)]
pub struct Dispute {
    /// `OPEN`, `WAITING_FOR_BUYER_RESPONSE`, `WAITING_FOR_SELLER_RESPONSE`, `UNDER_REVIEW`, `RESOLVED`, `OTHER`.
    pub status: String,
    pub dispute_outcome: Option<Value>,
    #[serde(default)]
    pub disputed_transactions: Vec<Value>,
}

impl Dispute {
    /// MidgardCP's dispute state: `won` (the seller keeps the money), `lost`, or `open` (withheld meanwhile).
    pub fn state(&self) -> &'static str {
        if self.status != "RESOLVED" {
            return "open";
        }
        match self
            .dispute_outcome
            .as_ref()
            .and_then(|o| o.get("outcome_code"))
            .and_then(Value::as_str)
        {
            Some("RESOLVED_SELLER_FAVOUR" | "CANCELED_BY_BUYER" | "DENIED") => "won",
            _ => "lost",
        }
    }

    /// The captures (seller transaction ids) the dispute is about.
    pub fn captures(&self) -> Vec<String> {
        self.disputed_transactions
            .iter()
            .filter_map(|t| t.get("seller_transaction_id").and_then(Value::as_str))
            .map(str::to_string)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_convert_without_floating_point() {
        assert_eq!(to_value(1000, "eur"), "10.00");
        assert_eq!(to_value(5, "usd"), "0.05");
        assert_eq!(to_value(1500, "jpy"), "1500");
        assert_eq!(to_minor("10.00", "eur"), Some(1000));
        assert_eq!(to_minor("10.5", "eur"), Some(1050));
        assert_eq!(to_minor("10", "eur"), Some(1000));
        assert_eq!(to_minor("1500", "jpy"), Some(1500));
        for bad in ["10.001", "-1.00", "1e3", "", ".5", "10,00", "1.5x"] {
            assert_eq!(to_minor(bad, "eur"), None, "{bad}");
        }
        assert_eq!(to_minor("10.5", "jpy"), None);
    }

    #[test]
    fn dispute_outcomes_and_refund_links() {
        let d = |status: &str, outcome: &str| Dispute {
            status: status.into(),
            dispute_outcome: Some(json!({ "outcome_code": outcome })),
            disputed_transactions: vec![json!({ "seller_transaction_id": "CAP1" })],
        };
        assert_eq!(d("WAITING_FOR_SELLER_RESPONSE", "NONE").state(), "open");
        assert_eq!(d("RESOLVED", "RESOLVED_SELLER_FAVOUR").state(), "won");
        assert_eq!(d("RESOLVED", "RESOLVED_BUYER_FAVOUR").state(), "lost");
        assert_eq!(d("RESOLVED", "ACCEPTED").state(), "lost");
        assert_eq!(d("OPEN", "NONE").captures(), ["CAP1"]);
        let r: Refund = serde_json::from_value(json!({
            "seller_payable_breakdown": { "total_refunded_amount": { "currency_code": "EUR", "value": "5.00" } },
            "links": [{ "rel": "self", "href": "https://api-m.paypal.com/v2/payments/refunds/R1" },
                      { "rel": "up", "href": "https://api-m.paypal.com/v2/payments/captures/CAP1" }],
        }))
        .unwrap();
        assert_eq!(r.capture_id().as_deref(), Some("CAP1"));
        assert_eq!(r.total_refunded().unwrap().value, "5.00");
    }
}
