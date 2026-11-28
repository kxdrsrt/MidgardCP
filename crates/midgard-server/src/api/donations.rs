//! Donations (module `donations`, docs/05-features.md): packages of credits paid through Stripe Checkout or PayPal
//! Checkout. Three ways lead to the credits – the provider's webhook, the player's return to `/donate` and a
//! reconciler every 10 minutes – and all of them read the payment from the provider's API first (PayPal: and capture
//! it once approved) and book through `donation::credit`, which books once. Refunds and chargebacks (webhooks) book
//! credits back as far as the balance allows. Staff need `donations.manage`.

use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use midgard_store::donation::{self, Adjusted, Credited, NewPayment, Payment};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::admin::{Staff, audit};
use super::features;
use super::{ApiError, ApiResult, Authed, ClientIp, Problem};
use crate::app::AppState;
use crate::{btcpay, money, nowpayments, paypal, stripe};

const ERR: &str = "application/problem+json";
const KEY: &str = "donations";
const MAX_OPEN: i64 = 5;
const MAX_PACKAGES: usize = 10;
/// Webhook bodies; the providers' events are a few KiB.
pub const HOOK_PATH: &str = "/hooks/stripe";
pub const PAYPAL_HOOK_PATH: &str = "/hooks/paypal";
pub const BTCPAY_HOOK_PATH: &str = "/hooks/btcpay";
pub const NOWPAYMENTS_HOOK_PATH: &str = "/hooks/nowpayments";
pub const HOOK_MAX_BYTES: usize = 256 * 1024;
/// A PayPal order nobody approved within this time is given up (PayPal lets unapproved orders lapse after hours).
const PAYPAL_ABANDONED: time::Duration = time::Duration::hours(6);
/// NOWPayments waits seven days for coins; after that no callback comes any more.
const NOWPAYMENTS_ABANDONED: time::Duration = time::Duration::days(8);

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Package {
    /// 1–20 characters `a–z`, `0–9`, `-`, `_`.
    id: String,
    /// Price in minor units (cents) of `currency`, 50–1 000 000.
    amount: i64,
    /// Credits booked, 1–10 000 000.
    credits: i64,
    /// Picture on the package: `coins`, `pouch`, `chest`, `gem`, `crown`; `null` = by price (cheapest coins, dearest
    /// crown).
    #[serde(default)]
    icon: Option<String>,
    /// Marked as the popular choice.
    #[serde(default)]
    highlight: bool,
}

pub const ICONS: &[&str] = &["coins", "pouch", "chest", "gem", "crown"];
const MAX_TIERS: usize = 5;

/// A Discord role for donors from a total on.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DonorTier {
    /// Discord role id (digits).
    pub(super) role_id: String,
    /// The role's name and colour (`0xRRGGBB`) when staff picked it; shown on the donation page.
    pub(super) name: String,
    #[serde(default)]
    pub(super) color: u32,
    /// Given from this total on (minor units of `currency`; refunds and withheld chargebacks do not count).
    pub(super) min_total: i64,
}

