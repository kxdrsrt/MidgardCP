//! NOWPayments (checked against its API documentation, 2026-11-27): an invoice per payment (`order_id` = payment
//! id) on NOWPayments' hosted page; the buyer picks a coin there, which makes a payment under the invoice. IPN
//! callbacks carry `x-nowpayments-sig` = hex HMAC-SHA512 (IPN secret) of the body with its keys sorted, written like
//! `JSON.stringify`. A callback only names the payment: credits are booked after reading it from the API
//! (`GET /v1/payment/{id}`), once it is `finished` for exactly this payment's price.

use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha512;
use subtle::ConstantTimeEq;

use crate::app::AppState;

const LIVE: &str = "https://api.nowpayments.io";
const SANDBOX: &str = "https://api-sandbox.nowpayments.io";
const TIMEOUT: Duration = Duration::from_secs(20);

/// The body as NOWPayments signs it: keys sorted at every level, no spaces, numbers and strings as JavaScript writes
/// them. `arrays_as_objects` follows NOWPayments' Node sample, which turns arrays into `{"0":…}` objects.
fn canonical(v: &Value, arrays_as_objects: bool, out: &mut String) {
    match v {
        Value::Object(m) => {
            // serde_json's map is ordered by key (no `preserve_order`), which is the sort NOWPayments means.
            out.push('{');
            for (i, (k, v)) in m.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                canonical(v, arrays_as_objects, out);
            }
            out.push('}');
        }
        Value::Array(a) if arrays_as_objects => {
            let mut keys: Vec<String> = (0..a.len()).map(|i| i.to_string()).collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(k.clone()).to_string());
                out.push(':');
                canonical(
                    &a[k.parse::<usize>().expect("index")],
                    arrays_as_objects,
                    out,
                );
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(v, arrays_as_objects, out);
            }
            out.push(']');
        }
        Value::Number(n) => match n.as_f64() {
            // JavaScript has one number type: `15.0` is written `15`.
            Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e21 => {
                out.push_str(&format!("{f:.0}"));
            }
            _ => out.push_str(&n.to_string()),
        },
        other => out.push_str(&other.to_string()),
    }
}

/// `x-nowpayments-sig` against the delivered body.
pub fn verify(header: &str, body: &Value, secret: &str) -> bool {
    let Ok(sig) = hex::decode(header.trim()) else {
        return false;
    };
    [false, true].into_iter().any(|arrays_as_objects| {
        let mut text = String::new();
        canonical(body, arrays_as_objects, &mut text);
        let Ok(mut mac) = Hmac::<Sha512>::new_from_slice(secret.as_bytes()) else {
            return false;
        };
        mac.update(text.as_bytes());
        bool::from(sig.as_slice().ct_eq(mac.finalize().into_bytes().as_slice()))
    })
}

