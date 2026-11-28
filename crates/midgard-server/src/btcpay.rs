//! BTCPay Server, Greenfield API (checked against its OpenAPI document and the server source, v2.4.7, 2026-11-27):
//! an invoice per payment (`metadata.orderId` = payment id), the buyer pays on the server's checkout page, and the
//! webhook (`BTCPay-Sig: sha256=<hex HMAC-SHA256(secret, raw body)>`) only says "look again": credits are booked after
//! reading the invoice from the API, once it is `Settled` for exactly this payment's amount. The store-scoped invoice
//! path works on 1.x and 2.x servers.

use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::app::AppState;

const TIMEOUT: Duration = Duration::from_secs(20);

/// `BTCPay-Sig` against the raw body.
pub fn verify(header: &str, body: &[u8], secret: &str) -> bool {
    let Some(sig) = header
        .trim()
        .strip_prefix("sha256=")
        .and_then(|h| hex::decode(h).ok())
    else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    bool::from(sig.as_slice().ct_eq(mac.finalize().into_bytes().as_slice()))
}

/// BTCPay ids are base58-like; anything else never goes into a URL.
fn path_id(id: &str) -> Result<&str, &'static str> {
    if !id.is_empty() && id.len() <= 100 && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        Ok(id)
    } else {
        Err("payment_refused")
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invoice {
    pub id: String,
    #[serde(default)]
    pub store_id: String,
    #[serde(default)]
    pub amount: String,
    #[serde(default)]
    pub currency: String,
    /// `New`, `Processing` (paid, not yet confirmed), `Settled`, `Expired`, `Invalid`.
    pub status: String,
    #[serde(default)]
    pub checkout_link: Option<String>,
    #[serde(default)]
    pub metadata: Value,
}

impl Invoice {
    pub fn order_id(&self) -> Option<&str> {
        self.metadata.get("orderId").and_then(Value::as_str)
    }
}

pub struct Client {
    base: String,
    pub store_id: String,
    api_key: String,
    pub webhook_secret: String,
}

impl Client {
    /// `None` when `[donations.btcpay]` is missing or incomplete.
    pub fn from(st: &AppState) -> Option<Self> {
        let c = st.api.config.donations.btcpay.as_ref()?;
        let read = |s: midgard_core::config::SecretSource| {
            s.resolve().ok().flatten().filter(|v| !v.is_empty())
        };
        let base = c.url.trim_end_matches('/');
        if !(base.starts_with("https://") || base.starts_with("http://"))
            || path_id(&c.store_id).is_err()
        {
            return None;
        }
        Some(Self {
            base: base.to_string(),
            store_id: c.store_id.clone(),
            api_key: read(c.api_key())?,
            webhook_secret: read(c.webhook_secret())?,
        })
    }

    fn request(
        &self,
        st: &AppState,
        method: reqwest::Method,
        path: &str,
    ) -> reqwest::RequestBuilder {
        st.api
            .http
            .request(
                method,
                format!("{}/api/v1/stores/{}{path}", self.base, self.store_id),
            )
            .header(
                reqwest::header::AUTHORIZATION,
                format!("token {}", self.api_key),
            )
            .timeout(TIMEOUT)
    }

    /// An invoice for one payment; returns its id and the checkout page. BTCPay sends the buyer back to `redirect`
    /// (`{InvoiceId}` is filled in) once paid.
    pub async fn create_invoice(
        &self,
        st: &AppState,
        payment_id: &str,
        amount: i64,
        currency: &str,
        description: &str,
        redirect: &str,
    ) -> Result<(String, String), &'static str> {
        let body = json!({
            "amount": crate::money::to_decimal(amount, currency),
            "currency": currency.to_ascii_uppercase(),
            "metadata": { "orderId": payment_id, "itemDesc": description },
            "checkout": { "redirectURL": redirect, "redirectAutomatically": true },
        });
        let res = self
            .request(st, reqwest::Method::POST, "/invoices")
            .json(&body)
            .send()
            .await
            .map_err(|_| "payment_unreachable")?;
        if !res.status().is_success() {
            tracing::warn!(status = %res.status(), "btcpay refused the invoice");
            return Err("payment_refused");
        }
        let inv: Invoice = res.json().await.map_err(|_| "payment_refused")?;
        let link = inv
            .checkout_link
            .filter(|l| l.starts_with("https://") || l.starts_with("http://"))
            .ok_or("payment_refused")?;
        Ok((inv.id, link))
    }

    pub async fn invoice(&self, st: &AppState, id: &str) -> Result<Invoice, &'static str> {
        let res = self
            .request(
                st,
                reqwest::Method::GET,
                &format!("/invoices/{}", path_id(id)?),
            )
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

    #[test]
    fn signature_is_an_hmac_of_the_raw_body() {
        let body = br#"{"deliveryId":"D1","type":"InvoiceSettled","invoiceId":"INV1"}"#;
        let mut mac = Hmac::<Sha256>::new_from_slice(b"whsec").unwrap();
        mac.update(body);
        let good = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
        assert!(verify(&good, body, "whsec"));
        assert!(verify(
            &good.to_ascii_uppercase().replace("SHA256=", "sha256="),
            body,
            "whsec"
        ));
        assert!(!verify(&good, body, "other"));
        assert!(!verify(
            &good,
            br#"{"deliveryId":"D1","type":"InvoiceSettled","invoiceId":"INV2"}"#,
            "whsec"
        ));
        assert!(!verify(good.trim_start_matches("sha256="), body, "whsec"));
        assert!(!verify("sha256=zz", body, "whsec"));
        assert!(!verify("", body, "whsec"));
    }

    #[test]
    fn only_plain_ids_go_into_urls() {
        assert!(path_id("7Lf8nDqJXkB3vWcUmvGJYd").is_ok());
        for bad in ["", "../stores", "a/b", "a?b", "a b"] {
            assert!(path_id(bad).is_err(), "{bad}");
        }
    }
}