/// A tier as players see it.
#[derive(Serialize, ToSchema)]
pub struct PublicTier {
    name: String,
    color: u32,
    min_total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DonationSettings {
    /// ISO 4217, lower case (`eur`, `usd`, …).
    pub(super) currency: String,
    /// 1–10 packages.
    packages: Vec<Package>,
    /// Shown above the packages (plain text, up to 2000 characters), e.g. what donations pay for and that there is no
    /// refund for spent credits.
    #[serde(default)]
    notice: String,
    /// Discord roles for donors, up to 5; each donor with a linked Discord account gets the highest one reached.
    #[serde(default)]
    pub(super) donor_roles: Vec<DonorTier>,
}

impl Default for DonationSettings {
    fn default() -> Self {
        let p = |id: &str, amount, credits| Package {
            id: id.into(),
            amount,
            credits,
            icon: None,
            highlight: id == "medium",
        };
        Self {
            currency: "eur".into(),
            packages: vec![
                p("small", 500, 500),
                p("medium", 1000, 1100),
                p("large", 2500, 3000),
            ],
            notice: String::new(),
            donor_roles: Vec::new(),
        }
    }
}

pub(super) async fn settings(st: &AppState) -> ApiResult<DonationSettings> {
    Ok(midgard_store::site::get(&st.pg, KEY)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn checked(b: &DonationSettings) -> Result<(), &'static str> {
    if b.currency.len() != 3 || !b.currency.bytes().all(|c| c.is_ascii_lowercase()) {
        return Err("currency_invalid");
    }
    if b.packages.is_empty() || b.packages.len() > MAX_PACKAGES {
        return Err("packages_invalid");
    }
    for (i, p) in b.packages.iter().enumerate() {
        let id_ok = (1..=20).contains(&p.id.len())
            && p.id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_');
        if !id_ok || b.packages[..i].iter().any(|q| q.id == p.id) {
            return Err("package_id_invalid");
        }
        if !(50..=1_000_000).contains(&p.amount) {
            return Err("price_invalid");
        }
        if !(1..=10_000_000).contains(&p.credits) {
            return Err("amount_invalid");
        }
        if p.icon.as_deref().is_some_and(|i| !ICONS.contains(&i)) {
            return Err("icon_invalid");
        }
    }
    if b.notice.chars().count() > 2000 {
        return Err("notice_invalid");
    }
    let snowflake = |s: &str| (1..=20).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit());
    if b.donor_roles.len() > MAX_TIERS {
        return Err("donor_roles_invalid");
    }
    for (i, t) in b.donor_roles.iter().enumerate() {
        let before = &b.donor_roles[..i];
        if !snowflake(&t.role_id)
            || !(1..=100).contains(&t.name.chars().count())
            || t.color > 0xFF_FFFF
            || !(1..=100_000_000).contains(&t.min_total)
            || before
                .iter()
                .any(|o| o.role_id == t.role_id || o.min_total == t.min_total)
        {
            return Err("donor_roles_invalid");
        }
    }
    Ok(())
}

/// Providers that can take payments now.
fn providers(st: &AppState) -> Vec<String> {
    let stripe = st.api.config.donations.stripe.as_ref().is_some_and(|c| {
        let set = |s: midgard_core::config::SecretSource| {
            s.resolve().ok().flatten().is_some_and(|v| !v.is_empty())
        };
        set(c.secret_key()) && set(c.webhook_secret())
    });
    let mut out = Vec::new();
    if stripe {
        out.push("stripe".to_string());
    }
    if paypal::Client::from(st).is_some() {
        out.push("paypal".to_string());
    }
    if btcpay::Client::from(st).is_some() {
        out.push("btcpay".to_string());
    }
    if nowpayments::Client::from(st).is_some() {
        out.push("nowpayments".to_string());
    }
    out
}

// ---------- player ----------

#[derive(Serialize, ToSchema)]
pub struct DonationsView {
    currency: String,
    packages: Vec<Package>,
    notice: String,
    /// `stripe`, `paypal`, `btcpay`, `nowpayments`; empty = donations are not possible right now.
    providers: Vec<String>,
    /// Discord roles for donors, lowest first; empty when the Discord bot is not set up.
    donor_roles: Vec<PublicTier>,
}

/// Packages and how to pay. Shown to visitors too; paying needs an account.
#[utoipa::path(get, path = "/donations", tag = "donations", operation_id = "donations",
    responses((status = OK, body = DonationsView, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off")))]
pub async fn info(State(st): State<AppState>) -> ApiResult<Json<DonationsView>> {
    features::need(&st, |f| f.donations).await?;
    let s = settings(&st).await?;
    let mut tiers: Vec<PublicTier> = if super::donor_roles::Bot::from(&st).is_some() {
        s.donor_roles
            .into_iter()
            .map(|t| PublicTier {
                name: t.name,
                color: t.color,
                min_total: t.min_total,
            })
            .collect()
    } else {
        Vec::new()
    };
    tiers.sort_by_key(|t| t.min_total);
    Ok(Json(DonationsView {
        currency: s.currency,
        packages: s.packages,
        notice: s.notice,
        providers: providers(&st),
        donor_roles: tiers,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct PaymentView {
    id: String,
    package: String,
    /// Minor units.
    amount: i64,
    currency: String,
    credits: i64,
    /// `created` (not finished), `paid`, `failed`, `expired`.
    state: String,
    /// Minor units refunded by the provider.
    refunded_amount: i64,
    /// Chargeback status at the provider (`needs_response`, `won`, `lost`, …), `null` = none.
    dispute: Option<String>,
    /// Credits booked back (refund or chargeback).
    reversed: i64,
    /// Credits that should have been booked back but were already spent.
    shortfall: i64,
    created_at: String,
    paid_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

fn payment_view(p: Payment, name: Option<String>) -> PaymentView {
    PaymentView {
        id: p.id.to_string(),
        account_id: name.as_ref().map(|_| p.account_id.to_string()),
        display_name: name,
        package: p.package,
        amount: p.amount,
        currency: p.currency,
        credits: p.credits,
        state: p.state,
        refunded_amount: p.refunded_amount,
        dispute: p.dispute,
        reversed: p.reversed,
        shortfall: p.shortfall,
        created_at: rfc3339(p.created_at),
        paid_at: p.paid_at.map(rfc3339),
    }
}

/// The signed-in account's donations (finished ones), newest first.
#[utoipa::path(get, path = "/me/donations", tag = "donations", operation_id = "my_donations",
    responses((status = OK, body = Vec<PaymentView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off")))]
pub async fn mine(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<Vec<PaymentView>>> {
    features::need(&st, |f| f.donations).await?;
    Ok(Json(
        donation::of_account(&st.pg, auth.account.id, 50)
            .await?
            .into_iter()
            .map(|p| payment_view(p, None))
            .collect(),
    ))
}

#[derive(Deserialize, ToSchema)]
pub struct CheckoutBody {
    package: String,
    /// `stripe`, `paypal`, `btcpay` or `nowpayments`.
    #[serde(default = "default_provider")]
    provider: String,
}

fn default_provider() -> String {
    "stripe".into()
}

#[derive(Serialize, ToSchema)]
pub struct CheckoutView {
    /// The provider's payment page; the browser goes there.
    url: String,
}

/// Starts a payment for a package and returns the provider's payment page.
#[utoipa::path(post, path = "/me/donations/checkout", tag = "donations", operation_id = "donation_checkout",
    request_body = CheckoutBody,
    responses((status = OK, body = CheckoutView, description = "Go to `url`"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`email_not_verified`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`provider_unavailable`, `too_many_open_payments` (5 started in the last day)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`package_unknown`"),
        (status = BAD_GATEWAY, body = Problem, content_type = ERR, description = "`payment_unreachable`, `payment_refused`")))]
pub async fn checkout(
    State(st): State<AppState>,
    auth: Authed,
    Json(b): Json<CheckoutBody>,
) -> ApiResult<Json<CheckoutView>> {
    features::need(&st, |f| f.donations).await?;
    if !auth.account.email_verified {
        return Err(ApiError::forbidden("email_not_verified"));
    }
    if !providers(&st).contains(&b.provider) {
        return Err(ApiError::conflict("provider_unavailable"));
    }
    let s = settings(&st).await?;
    let p = s
        .packages
        .iter()
        .find(|p| p.id == b.package)
        .ok_or_else(|| ApiError::bad("package_unknown"))?;
    if donation::open_count(&st.pg, auth.account.id).await? >= MAX_OPEN {
        return Err(ApiError::conflict("too_many_open_payments"));
    }
    let id = donation::create(
        &st.pg,
        &NewPayment {
            account_id: auth.account.id,
            provider: &b.provider,
            package: &p.id,
            amount: p.amount,
            currency: &s.currency,
            credits: p.credits,
        },
    )
    .await?;
    let base = st.api.public_url().trim_end_matches('/');
    let name = format!("{} Credits", p.credits);
    let cancel = format!("{base}/donate?cancelled=1");
    let created = match b.provider.as_str() {
        "btcpay" => match btcpay::Client::from(&st) {
            Some(c) => {
                let back = format!("{base}/donate?provider=btcpay&token={{InvoiceId}}");
                c.create_invoice(&st, &id.to_string(), p.amount, &s.currency, &name, &back)
                    .await
            }
            None => Err("provider_unavailable"),
        },
        "nowpayments" => match nowpayments::Client::from(&st) {
            Some(c) => {
                // The buyer comes back without an id from NOWPayments, so the address carries this payment's.
                let back = format!("{base}/donate?provider=nowpayments&token={id}");
                c.create_invoice(
                    &st,
                    &id.to_string(),
                    p.amount,
                    &s.currency,
                    &name,
                    &format!("{base}{NOWPAYMENTS_HOOK_PATH}"),
                    &back,
                    &cancel,
                )
                .await
            }
            None => Err("provider_unavailable"),
        },
        "paypal" => match paypal::Client::from(&st) {
            Some(c) => {
                let back = format!("{base}/donate?provider=paypal");
                c.create_order(
                    &st,
                    &id.to_string(),
                    p.amount,
                    &s.currency,
                    &name,
                    &back,
                    &cancel,
                )
                .await
            }
            None => Err("provider_unavailable"),
        },
        _ => match stripe::Client::from(&st) {
            Some(c) => c
                .create_session(
                    &st,
                    &id.to_string(),
                    p.amount,
                    &s.currency,
                    &name,
                    &format!("{base}/donate?session_id={{CHECKOUT_SESSION_ID}}"),
                    &cancel,
                )
                .await
                .and_then(|c| c.url.map(|u| (c.id, u)).ok_or("payment_refused")),
            None => Err("provider_unavailable"),
        },
    };
    let (external_id, url) = match created {
        Ok(c) => c,
        Err(code) => {
            donation::close(&st.pg, id, "failed").await?;
            return Err(ApiError::new(StatusCode::BAD_GATEWAY, code));
        }
    };
    donation::set_external_id(&st.pg, id, &external_id).await?;
    Ok(Json(CheckoutView { url }))
}

#[derive(Deserialize, ToSchema)]
pub struct ReturnBody {
    /// Stripe: `session_id` from the return address; PayPal: `token` (the order id); BTCPay: `token` (the invoice
    /// id); NOWPayments: `token` (MidgardCP's payment id).
    session_id: String,
    /// `stripe`, `paypal`, `btcpay` or `nowpayments`.
    #[serde(default = "default_provider")]
    provider: String,
}

/// After the payment page: books the credits now if the provider says it is paid (the webhook may still be on its
/// way), and answers how the payment stands.
#[utoipa::path(post, path = "/me/donations/return", tag = "donations", operation_id = "donation_return",
    request_body = ReturnBody,
    responses((status = OK, body = PaymentView, description = "The payment"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off, or not this account's payment"),
        (status = BAD_GATEWAY, body = Problem, content_type = ERR, description = "`payment_unreachable`, `payment_refused`")))]
pub async fn back(
    State(st): State<AppState>,
    auth: Authed,
    Json(b): Json<ReturnBody>,
) -> ApiResult<Json<PaymentView>> {
    features::need(&st, |f| f.donations).await?;
    let p = if b.provider == "nowpayments" {
        match Uuid::parse_str(&b.session_id) {
            Ok(id) => donation::get(&st.pg, id)
                .await?
                .filter(|p| p.provider == "nowpayments"),
            Err(_) => None,
        }
    } else {
        donation::by_external_id(&st.pg, &b.provider, &b.session_id).await?
    }
    .filter(|p| p.account_id == auth.account.id)
    .ok_or_else(ApiError::not_found)?;
    if p.state == "created" {
        let done = match b.provider.as_str() {
            "paypal" => fulfill_paypal(&st, &b.session_id).await.map(|_| ()),
            "btcpay" => fulfill_btcpay(&st, &b.session_id).await.map(|_| ()),
            // Known once NOWPayments called back about the coins the buyer chose; until then it stays open.
            "nowpayments" => match p.external_ref.as_deref() {
                Some(r) => fulfill_nowpayments(&st, r).await.map(|_| ()),
                None => Ok(()),
            },
            _ => fulfill(&st, &b.session_id).await.map(|_| ()),
        };
        done.map_err(|code| ApiError::new(StatusCode::BAD_GATEWAY, code))?;
        super::donor_roles::nudge(&st);
    }
    let p = donation::get(&st.pg, p.id)
        .await?
        .ok_or_else(ApiError::not_found)?;
    Ok(Json(payment_view(p, None)))
}

// ---------- booking ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fulfilled {
    Credited,
    Already,
    /// Not paid yet (delayed payment methods) or still open.
    Pending,
    Expired,
    /// Paid before, now taken back (BTCPay: marked invalid).
    Reversed,
    /// Not a payment of this site, or Stripe's session does not match it.
    Ignored,
}

impl Fulfilled {
    fn as_str(self) -> &'static str {
        match self {
            Self::Credited => "credited",
            Self::Already => "already",
            Self::Pending => "pending",
            Self::Expired => "expired",
            Self::Reversed => "reversed",
            Self::Ignored => "ignored",
        }
    }
}

/// Reads the Checkout Session from Stripe and books the credits if it is paid and matches the payment exactly.
async fn fulfill(
    st: &AppState,
    session_id: &str,
) -> Result<(Fulfilled, Option<Uuid>), &'static str> {
    let Some(p) = donation::by_external_id(&st.pg, "stripe", session_id)
        .await
        .map_err(|_| "internal")?
    else {
        return Ok((Fulfilled::Ignored, None));
    };
    let client = stripe::Client::from(st).ok_or("provider_unavailable")?;
    let s = client.session(st, session_id).await?;
    let matches = s.id == session_id
        && s.client_reference_id.as_deref() == Some(p.id.to_string().as_str())
        && s.amount_total == Some(p.amount)
        && s.currency
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(&p.currency));
    if !matches {
        tracing::warn!(payment = %p.id, session = session_id, "stripe session does not match the payment");
        return Ok((Fulfilled::Ignored, Some(p.id)));
    }
    if s.payment_status == "paid" {
        let r = donation::credit(&st.pg, p.id, s.payment_intent.as_deref())
            .await
            .map_err(|_| "internal")?;
        return Ok((
            match r {
                Credited::Done { .. } => Fulfilled::Credited,
                Credited::Already => Fulfilled::Already,
                Credited::NotFound => Fulfilled::Ignored,
            },
            Some(p.id),
        ));
    }
    if s.status.as_deref() == Some("expired") {
        donation::close(&st.pg, p.id, "expired")
            .await
            .map_err(|_| "internal")?;
        return Ok((Fulfilled::Expired, Some(p.id)));
    }
    Ok((Fulfilled::Pending, Some(p.id)))
}

fn object_id(event: &Value) -> Option<&str> {
    event.pointer("/data/object/id").and_then(Value::as_str)
}

/// One Stripe event; `Err` = try again later (Stripe retries for three days).
async fn handle_event(
    st: &AppState,
    event: &Value,
) -> Result<(String, Option<Uuid>), &'static str> {
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let id = object_id(event).ok_or("event_invalid")?;
    match kind {
        "checkout.session.completed"
        | "checkout.session.async_payment_succeeded"
        | "checkout.session.expired" => {
            let (r, p) = fulfill(st, id).await?;
            Ok((r.as_str().into(), p))
        }
        "checkout.session.async_payment_failed" => {
            let (r, p) = fulfill(st, id).await?;
            if let (Fulfilled::Pending, Some(p)) = (r, p) {
                donation::close(&st.pg, p, "failed")
                    .await
                    .map_err(|_| "internal")?;
                return Ok(("failed".into(), Some(p)));
            }
            Ok((r.as_str().into(), p))
        }
        "charge.refunded" => {
            let client = stripe::Client::from(st).ok_or("provider_unavailable")?;
            let c = client.charge(st, id).await?;
            let Some(pi) = c.payment_intent else {
                return Ok(("ignored".into(), None));
            };
            adjusted(st, "stripe", &pi, Some(c.amount_refunded), None).await
        }
        k if k.starts_with("charge.dispute.") => {
            let client = stripe::Client::from(st).ok_or("provider_unavailable")?;
            let d = client.dispute(st, id).await?;
            let Some(pi) = d.payment_intent else {
                return Ok(("ignored".into(), None));
            };
            adjusted(st, "stripe", &pi, None, Some(&d.status)).await
        }
        _ => Ok(("ignored".into(), None)),
    }
}

async fn adjusted(
    st: &AppState,
    provider: &str,
    payment_intent: &str,
    refunded: Option<i64>,
    dispute: Option<&str>,
) -> Result<(String, Option<Uuid>), &'static str> {
    let r = donation::adjust(&st.pg, provider, payment_intent, refunded, dispute)
        .await
        .map_err(|_| "internal")?;
    let payment = donation::by_ref(&st.pg, provider, payment_intent)
        .await
        .map_err(|_| "internal")?;
    Ok(match r {
        Adjusted::NotFound => ("ignored".into(), None),
        Adjusted::NotPaid => ("not_paid".into(), payment),
        Adjusted::Done {
            booked, shortfall, ..
        } => {
            if shortfall > 0 {
                tracing::warn!(
                    payment_intent,
                    shortfall,
                    "credits of a reversed donation were already spent"
                );
            }
            (format!("reversed {booked}, shortfall {shortfall}"), payment)
        }
    })
}

/// `POST /hooks/stripe`: Stripe's webhook. 400 for a bad or old signature, 404 while the module or Stripe is off,
/// 200 once handled (also for events MidgardCP does not need), 503 when Stripe's API could not be asked (Stripe
/// retries).
pub async fn stripe_hook(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let not_found = || (StatusCode::NOT_FOUND, "not found").into_response();
    let Some(cfg) = st.api.config.donations.stripe.as_ref() else {
        return not_found();
    };
    if !features::effective(&st).await.is_ok_and(|f| f.donations) {
        return not_found();
    }
    let Some(secret) = cfg
        .webhook_secret()
        .resolve()
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
    else {
        return not_found();
    };
    let header = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let now = OffsetDateTime::now_utc().unix_timestamp();
    if let Err(code) = stripe::verify(header, &body, &secret, now) {
        tracing::warn!("stripe webhook: {code}");
        return (StatusCode::BAD_REQUEST, code).into_response();
    }
    let Ok(event) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, "event_invalid").into_response();
    };
    let event_id = event.get("id").and_then(Value::as_str).unwrap_or_default();
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if event_id.is_empty()
        || donation::record_event(&st.pg, "stripe", event_id, kind)
            .await
            .is_err()
    {
        return (StatusCode::SERVICE_UNAVAILABLE, "unavailable").into_response();
    }
    // Handled again on every delivery: every step books at most once, so a retry after a failure completes it.
    match handle_event(&st, &event).await {
        Ok((result, payment)) => {
            let _ = donation::event_result(&st.pg, "stripe", event_id, payment, &result).await;
            super::donor_roles::nudge(&st);
            (StatusCode::OK, Json(json!({ "received": true }))).into_response()
        }
        Err(code) => {
            tracing::warn!(event = event_id, kind, "stripe webhook not handled: {code}");
            let _ = donation::event_result(&st.pg, "stripe", event_id, None, code).await;
            (StatusCode::SERVICE_UNAVAILABLE, "try again").into_response()
        }
    }
}

/// Reads the PayPal order, captures it once it is approved, and books the credits if the capture completed for
/// exactly this payment.
async fn fulfill_paypal(
    st: &AppState,
    order_id: &str,
) -> Result<(Fulfilled, Option<Uuid>), &'static str> {
    let Some(p) = donation::by_external_id(&st.pg, "paypal", order_id)
        .await
        .map_err(|_| "internal")?
    else {
        return Ok((Fulfilled::Ignored, None));
    };
    let client = paypal::Client::from(st).ok_or("provider_unavailable")?;
    let mut order = client.order(st, order_id).await?;
    if order.status == "APPROVED" {
        order = client
            .capture(st, order_id, &format!("capture-{}", p.id))
            .await?;
    }
    let reference = p.id.to_string();
    let unit = order.purchase_units.first();
    let ours = order.id == order_id
        && unit.is_some_and(|u| {
            u.reference_id.as_deref() == Some(reference.as_str())
                || u.custom_id.as_deref() == Some(reference.as_str())
        });
    if !ours {
        tracing::warn!(payment = %p.id, order = order_id, "paypal order does not belong to the payment");
        return Ok((Fulfilled::Ignored, Some(p.id)));
    }
    match order.status.as_str() {
        "COMPLETED" => {
            let Some(capture) = unit
                .and_then(|u| u.payments.as_ref())
                .and_then(|x| x.captures.first())
            else {
                return Ok((Fulfilled::Pending, Some(p.id)));
            };
            let paid = capture.amount.as_ref().and_then(|m| {
                let cur = m.currency_code.to_ascii_lowercase();
                (cur == p.currency)
                    .then(|| paypal::to_minor(&m.value, &cur))
                    .flatten()
            });
            if paid != Some(p.amount) {
                tracing::warn!(payment = %p.id, order = order_id, "paypal capture does not match the payment");
                return Ok((Fulfilled::Ignored, Some(p.id)));
            }
            match capture.status.as_str() {
                "COMPLETED" | "PARTIALLY_REFUNDED" | "REFUNDED" => {
                    let r = donation::credit(&st.pg, p.id, Some(&capture.id))
                        .await
                        .map_err(|_| "internal")?;
                    Ok((
                        match r {
                            Credited::Done { .. } => Fulfilled::Credited,
                            Credited::Already => Fulfilled::Already,
                            Credited::NotFound => Fulfilled::Ignored,
                        },
                        Some(p.id),
                    ))
                }
                "DECLINED" | "FAILED" => {
                    donation::close(&st.pg, p.id, "failed")
                        .await
                        .map_err(|_| "internal")?;
                    Ok((Fulfilled::Expired, Some(p.id)))
                }
                _ => Ok((Fulfilled::Pending, Some(p.id))),
            }
        }
        "VOIDED" => {
            donation::close(&st.pg, p.id, "failed")
                .await
                .map_err(|_| "internal")?;
            Ok((Fulfilled::Expired, Some(p.id)))
        }
        _ if OffsetDateTime::now_utc() - p.created_at > PAYPAL_ABANDONED => {
            donation::close(&st.pg, p.id, "expired")
                .await
                .map_err(|_| "internal")?;
            Ok((Fulfilled::Expired, Some(p.id)))
        }
        _ => Ok((Fulfilled::Pending, Some(p.id))),
    }
}