/// NOWPayments ids are numbers (sent as numbers or strings).
pub fn id_of(v: Option<&Value>) -> Option<String> {
    let s = match v? {
        Value::Number(n) => n.as_u64()?.to_string(),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    (!s.is_empty() && s.len() <= 30 && s.bytes().all(|b| b.is_ascii_digit())).then_some(s)
}

pub struct Client {
    base: String,
    api_key: String,
    pub ipn_secret: String,
}

impl Client {
    /// `None` when `[donations.nowpayments]` is missing or a key cannot be read.
    pub fn from(st: &AppState) -> Option<Self> {
        let c = st.api.config.donations.nowpayments.as_ref()?;
        let read = |s: midgard_core::config::SecretSource| {
            s.resolve().ok().flatten().filter(|v| !v.is_empty())
        };
        let base = c
            .endpoint_base
            .clone()
            .unwrap_or_else(|| (if c.sandbox { SANDBOX } else { LIVE }).into());
        Some(Self {
            base,
            api_key: read(c.api_key())?,
            ipn_secret: read(c.ipn_secret())?,
        })
    }

    /// An invoice for one payment; returns its id and the payment page.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_invoice(
        &self,
        st: &AppState,
        payment_id: &str,
        amount: i64,
        currency: &str,
        description: &str,
        ipn_url: &str,
        success_url: &str,
        cancel_url: &str,
    ) -> Result<(String, String), &'static str> {
        let price: Value = crate::money::to_decimal(amount, currency)
            .parse::<serde_json::Number>()
            .map(Value::Number)
            .map_err(|_| "payment_refused")?;
        let body = json!({
            "price_amount": price,
            "price_currency": currency,
            "order_id": payment_id,
            "order_description": description,
            "ipn_callback_url": ipn_url,
            "success_url": success_url,
            "cancel_url": cancel_url,
        });
        let res = st
            .api
            .http
            .post(format!("{}/v1/invoice", self.base))
            .header("x-api-key", &self.api_key)
            .json(&body)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|_| "payment_unreachable")?;
        if !res.status().is_success() {
            tracing::warn!(status = %res.status(), "nowpayments refused the invoice");
            return Err("payment_refused");
        }
        let v: Value = res.json().await.map_err(|_| "payment_refused")?;
        let id = id_of(v.get("id")).ok_or("payment_refused")?;
        let url = v
            .get("invoice_url")
            .and_then(Value::as_str)
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
            .ok_or("payment_refused")?;
        Ok((id, url.to_string()))
    }

    /// A payment as NOWPayments has it now.
    pub async fn payment(&self, st: &AppState, id: &str) -> Result<Value, &'static str> {
        if id_of(Some(&Value::String(id.into()))).is_none() {
            return Err("payment_refused");
        }
        let res = st
            .api
            .http
            .get(format!("{}/v1/payment/{id}", self.base))
            .header("x-api-key", &self.api_key)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|_| "payment_unreachable")?;
        if !res.status().is_success() {
            return Err("payment_refused");
        }
        res.json().await.map_err(|_| "payment_refused")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Computed with NOWPayments' Node sample (`sortObject`, `JSON.stringify`, HMAC-SHA512 with `ipn-secret`).
    const SAMPLE_SIG: &str = "85c73781bb88f3e2216869bae33ceba72d3a25c756eae8833c0a8f257548e2f298303e388b32720693e7cc097deeed9227076fa718b43de3b7db53b0062c0fcb";

    #[test]
    fn signature_sorts_keys_and_writes_like_javascript() {
        let body = r#"{ "payment_status":"finished", "payment_id":123456789, "price_amount":10.5,
            "order_id":"o-1", "fee":{ "withdrawalFee":0, "depositFee":0.09853637216235617 },
            "invoice_id":4522625843, "pay_currency":"btc", "order_description":"500 Credits / €" }"#;
        let v: Value = serde_json::from_str(body).unwrap();
        let mut text = String::new();
        canonical(&v, false, &mut text);
        assert_eq!(
            text,
            r#"{"fee":{"depositFee":0.09853637216235617,"withdrawalFee":0},"invoice_id":4522625843,"order_description":"500 Credits / €","order_id":"o-1","pay_currency":"btc","payment_id":123456789,"payment_status":"finished","price_amount":10.5}"#
        );
        assert!(verify(SAMPLE_SIG, &v, "ipn-secret"));
        assert!(!verify(SAMPLE_SIG, &v, "other"));
        let mut changed = v.clone();
        changed["price_amount"] = json!(1000);
        assert!(!verify(SAMPLE_SIG, &changed, "ipn-secret"));
        assert!(!verify("not hex", &v, "ipn-secret"));
    }

    #[test]
    fn numbers_and_arrays_as_javascript_has_them() {
        let v: Value = serde_json::from_str(r#"{"a":15.0,"b":[3,1],"c":1e-7,"d":12}"#).unwrap();
        let mut kept = String::new();
        canonical(&v, false, &mut kept);
        assert_eq!(kept, r#"{"a":15,"b":[3,1],"c":1e-7,"d":12}"#);
        let mut node = String::new();
        canonical(&v, true, &mut node);
        assert_eq!(node, r#"{"a":15,"b":{"0":3,"1":1},"c":1e-7,"d":12}"#);
    }

    #[test]
    fn ids_are_digits() {
        assert_eq!(
            id_of(Some(&json!(5745459419_u64))),
            Some("5745459419".into())
        );
        assert_eq!(id_of(Some(&json!("4522625843"))), Some("4522625843".into()));
        for bad in [json!("../x"), json!(""), json!(-1), json!(1.5), json!(null)] {
            assert_eq!(id_of(Some(&bad)), None, "{bad}");
        }
    }
}