/// One verified PayPal event; `Err` = try again later (PayPal retries for three days).
async fn handle_paypal(
    st: &AppState,
    event: &Value,
) -> Result<(String, Option<Uuid>), &'static str> {
    let kind = event
        .get("event_type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let resource = event.get("resource").ok_or("event_invalid")?;
    // Dispute resources name their id `dispute_id`.
    let id = resource
        .get("id")
        .or_else(|| resource.get("dispute_id"))
        .and_then(Value::as_str)
        .ok_or("event_invalid")?;
    let client = paypal::Client::from(st).ok_or("provider_unavailable")?;
    match kind {
        "CHECKOUT.ORDER.APPROVED" => {
            let (r, p) = fulfill_paypal(st, id).await?;
            Ok((r.as_str().into(), p))
        }
        "PAYMENT.CAPTURE.COMPLETED" | "PAYMENT.CAPTURE.DENIED" | "PAYMENT.CAPTURE.PENDING" => {
            let capture = client.capture_details(st, id).await?;
            let Some(order) = capture.order_id() else {
                return Ok(("ignored".into(), None));
            };
            let (r, p) = fulfill_paypal(st, order).await?;
            Ok((r.as_str().into(), p))
        }
        "PAYMENT.CAPTURE.REFUNDED" | "PAYMENT.CAPTURE.REVERSED" => {
            let refund = client.refund(st, id).await?;
            let (Some(capture), Some(total)) = (refund.capture_id(), refund.total_refunded())
            else {
                return Ok(("ignored".into(), None));
            };
            let cur = total.currency_code.to_ascii_lowercase();
            let minor = paypal::to_minor(&total.value, &cur).ok_or("event_invalid")?;
            adjusted(st, "paypal", &capture, Some(minor), None).await
        }
        k if k.starts_with("CUSTOMER.DISPUTE.") => {
            let dispute = client.dispute(st, id).await?;
            let mut last = ("ignored".to_string(), None);
            for capture in dispute.captures() {
                last = adjusted(st, "paypal", &capture, None, Some(dispute.state())).await?;
            }
            Ok(last)
        }
        _ => Ok(("ignored".into(), None)),
    }
}

/// `POST /hooks/paypal`: PayPal's webhook. 400 when PayPal does not confirm the delivery, 404 while the module or
/// PayPal is off, 200 once handled, 503 when PayPal's API could not be asked (PayPal retries).
pub async fn paypal_hook(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(client) = paypal::Client::from(&st) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    if !features::effective(&st).await.is_ok_and(|f| f.donations) {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let Ok(raw) = std::str::from_utf8(&body) else {
        return (StatusCode::BAD_REQUEST, "event_invalid").into_response();
    };
    let Ok(event) = serde_json::from_str::<Value>(raw) else {
        return (StatusCode::BAD_REQUEST, "event_invalid").into_response();
    };
    match client.verify_webhook(&st, &headers, raw).await {
        Ok(true) => {}
        Ok(false) => {
            tracing::warn!("paypal webhook: not verified");
            return (StatusCode::BAD_REQUEST, "signature_invalid").into_response();
        }
        Err(code) => {
            tracing::warn!("paypal webhook: verification unavailable: {code}");
            return (StatusCode::SERVICE_UNAVAILABLE, "try again").into_response();
        }
    }
    let event_id = event.get("id").and_then(Value::as_str).unwrap_or_default();
    let kind = event
        .get("event_type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if event_id.is_empty()
        || donation::record_event(&st.pg, "paypal", event_id, kind)
            .await
            .is_err()
    {
        return (StatusCode::SERVICE_UNAVAILABLE, "unavailable").into_response();
    }
    match handle_paypal(&st, &event).await {
        Ok((result, payment)) => {
            let _ = donation::event_result(&st.pg, "paypal", event_id, payment, &result).await;
            super::donor_roles::nudge(&st);
            (StatusCode::OK, Json(json!({ "received": true }))).into_response()
        }
        Err(code) => {
            tracing::warn!(event = event_id, kind, "paypal webhook not handled: {code}");
            let _ = donation::event_result(&st.pg, "paypal", event_id, None, code).await;
            (StatusCode::SERVICE_UNAVAILABLE, "try again").into_response()
        }
    }
}

fn credited(r: Credited) -> Fulfilled {
    match r {
        Credited::Done { .. } => Fulfilled::Credited,
        Credited::Already => Fulfilled::Already,
        Credited::NotFound => Fulfilled::Ignored,
    }
}

/// Reads the BTCPay invoice and books the credits once it is `Settled` for exactly this payment. An invoice staff
/// marks `Invalid` after it was settled takes the credits back; marked settled again, they come back.
async fn fulfill_btcpay(
    st: &AppState,
    invoice_id: &str,
) -> Result<(Fulfilled, Option<Uuid>), &'static str> {
    let Some(p) = donation::by_external_id(&st.pg, "btcpay", invoice_id)
        .await
        .map_err(|_| "internal")?
    else {
        return Ok((Fulfilled::Ignored, None));
    };
    let client = btcpay::Client::from(st).ok_or("provider_unavailable")?;
    let inv = client.invoice(st, invoice_id).await?;
    let reference = p.id.to_string();
    let ours = inv.id == invoice_id
        && (inv.store_id.is_empty() || inv.store_id == client.store_id)
        && inv.order_id() == Some(reference.as_str())
        && inv.currency.eq_ignore_ascii_case(&p.currency)
        && money::to_minor(&inv.amount, &p.currency) == Some(p.amount);
    if !ours {
        tracing::warn!(payment = %p.id, invoice = invoice_id, "btcpay invoice does not match the payment");
        return Ok((Fulfilled::Ignored, Some(p.id)));
    }
    let fail = |e| {
        tracing::warn!("btcpay: {e}");
        "internal"
    };
    match inv.status.as_str() {
        "Settled" => {
            let r = donation::credit(&st.pg, p.id, Some(invoice_id))
                .await
                .map_err(fail)?;
            if p.dispute.as_deref() == Some("invalid") {
                adjusted(st, "btcpay", invoice_id, None, Some("won")).await?;
            }
            Ok((credited(r), Some(p.id)))
        }
        "Invalid" if p.state == "paid" => {
            adjusted(st, "btcpay", invoice_id, None, Some("invalid")).await?;
            Ok((Fulfilled::Reversed, Some(p.id)))
        }
        "Invalid" | "Expired" => {
            let state = if inv.status == "Invalid" {
                "failed"
            } else {
                "expired"
            };
            donation::close(&st.pg, p.id, state).await.map_err(fail)?;
            Ok((Fulfilled::Expired, Some(p.id)))
        }
        // `New`, or `Processing`: paid, waiting for confirmations.
        _ => Ok((Fulfilled::Pending, Some(p.id))),
    }
}

/// `POST /hooks/btcpay`: BTCPay's webhook. 400 for a bad signature, 404 while the module or BTCPay is off, 200 once
/// handled, 503 when the invoice could not be read (BTCPay redelivers).
pub async fn btcpay_hook(State(st): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let Some(client) = btcpay::Client::from(&st) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    if !features::effective(&st).await.is_ok_and(|f| f.donations) {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let sig = headers
        .get("btcpay-sig")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !btcpay::verify(sig, &body, &client.webhook_secret) {
        tracing::warn!("btcpay webhook: signature_invalid");
        return (StatusCode::BAD_REQUEST, "signature_invalid").into_response();
    }
    let Ok(event) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, "event_invalid").into_response();
    };
    let text = |k: &str| event.get(k).and_then(Value::as_str).unwrap_or_default();
    let (event_id, kind, invoice) = (text("deliveryId"), text("type"), text("invoiceId"));
    if event_id.is_empty()
        || donation::record_event(&st.pg, "btcpay", event_id, kind)
            .await
            .is_err()
    {
        return (StatusCode::SERVICE_UNAVAILABLE, "unavailable").into_response();
    }
    let handled = if kind.starts_with("Invoice") && !invoice.is_empty() {
        fulfill_btcpay(&st, invoice)
            .await
            .map(|(r, p)| (r.as_str().to_string(), p))
    } else {
        Ok(("ignored".to_string(), None))
    };
    match handled {
        Ok((result, payment)) => {
            let _ = donation::event_result(&st.pg, "btcpay", event_id, payment, &result).await;
            super::donor_roles::nudge(&st);
            (StatusCode::OK, Json(json!({ "received": true }))).into_response()
        }
        Err(code) => {
            tracing::warn!(event = event_id, kind, "btcpay webhook not handled: {code}");
            let _ = donation::event_result(&st.pg, "btcpay", event_id, None, code).await;
            (StatusCode::SERVICE_UNAVAILABLE, "try again").into_response()
        }
    }
}

/// Reads a NOWPayments payment and books the credits once it is `finished` for exactly this payment's price. The
/// payment belongs to one of ours through its invoice id or order id (both must agree when both are there).
async fn fulfill_nowpayments(
    st: &AppState,
    payment_id: &str,
) -> Result<(Fulfilled, Option<Uuid>), &'static str> {
    let client = nowpayments::Client::from(st).ok_or("provider_unavailable")?;
    let pay = client.payment(st, payment_id).await?;
    if nowpayments::id_of(pay.get("payment_id")).as_deref() != Some(payment_id) {
        return Ok((Fulfilled::Ignored, None));
    }
    let fail = |e| {
        tracing::warn!("nowpayments: {e}");
        "internal"
    };
    let invoice = nowpayments::id_of(pay.get("invoice_id"));
    let order = pay
        .get("order_id")
        .and_then(Value::as_str)
        .and_then(|o| Uuid::parse_str(o).ok());
    let mut found = None;
    if let Some(inv) = &invoice {
        found = donation::by_external_id(&st.pg, "nowpayments", inv)
            .await
            .map_err(fail)?;
    }
    if found.is_none()
        && let Some(o) = order
    {
        found = donation::get(&st.pg, o)
            .await
            .map_err(fail)?
            .filter(|p| p.provider == "nowpayments");
    }
    let Some(p) = found else {
        return Ok((Fulfilled::Ignored, None));
    };
    let currency = pay
        .get("price_currency")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let ours = order.is_none_or(|o| o == p.id)
        && invoice
            .as_deref()
            .is_none_or(|i| p.external_id.as_deref() == Some(i))
        && currency.eq_ignore_ascii_case(&p.currency)
        && pay
            .get("price_amount")
            .and_then(|v| money::json_minor(v, &p.currency))
            == Some(p.amount);
    if !ours {
        tracing::warn!(payment = %p.id, nowpayments = payment_id, "nowpayments payment does not match the payment");
        return Ok((Fulfilled::Ignored, Some(p.id)));
    }
    match pay
        .get("payment_status")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "finished" => {
            let r = donation::credit(&st.pg, p.id, Some(payment_id))
                .await
                .map_err(fail)?;
            Ok((credited(r), Some(p.id)))
        }
        // Found through the booked payment's id only: a second payment under the invoice refunded takes nothing.
        "refunded" if p.state == "paid" => {
            let (r, _) = adjusted(st, "nowpayments", payment_id, Some(p.amount), None).await?;
            let r = if r == "ignored" {
                Fulfilled::Ignored
            } else {
                Fulfilled::Reversed
            };
            Ok((r, Some(p.id)))
        }
        status @ ("failed" | "refunded" | "expired") => {
            let state = if status == "expired" {
                "expired"
            } else {
                "failed"
            };
            donation::close(&st.pg, p.id, state).await.map_err(fail)?;
            Ok((Fulfilled::Expired, Some(p.id)))
        }
        // `waiting`, `confirming`, `confirmed`, `sending`, `partially_paid`: remembered for the reconciler.
        _ => {
            donation::set_external_ref(&st.pg, p.id, payment_id)
                .await
                .map_err(fail)?;
            Ok((Fulfilled::Pending, Some(p.id)))
        }
    }
}

/// `POST /hooks/nowpayments`: NOWPayments' IPN. 400 for a bad signature, 404 while the module or NOWPayments is off,
/// 200 once handled, 503 when the payment could not be read (NOWPayments repeats failed callbacks).
pub async fn nowpayments_hook(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(client) = nowpayments::Client::from(&st) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    if !features::effective(&st).await.is_ok_and(|f| f.donations) {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }
    let Ok(event) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, "event_invalid").into_response();
    };
    let sig = headers
        .get("x-nowpayments-sig")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !nowpayments::verify(sig, &event, &client.ipn_secret) {
        tracing::warn!("nowpayments ipn: signature_invalid");
        return (StatusCode::BAD_REQUEST, "signature_invalid").into_response();
    }
    // Payouts and other callbacks have no payment id; nothing to do for them.
    let Some(payment_id) = nowpayments::id_of(event.get("payment_id")) else {
        return (StatusCode::OK, Json(json!({ "received": true }))).into_response();
    };
    let status = event
        .get("payment_status")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // NOWPayments has no event ids: one record per payment and status.
    let event_id = format!("{payment_id}:{status}");
    if donation::record_event(&st.pg, "nowpayments", &event_id, status)
        .await
        .is_err()
    {
        return (StatusCode::SERVICE_UNAVAILABLE, "unavailable").into_response();
    }
    match fulfill_nowpayments(&st, &payment_id).await {
        Ok((r, payment)) => {
            let _ =
                donation::event_result(&st.pg, "nowpayments", &event_id, payment, r.as_str()).await;
            super::donor_roles::nudge(&st);
            (StatusCode::OK, Json(json!({ "received": true }))).into_response()
        }
        Err(code) => {
            tracing::warn!(payment_id, status, "nowpayments ipn not handled: {code}");
            let _ = donation::event_result(&st.pg, "nowpayments", &event_id, None, code).await;
            (StatusCode::SERVICE_UNAVAILABLE, "try again").into_response()
        }
    }
}

/// Every 10 minutes while the module is on: asks the providers about payments still open (a lost webhook, a player
/// who closed the tab).
pub fn spawn_jobs(st: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(600));
        loop {
            tick.tick().await;
            run_once(&st).await;
        }
    });
}

pub(crate) async fn run_once(st: &AppState) {
    if !features::effective(st).await.is_ok_and(|f| f.donations) {
        return;
    }
    for provider in providers(st) {
        // As long as the provider can still finish a payment, plus a day.
        let days = if provider == "nowpayments" { 9 } else { 2 };
        let Ok(open) = donation::open(&st.pg, &provider, days, 100).await else {
            return;
        };
        for p in open {
            let Some(id) = p.external_id.as_deref() else {
                continue;
            };
            let done = match provider.as_str() {
                "paypal" => fulfill_paypal(st, id).await,
                "btcpay" => fulfill_btcpay(st, id).await,
                "nowpayments" => reconcile_nowpayments(st, &p).await,
                _ => fulfill(st, id).await,
            };
            if let Err(code) = done {
                tracing::warn!(payment = %p.id, "donation reconcile: {code}");
            }
        }
    }
    if super::donor_roles::Bot::from(st).is_some()
        && let Err(code) = super::donor_roles::sync(st, false).await
    {
        tracing::warn!("discord donor roles: {code}");
    }
}

/// Asks about the payment the buyer started under the invoice; gives up after NOWPayments' seven-day window.
async fn reconcile_nowpayments(
    st: &AppState,
    p: &Payment,
) -> Result<(Fulfilled, Option<Uuid>), &'static str> {
    let r = match p.external_ref.as_deref() {
        Some(r) => fulfill_nowpayments(st, r).await?,
        None => (Fulfilled::Pending, Some(p.id)),
    };
    if r.0 == Fulfilled::Pending && OffsetDateTime::now_utc() - p.created_at > NOWPAYMENTS_ABANDONED
    {
        donation::close(&st.pg, p.id, "expired")
            .await
            .map_err(|_| "internal")?;
        return Ok((Fulfilled::Expired, Some(p.id)));
    }
    Ok(r)
}

// ---------- staff ----------

#[derive(Serialize, ToSchema)]
pub struct ProviderStatus {
    /// `stripe`, `paypal`, `btcpay` or `nowpayments`.
    id: String,
    /// Credentials (and webhook secret or id) are set.
    configured: bool,
    /// Address to enter as the provider's webhook endpoint (NOWPayments: sent with every invoice, nothing to enter).
    webhook_url: String,
}

#[derive(Serialize, ToSchema)]
pub struct AdminDonationsView {
    settings: DonationSettings,
    providers: Vec<ProviderStatus>,
}

fn admin_view(st: &AppState, settings: DonationSettings) -> AdminDonationsView {
    let base = st.api.public_url().trim_end_matches('/');
    let on = providers(st);
    AdminDonationsView {
        settings,
        providers: [
            ("stripe", HOOK_PATH),
            ("paypal", PAYPAL_HOOK_PATH),
            ("btcpay", BTCPAY_HOOK_PATH),
            ("nowpayments", NOWPAYMENTS_HOOK_PATH),
        ]
        .into_iter()
        .map(|(id, path)| ProviderStatus {
            id: id.into(),
            configured: on.iter().any(|p| p == id),
            webhook_url: format!("{base}{path}"),
        })
        .collect(),
    }
}

/// Packages, notice and provider status (permission `donations.manage`).
#[utoipa::path(get, path = "/admin/donations", tag = "admin", operation_id = "admin_donations",
    responses((status = OK, body = AdminDonationsView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`donations.manage`)")))]
pub async fn admin_get(
    State(st): State<AppState>,
    s: Staff,
) -> ApiResult<Json<AdminDonationsView>> {
    s.need("donations.manage")?;
    let settings = settings(&st).await?;
    Ok(Json(admin_view(&st, settings)))
}

/// Saves packages and notice (permission `donations.manage`). Payments already started keep their price.
#[utoipa::path(put, path = "/admin/donations", tag = "admin", operation_id = "admin_donations_save",
    request_body = DonationSettings,
    responses((status = OK, body = AdminDonationsView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`donations.manage`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`currency_invalid`, `packages_invalid` (1–10), `package_id_invalid` (or twice), `price_invalid` (50–1 000 000 minor units), `amount_invalid` (credits 1–10 000 000), `icon_invalid`, `notice_invalid`, `donor_roles_invalid` (up to 5; role id digits, name 1–100, colour, total 1–100 000 000, ids and totals distinct)")))]
pub async fn admin_save(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(mut b): Json<DonationSettings>,
) -> ApiResult<Json<AdminDonationsView>> {
    s.need("donations.manage")?;
    b.notice = b.notice.trim().to_string();
    checked(&b).map_err(ApiError::bad)?;
    let value = serde_json::to_value(&b)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    midgard_store::site::set(&st.pg, KEY, &value, s.auth.account.id).await?;
    audit(&st, &s, "donations.saved", "donations", None, ip, json!(b)).await?;
    super::donor_roles::nudge(&st);
    Ok(Json(admin_view(&st, b)))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PaymentQuery {
    /// Only refunds, chargebacks and shortfalls.
    #[serde(default)]
    flagged: bool,
}

/// The last 200 finished payments of all accounts (permission `donations.manage`).
#[utoipa::path(get, path = "/admin/donations/payments", tag = "admin", operation_id = "admin_donation_payments",
    params(PaymentQuery),
    responses((status = OK, body = Vec<PaymentView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`donations.manage`)")))]
pub async fn admin_payments(
    State(st): State<AppState>,
    s: Staff,
    Query(q): Query<PaymentQuery>,
) -> ApiResult<Json<Vec<PaymentView>>> {
    s.need("donations.manage")?;
    Ok(Json(
        donation::recent(&st.pg, q.flagged, 200)
            .await?
            .into_iter()
            .map(|(p, name)| payment_view(p, Some(name)))
            .collect(),
    ))
}
