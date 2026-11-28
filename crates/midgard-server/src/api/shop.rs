//! Shop (module `shop`, docs/05-features.md): products are item bundles priced in a web currency; a purchase debits
//! the ledger and puts the items into the web inbox (`midgard_store::shop`). The policy `cosmetic` (default) only
//! allows items worn in costume slots – checked when staff save a product and again at every purchase, in every realm
//! that knows the item. Staff need `shop.manage`.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use midgard_rathena::characters::Look;
use midgard_rathena::delivery::ItemSpec;
use midgard_store::shop::{
    self, Bought, Deleted, OrderRow, Product, ProductInput, Refunded, Stack,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::admin::{Staff, audit};
use super::attendance::{CURRENCIES, items_deliverable};
use super::features;
use super::{ApiError, ApiResult, Authed, ClientIp, Problem};
use crate::app::AppState;

const ERR: &str = "application/problem+json";
const KEY: &str = "shop";
const MAX_STACKS: usize = 10;
const MAX_PRICE: i64 = 100_000_000;
const MAX_LIMIT: i32 = 1000;
pub const POLICIES: &[&str] = &["cosmetic", "any"];

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap_or_default()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ShopSettings {
    /// `cosmetic`: only items whose equip slots are all costume slots (no stats from the shop); `any`: every item.
    policy: String,
}

impl Default for ShopSettings {
    fn default() -> Self {
        Self {
            policy: "cosmetic".into(),
        }
    }
}

async fn settings(st: &AppState) -> ApiResult<ShopSettings> {
    Ok(midgard_store::site::get(&st.pg, KEY)
        .await?
        .and_then(|v| serde_json::from_value::<ShopSettings>(v).ok())
        .filter(|s| POLICIES.contains(&s.policy.as_str()))
        .unwrap_or_default())
}

/// Equip slots all costume slots (`Costume_Head_Top`, `Costume_Garment`, …).
fn cosmetic(item: &midgard_yaml::Item) -> bool {
    let mut on = item
        .locations
        .iter()
        .flatten()
        .filter(|(_, on)| **on)
        .map(|(k, _)| k)
        .peekable();
    on.peek().is_some() && on.all(|k| k.starts_with("Costume_"))
}

/// Under `cosmetic`: every stack must be a costume in every enabled realm that knows it, and at least one realm must.
async fn policy_allows(st: &AppState, policy: &str, items: &[Stack]) -> Result<(), &'static str> {
    if policy != "cosmetic" {
        return Ok(());
    }
    let mut data = Vec::new();
    for cfg in st.api.config.realms.iter().filter(|r| r.enabled) {
        if let Some(d) = crate::gamedata::game_data(st, cfg).await {
            data.push(d);
        }
    }
    for s in items {
        let mut known = false;
        for d in &data {
            if let Some(item) = d.items.get(s.nameid) {
                known = true;
                if !cosmetic(item) {
                    return Err("item_not_cosmetic");
                }
            }
        }
        if !known {
            return Err("item_not_cosmetic");
        }
    }
    Ok(())
}

// ---------- try-on ----------

/// Slots an item takes on the character as the client draws it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Covers {
    top: bool,
    mid: bool,
    low: bool,
    garment: bool,
}

/// The sprite (view id) an item shows and the slots it takes, the way the map server sets them (`pc_equipitem`): an
/// upper-slot item shows on top and empties the middle and lower slots it also covers; a middle one empties the
/// lower slot it covers. Costume slots work the same. `None` for anything not drawn on the character.
fn wear(item: &midgard_yaml::Item) -> Option<(u16, Covers)> {
    let view = item
        .view
        .and_then(|v| u16::try_from(v).ok())
        .filter(|v| *v > 0)?;
    let on = |a: &str| {
        item.locations.as_ref().is_some_and(|l| {
            [a.to_string(), format!("Costume_{a}")]
                .iter()
                .any(|k| l.get(k).copied().unwrap_or(false))
        })
    };
    let c = Covers {
        top: on("Head_Top"),
        mid: on("Head_Mid"),
        low: on("Head_Low"),
        garment: on("Garment"),
    };
    (c != Covers::default()).then_some((view, c))
}

/// Puts the stacks' headgear and garments on a look, later stacks over earlier ones. `false` if none of the items
/// changes the picture.
pub fn dress(look: &mut Look, items: &midgard_yaml::ItemDb, stacks: &[Stack]) -> bool {
    let mut changed = false;
    for (view, c) in stacks.iter().filter_map(|s| wear(items.get(s.nameid)?)) {
        if c.top {
            look.head_top = view;
            if c.mid {
                look.head_mid = 0;
            }
            if c.low {
                look.head_bottom = 0;
            }
        } else if c.mid {
            look.head_mid = view;
            if c.low {
                look.head_bottom = 0;
            }
        } else if c.low {
            look.head_bottom = view;
        }
        if c.garment {
            look.robe = view;
        }
        changed = true;
    }
    changed
}

/// The slots (`top`, `mid`, `low`, `garment`) the stacks take; two outfits that share one replace each other.
fn slots(items: &midgard_yaml::ItemDb, stacks: &[Stack]) -> Vec<String> {
    let mut all = Covers::default();
    for (_, c) in stacks.iter().filter_map(|s| wear(items.get(s.nameid)?)) {
        all.top |= c.top;
        all.mid |= c.mid;
        all.low |= c.low;
        all.garment |= c.garment;
    }
    [
        ("top", all.top),
        ("mid", all.mid),
        ("low", all.low),
        ("garment", all.garment),
    ]
    .into_iter()
    .filter(|(_, on)| *on)
    .map(|(s, _)| s.to_string())
    .collect()
}

/// A Novice as the client draws new characters.
fn novice(male: bool) -> Look {
    Look {
        class: 0,
        male,
        hair: 1,
        hair_color: 0,
        clothes_color: 0,
        body: 0,
        weapon: 0,
        shield: 0,
        head_top: 0,
        head_mid: 0,
        head_bottom: 0,
        robe: 0,
    }
}

/// The first enabled realm's game data (product pages are not tied to a realm).
async fn first_data(st: &AppState) -> Option<std::sync::Arc<midgard_yaml::catalog::GameData>> {
    let cfg = st.api.config.realms.iter().find(|r| r.enabled)?;
    crate::gamedata::game_data(st, cfg).await
}

/// Most products worn at once.
const OUTFIT_MAX: usize = 8;

/// The products of an outfit (comma separated ids, in wearing order), each on sale and allowed by the policy; their
/// stacks in that order. 404 for anything else.
async fn outfit(st: &AppState, ids: &str) -> ApiResult<Vec<Stack>> {
    let mut seen: Vec<Uuid> = Vec::new();
    for part in ids.split(',').filter(|p| !p.is_empty()) {
        let id = Uuid::parse_str(part).map_err(|_| ApiError::not_found())?;
        if !seen.contains(&id) {
            seen.push(id);
        }
    }
    if seen.is_empty() || seen.len() > OUTFIT_MAX {
        return Err(ApiError::bad("outfit_invalid"));
    }
    let policy = settings(st).await?.policy;
    let now = OffsetDateTime::now_utc();
    let mut stacks = Vec::new();
    for id in seen {
        let p = shop::product(&st.pg, id)
            .await?
            .ok_or_else(ApiError::not_found)?;
        if !p.on_sale(now) || policy_allows(st, &policy, &p.items).await.is_err() {
            return Err(ApiError::not_found());
        }
        stacks.extend(p.items.0);
    }
    Ok(stacks)
}

async fn try_on(
    st: &AppState,
    mut look: Look,
    items: &midgard_yaml::ItemDb,
    stacks: &[Stack],
    pose: crate::preview::Pose,
) -> ApiResult<Vec<u8>> {
    if st.api.config.preview.zrenderer_url.is_none() {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "preview_off"));
    }
    if !dress(&mut look, items, stacks) {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "nothing_to_show"));
    }
    crate::preview::picture(st, &look, pose)
        .await
        .map_err(super::characters::preview_error)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TryOnQuery {
    /// Product ids, comma separated (1–8), in wearing order: a later one covers an earlier one on a shared slot.
    products: String,
    /// `f` or `m` (default).
    gender: Option<String>,
    /// Direction 0–7 like the game: 0 faces the viewer, 2 west, 4 back, 6 east (default 0).
    dir: Option<u8>,
    /// `stand` (default), `walk` (animated PNG) or `sit`.
    pose: Option<String>,
}

const TRY_ON_ERRORS: &str =
    "Module off, a product not on sale, `preview_off`, `nothing_to_show` (no headgear or garment)";

/// An outfit of products on a Novice, as the game draws it (needs `preview.zrenderer_url`).
#[utoipa::path(get, path = "/shop/preview", tag = "shop", operation_id = "shop_try_on",
    params(TryOnQuery),
    responses((status = OK, content_type = "image/png", body = Vec<u8>, description = "PNG, 150×180"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = TRY_ON_ERRORS),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`outfit_invalid` (no products or more than 8), `pose_invalid`"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "`preview_unavailable` (renderer)")))]
pub async fn try_on_novice(
    State(st): State<AppState>,
    Query(q): Query<TryOnQuery>,
) -> ApiResult<axum::response::Response> {
    features::need(&st, |f| f.shop).await?;
    let pose = super::characters::pose(q.dir, q.pose.as_deref())?;
    let stacks = outfit(&st, &q.products).await?;
    let data = first_data(&st).await.ok_or_else(ApiError::not_found)?;
    let look = novice(q.gender.as_deref() != Some("f"));
    let png = try_on(&st, look, &data.items, &stacks, pose).await?;
    Ok(super::characters::png_response(png, true))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MyTryOnQuery {
    /// Product ids, comma separated (1–8), in wearing order.
    products: String,
    realm: String,
    /// One of the account's characters in `realm`.
    char: u32,
    /// Direction 0–7 (as for `/shop/preview`).
    dir: Option<u8>,
    /// `stand` (default), `walk` or `sit`.
    pose: Option<String>,
}

/// An outfit of products on one of the signed-in account's characters (needs `preview.zrenderer_url`).
#[utoipa::path(get, path = "/me/shop/preview", tag = "shop", operation_id = "shop_try_on_mine",
    params(MyTryOnQuery),
    responses((status = OK, content_type = "image/png", body = Vec<u8>, description = "PNG, 150×180"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Not your character, or as for `/shop/preview`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`outfit_invalid`, `pose_invalid`"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = ERR, description = "Realm database or `preview_unavailable` (renderer)")))]
pub async fn try_on_mine(
    State(st): State<AppState>,
    auth: Authed,
    Query(q): Query<MyTryOnQuery>,
) -> ApiResult<axum::response::Response> {
    features::need(&st, |f| f.shop).await?;
    let pose = super::characters::pose(q.dir, q.pose.as_deref())?;
    let stacks = outfit(&st, &q.products).await?;
    let (cfg, pools) = super::game_accounts::realm(&st, &q.realm)?;
    let owned = super::characters::owned(&st, &auth, &q.realm).await?;
    let ids: Vec<u32> = owned.iter().map(|o| o.0).collect();
    let look = midgard_rathena::characters::look(&pools.read, Some(&ids), q.char)
        .await
        .map_err(|e| super::characters::unavailable(&q.realm, e))?
        .ok_or_else(ApiError::not_found)?;
    let data = crate::gamedata::game_data(&st, cfg)
        .await
        .ok_or_else(ApiError::not_found)?;
    let png = try_on(&st, look, &data.items, &stacks, pose).await?;
    Ok(super::characters::png_response(png, false))
}

// ---------- views ----------

#[derive(Serialize, ToSchema)]
pub struct StackView {
    nameid: u32,
    amount: u32,
    /// From the first realm's item database.
    name: Option<String>,
}

async fn stacks(st: &AppState, items: &[Stack]) -> Vec<StackView> {
    let mut out = Vec::with_capacity(items.len());
    for s in items {
        out.push(StackView {
            nameid: s.nameid,
            amount: s.amount,
            name: super::inbox::item_name(st, s.nameid).await,
        });
    }
    out
}

#[derive(Serialize, ToSchema)]
pub struct ProductView {
    id: String,
    name: String,
    description: String,
    category: String,
    items: Vec<StackView>,
    currency: String,
    price: i64,
    /// Purchases per account; `null` = no limit.
    per_account: Option<i32>,
    available_until: Option<String>,
    /// Has a headgear or garment to try on (`/shop/preview`).
    wearable: bool,
    /// Slots it takes on the character: `top`, `mid`, `low`, `garment`. Products sharing a slot replace each other.
    slots: Vec<String>,
}

async fn product_view(st: &AppState, p: &Product) -> ProductView {
    let slots = match first_data(st).await {
        Some(d) => slots(&d.items, &p.items),
        None => Vec::new(),
    };
    ProductView {
        wearable: !slots.is_empty(),
        slots,
        id: p.id.to_string(),
        name: p.name.clone(),
        description: p.description.clone(),
        category: p.category.clone(),
        items: stacks(st, &p.items).await,
        currency: p.currency.clone(),
        price: p.price,
        per_account: p.per_account,
        available_until: p.available_until.map(rfc3339),
    }
}

#[derive(Serialize, ToSchema)]
pub struct ShopView {
    /// `cosmetic` or `any`.
    policy: String,
    /// On sale now and allowed by the policy.
    products: Vec<ProductView>,
}

/// What is for sale. Shown to visitors too; buying needs an account.
#[utoipa::path(get, path = "/shop", tag = "shop", operation_id = "shop",
    responses((status = OK, body = ShopView, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off")))]
pub async fn list(State(st): State<AppState>) -> ApiResult<Json<ShopView>> {
    features::need(&st, |f| f.shop).await?;
    let s = settings(&st).await?;
    let now = OffsetDateTime::now_utc();
    let mut products = Vec::new();
    for p in shop::products(&st.pg).await? {
        if p.on_sale(now) && policy_allows(&st, &s.policy, &p.items).await.is_ok() {
            products.push(product_view(&st, &p).await);
        }
    }
    Ok(Json(ShopView {
        policy: s.policy,
        products,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct OrderView {
    id: String,
    product_id: String,
    name: String,
    items: Vec<StackView>,
    currency: String,
    price: i64,
    created_at: String,
    refunded_at: Option<String>,
    refund_reason: Option<String>,
    /// Inbox states of the stacks (`pending`, `delivering`, `in_game`, `received`, `needs_review`, `revoked`, …).
    states: Vec<String>,
    /// Not refunded and every stack still waiting in the inbox.
    refundable: bool,
    /// Staff views only.
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

async fn order_view(st: &AppState, o: OrderRow, staff: bool) -> OrderView {
    OrderView {
        id: o.id.to_string(),
        product_id: o.product_id.to_string(),
        items: stacks(st, &o.items).await,
        name: o.name,
        currency: o.currency,
        price: o.price,
        created_at: rfc3339(o.created_at),
        refunded_at: o.refunded_at.map(rfc3339),
        refund_reason: o.refund_reason,
        refundable: o.refunded_at.is_none()
            && !o.states.is_empty()
            && o.states.iter().all(|s| s == "pending"),
        states: o.states,
        account_id: staff.then(|| o.account_id.to_string()),
        display_name: staff.then_some(o.display_name),
    }
}

#[derive(Serialize, ToSchema)]
pub struct Balance {
    currency: String,
    balance: i64,
}

#[derive(Serialize, ToSchema)]
pub struct BoughtCount {
    product_id: String,
    count: i64,
}

#[derive(Serialize, ToSchema)]
pub struct MyShopView {
    balances: Vec<Balance>,
    /// Purchases per product (not refunded), for the limits.
    bought: Vec<BoughtCount>,
    /// The last 50 orders, newest first.
    orders: Vec<OrderView>,
}

/// The signed-in account's balances, purchase counts and orders.
#[utoipa::path(get, path = "/me/shop", tag = "shop", operation_id = "my_shop",
    responses((status = OK, body = MyShopView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off")))]
pub async fn mine(State(st): State<AppState>, auth: Authed) -> ApiResult<Json<MyShopView>> {
    features::need(&st, |f| f.shop).await?;
    let id = auth.account.id;
    let mut orders = Vec::new();
    for o in shop::orders_of(&st.pg, id, 50).await? {
        orders.push(order_view(&st, o, false).await);
    }
    Ok(Json(MyShopView {
        balances: midgard_store::ledger::balances(&st.pg, id)
            .await?
            .into_iter()
            .map(|(currency, balance)| Balance { currency, balance })
            .collect(),
        bought: shop::bought(&st.pg, id)
            .await?
            .into_iter()
            .map(|(p, count)| BoughtCount {
                product_id: p.to_string(),
                count,
            })
            .collect(),
        orders,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct BuyBody {
    product_id: String,
    /// A new random UUID per click; sending the same one again returns the first order instead of buying twice.
    key: String,
}

#[derive(Serialize, ToSchema)]
pub struct BuyView {
    order_id: String,
    /// Balance of the product's currency afterwards (`null` when `again`).
    balance: Option<i64>,
    /// The key was used before: this is that order, nothing was bought now.
    again: bool,
}

/// Buys one product: the price is debited and the items wait in the web inbox.
#[utoipa::path(post, path = "/me/shop/buy", tag = "shop", operation_id = "shop_buy",
    request_body = BuyBody,
    responses((status = OK, body = BuyView, description = "Bought (or the same key before)"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "`email_not_verified`"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Module off"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`product_not_on_sale`, `purchase_limit`, `insufficient_funds`"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`key_invalid`")))]
pub async fn buy(
    State(st): State<AppState>,
    auth: Authed,
    Json(b): Json<BuyBody>,
) -> ApiResult<Json<BuyView>> {
    features::need(&st, |f| f.shop).await?;
    if !auth.account.email_verified {
        return Err(ApiError::forbidden("email_not_verified"));
    }
    let key = Uuid::parse_str(&b.key).map_err(|_| ApiError::bad("key_invalid"))?;
    let Ok(product_id) = Uuid::parse_str(&b.product_id) else {
        return Err(ApiError::conflict("product_not_on_sale"));
    };
    let policy = settings(&st).await?.policy;
    // The policy is checked on the product as read now; the purchase only goes through for exactly these items.
    let checked = match shop::product(&st.pg, product_id).await? {
        Some(p) if policy_allows(&st, &policy, &p.items).await.is_ok() => Some(p.items.0),
        _ => None,
    };
    let bought = shop::buy(&st.pg, auth.account.id, product_id, key, |p| {
        checked.as_deref() == Some(p.items.as_slice())
    })
    .await?;
    match bought {
        Bought::Done { order_id, balance } => Ok(Json(BuyView {
            order_id: order_id.to_string(),
            balance: Some(balance),
            again: false,
        })),
        Bought::Again { order_id } => Ok(Json(BuyView {
            order_id: order_id.to_string(),
            balance: None,
            again: true,
        })),
        Bought::NotOnSale => Err(ApiError::conflict("product_not_on_sale")),
        Bought::Limit => Err(ApiError::conflict("purchase_limit")),
        Bought::Insufficient { .. } => Err(ApiError::conflict("insufficient_funds")),
    }
}

// ---------- staff ----------

fn parse_id(id: &str) -> ApiResult<Uuid> {
    Uuid::parse_str(id).map_err(|_| ApiError::not_found())
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct StackBody {
    nameid: u32,
    /// 1–30 000; 1 for items that do not stack (equipment).
    amount: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ProductBody {
    /// 1–80 characters.
    name: String,
    /// Up to 2000 characters, plain text.
    #[serde(default)]
    description: String,
    /// Up to 40 characters, groups products in the shop.
    #[serde(default)]
    category: String,
    /// 1–10 stacks.
    items: Vec<StackBody>,
    /// `event_points`, `vote_points` or `credits`.
    currency: String,
    /// 1–100 000 000.
    price: i64,
    /// 1–1000 purchases per account; `null` = no limit.
    #[serde(default)]
    per_account: Option<i32>,
    /// RFC 3339; `null` = from now.
    #[serde(default)]
    available_from: Option<String>,
    /// RFC 3339; `null` = open-ended.
    #[serde(default)]
    available_until: Option<String>,
    #[serde(default = "yes")]
    active: bool,
    /// Lower first.
    #[serde(default)]
    sort: i32,
}

fn yes() -> bool {
    true
}

const SAVE_ERRORS: &str = "`product_name_invalid`, `product_text_invalid` (description over 2000 or category over 40 characters), `product_items_invalid` (1–10 stacks), `amount_invalid`, `currency_unknown`, `price_invalid`, `limit_invalid`, `product_times_invalid`, `no_item_delivery`, `item_unknown`, `item_not_stackable`, `item_not_cosmetic` (policy `cosmetic`)";

async fn checked(st: &AppState, b: &ProductBody) -> ApiResult<ProductInput> {
    let name = b.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(ApiError::bad("product_name_invalid"));
    }
    let description = b.description.trim();
    let category = b.category.trim();
    if description.chars().count() > 2000 || category.chars().count() > 40 {
        return Err(ApiError::bad("product_text_invalid"));
    }
    if b.items.is_empty() || b.items.len() > MAX_STACKS {
        return Err(ApiError::bad("product_items_invalid"));
    }
    if !CURRENCIES.contains(&b.currency.as_str()) {
        return Err(ApiError::bad("currency_unknown"));
    }
    if !(1..=MAX_PRICE).contains(&b.price) {
        return Err(ApiError::bad("price_invalid"));
    }
    if b.per_account.is_some_and(|n| !(1..=MAX_LIMIT).contains(&n)) {
        return Err(ApiError::bad("limit_invalid"));
    }
    let time = |v: &Option<String>| -> ApiResult<Option<OffsetDateTime>> {
        v.as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| {
                OffsetDateTime::parse(s.trim(), &Rfc3339)
                    .map_err(|_| ApiError::bad("product_times_invalid"))
            })
            .transpose()
    };
    let (from, until) = (time(&b.available_from)?, time(&b.available_until)?);
    if let (Some(f), Some(u)) = (from, until)
        && f >= u
    {
        return Err(ApiError::bad("product_times_invalid"));
    }
    if !items_deliverable(st) {
        return Err(ApiError::bad("no_item_delivery"));
    }
    let mut items = Vec::with_capacity(b.items.len());
    for s in &b.items {
        if !(1..=30_000).contains(&s.amount) {
            return Err(ApiError::bad("amount_invalid"));
        }
        super::inbox::item_valid_somewhere(st, &ItemSpec::simple(s.nameid, s.amount))
            .await
            .map_err(ApiError::bad)?;
        items.push(Stack {
            nameid: s.nameid,
            amount: s.amount,
        });
    }
    policy_allows(st, &settings(st).await?.policy, &items)
        .await
        .map_err(ApiError::bad)?;
    Ok(ProductInput {
        name: name.into(),
        description: description.into(),
        category: category.into(),
        items,
        currency: b.currency.clone(),
        price: b.price,
        per_account: b.per_account,
        available_from: from,
        available_until: until,
        active: b.active,
        sort: b.sort,
    })
}

#[derive(Serialize, ToSchema)]
pub struct AdminProductView {
    id: String,
    #[serde(flatten)]
    body: ProductBody,
    /// Item names, same order as `items`.
    names: Vec<Option<String>>,
    /// Purchases (not refunded).
    sold: i64,
    /// Buyable now: active, inside its window, allowed by the policy.
    on_sale: bool,
    /// The policy refuses it (e.g. switched to `cosmetic` later): hidden from the shop.
    blocked: bool,
}

#[derive(Serialize, ToSchema)]
pub struct AdminShopView {
    settings: ShopSettings,
    currencies: Vec<String>,
    /// Some realm delivers items (`delivery` = `rodex` or `claim`); without one nothing can be sold.
    items_deliverable: bool,
    products: Vec<AdminProductView>,
}

async fn admin_view(st: &AppState) -> ApiResult<AdminShopView> {
    let s = settings(st).await?;
    let sold: HashMap<Uuid, i64> = shop::sold(&st.pg).await?.into_iter().collect();
    let now = OffsetDateTime::now_utc();
    let mut products = Vec::new();
    for p in shop::products(&st.pg).await? {
        let blocked = policy_allows(st, &s.policy, &p.items).await.is_err();
        let mut names = Vec::with_capacity(p.items.len());
        for i in p.items.iter() {
            names.push(super::inbox::item_name(st, i.nameid).await);
        }
        products.push(AdminProductView {
            id: p.id.to_string(),
            sold: sold.get(&p.id).copied().unwrap_or(0),
            on_sale: p.on_sale(now) && !blocked,
            blocked,
            names,
            body: ProductBody {
                name: p.name,
                description: p.description,
                category: p.category,
                items: p
                    .items
                    .iter()
                    .map(|s| StackBody {
                        nameid: s.nameid,
                        amount: s.amount,
                    })
                    .collect(),
                currency: p.currency,
                price: p.price,
                per_account: p.per_account,
                available_from: p.available_from.map(rfc3339),
                available_until: p.available_until.map(rfc3339),
                active: p.active,
                sort: p.sort,
            },
        });
    }
    Ok(AdminShopView {
        settings: s,
        currencies: CURRENCIES.iter().map(|c| (*c).to_string()).collect(),
        items_deliverable: items_deliverable(st),
        products,
    })
}

/// Products, policy and sales (permission `shop.manage`).
#[utoipa::path(get, path = "/admin/shop", tag = "admin", operation_id = "admin_shop",
    responses((status = OK, body = AdminShopView, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`shop.manage`)")))]
pub async fn admin_get(State(st): State<AppState>, s: Staff) -> ApiResult<Json<AdminShopView>> {
    s.need("shop.manage")?;
    Ok(Json(admin_view(&st).await?))
}

/// Sets the policy (permission `shop.manage`). Products the new policy refuses are hidden, not deleted.
#[utoipa::path(put, path = "/admin/shop/settings", tag = "admin", operation_id = "admin_shop_settings",
    request_body = ShopSettings,
    responses((status = OK, body = AdminShopView, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`shop.manage`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`policy_unknown`")))]
pub async fn admin_settings(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(b): Json<ShopSettings>,
) -> ApiResult<Json<AdminShopView>> {
    s.need("shop.manage")?;
    if !POLICIES.contains(&b.policy.as_str()) {
        return Err(ApiError::bad("policy_unknown"));
    }
    let value = serde_json::to_value(&b)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal"))?;
    midgard_store::site::set(&st.pg, KEY, &value, s.auth.account.id).await?;
    audit(&st, &s, "shop.settings_saved", "shop", None, ip, json!(b)).await?;
    Ok(Json(admin_view(&st).await?))
}

#[derive(Serialize, ToSchema)]
pub struct ProductCreated {
    id: String,
}

/// Adds a product (permission `shop.manage`).
#[utoipa::path(post, path = "/admin/shop/products", tag = "admin", operation_id = "shop_product_create",
    request_body = ProductBody,
    responses((status = CREATED, body = ProductCreated, description = "Created"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`shop.manage`)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = SAVE_ERRORS)))]
pub async fn create(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Json(b): Json<ProductBody>,
) -> ApiResult<(StatusCode, Json<ProductCreated>)> {
    s.need("shop.manage")?;
    let p = checked(&st, &b).await?;
    let id = shop::create_product(&st.pg, &p).await?;
    audit(
        &st,
        &s,
        "shop.product_created",
        &id.to_string(),
        None,
        ip,
        json!(b),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(ProductCreated { id: id.to_string() }),
    ))
}

/// Changes a product (permission `shop.manage`); orders keep what was bought.
#[utoipa::path(put, path = "/admin/shop/products/{id}", tag = "admin", operation_id = "shop_product_update",
    params(("id" = String, Path, description = "Product id")), request_body = ProductBody,
    responses((status = NO_CONTENT, description = "Saved"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`shop.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown product"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = SAVE_ERRORS)))]
pub async fn update(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<String>,
    Json(b): Json<ProductBody>,
) -> ApiResult<StatusCode> {
    s.need("shop.manage")?;
    let id = parse_id(&id)?;
    let p = checked(&st, &b).await?;
    if !shop::update_product(&st.pg, id, &p).await? {
        return Err(ApiError::not_found());
    }
    audit(
        &st,
        &s,
        "shop.product_updated",
        &id.to_string(),
        None,
        ip,
        json!(b),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes a product nobody bought (permission `shop.manage`); bought ones can only be switched off.
#[utoipa::path(delete, path = "/admin/shop/products/{id}", tag = "admin", operation_id = "shop_product_delete",
    params(("id" = String, Path, description = "Product id")),
    responses((status = NO_CONTENT, description = "Deleted"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`shop.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown product"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`product_has_orders`")))]
pub async fn delete(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    s.need("shop.manage")?;
    let id = parse_id(&id)?;
    match shop::delete_product(&st.pg, id).await? {
        Deleted::Done => {
            audit(
                &st,
                &s,
                "shop.product_deleted",
                &id.to_string(),
                None,
                ip,
                json!({}),
            )
            .await?;
            Ok(StatusCode::NO_CONTENT)
        }
        Deleted::NotFound => Err(ApiError::not_found()),
        Deleted::HasOrders => Err(ApiError::conflict("product_has_orders")),
    }
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OrderQuery {
    /// Only orders of this product (id).
    product: Option<String>,
}

/// The last 200 orders of all accounts (permission `shop.manage`).
#[utoipa::path(get, path = "/admin/shop/orders", tag = "admin", operation_id = "admin_shop_orders",
    params(OrderQuery),
    responses((status = OK, body = Vec<OrderView>, description = "Success"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`shop.manage`)")))]
pub async fn admin_orders(
    State(st): State<AppState>,
    s: Staff,
    Query(q): Query<OrderQuery>,
) -> ApiResult<Json<Vec<OrderView>>> {
    s.need("shop.manage")?;
    let product = q.product.as_deref().map(parse_id).transpose()?;
    let mut out = Vec::new();
    for o in shop::recent_orders(&st.pg, product, 200).await? {
        out.push(order_view(&st, o, true).await);
    }
    Ok(Json(out))
}

#[derive(Deserialize, ToSchema)]
pub struct RefundBody {
    /// 3–500 characters; the player sees it on the inbox entries.
    reason: String,
}

#[derive(Serialize, ToSchema)]
pub struct RefundView {
    /// The account's balance of the order's currency afterwards.
    balance: i64,
}

/// Refunds an order while all its items still wait in the inbox (permission `shop.manage`): the items are taken
/// back and the price is booked back.
#[utoipa::path(post, path = "/admin/shop/orders/{id}/refund", tag = "admin", operation_id = "shop_order_refund",
    params(("id" = String, Path, description = "Order id")), request_body = RefundBody,
    responses((status = OK, body = RefundView, description = "Refunded"),
        (status = UNAUTHORIZED, body = Problem, content_type = ERR, description = "Not signed in"),
        (status = FORBIDDEN, body = Problem, content_type = ERR, description = "Missing permission (`shop.manage`)"),
        (status = NOT_FOUND, body = Problem, content_type = ERR, description = "Unknown order"),
        (status = CONFLICT, body = Problem, content_type = ERR, description = "`already_refunded`, `order_delivered` (an item left the inbox)"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = ERR, description = "`reason_invalid`")))]
pub async fn refund(
    State(st): State<AppState>,
    ip: ClientIp,
    s: Staff,
    Path(id): Path<String>,
    Json(b): Json<RefundBody>,
) -> ApiResult<Json<RefundView>> {
    s.need("shop.manage")?;
    let id = parse_id(&id)?;
    let reason = b.reason.trim();
    if !(3..=500).contains(&reason.chars().count()) {
        return Err(ApiError::bad("reason_invalid"));
    }
    match shop::refund(&st.pg, id, s.auth.account.id, reason).await? {
        Refunded::Done {
            account_id,
            balance,
        } => {
            audit(
                &st,
                &s,
                "shop.order_refunded",
                &account_id.to_string(),
                None,
                ip,
                json!({ "order": id, "reason": reason }),
            )
            .await?;
            Ok(Json(RefundView { balance }))
        }
        Refunded::NotFound => Err(ApiError::not_found()),
        Refunded::AlreadyRefunded => Err(ApiError::conflict("already_refunded")),
        Refunded::Delivered => Err(ApiError::conflict("order_delivered")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(locations: serde_json::Value) -> midgard_yaml::Item {
        serde_json::from_value(json!({"Id": 1, "Type": "Armor", "Locations": locations})).unwrap()
    }

    #[test]
    fn try_on_follows_the_map_servers_slot_rules() {
        let mut db = midgard_yaml::Db::default();
        for (id, view, locs) in [
            (
                1,
                137,
                json!({"Costume_Head_Top": true, "Costume_Head_Low": true}),
            ),
            (2, 12, json!({"Costume_Head_Mid": true})),
            (3, 40, json!({"Costume_Head_Low": true})),
            (4, 5, json!({"Costume_Garment": true})),
            (5, 0, json!({"Costume_Head_Top": true})),
            (6, 99, json!({"Head_Mid": true, "Head_Low": true})),
        ] {
            db.entries.insert(id, json!({"Id": id, "AegisName": format!("I{id}"), "Type": "Armor", "View": view, "Locations": locs}));
        }
        let items = midgard_yaml::ItemDb::from_db(db).unwrap();
        let stack = |nameid| Stack { nameid, amount: 1 };
        let mut look = novice(true);
        look.head_bottom = 7;
        assert!(dress(&mut look, &items, &[stack(1)]));
        assert_eq!(
            (look.head_top, look.head_mid, look.head_bottom),
            (137, 0, 0),
            "top+low shows on top only"
        );
        let mut look = novice(true);
        look.head_bottom = 7;
        assert!(dress(&mut look, &items, &[stack(6)]));
        assert_eq!((look.head_mid, look.head_bottom), (99, 0));
        let mut look = novice(false);
        assert!(dress(&mut look, &items, &[stack(2), stack(3), stack(4)]));
        assert_eq!((look.head_mid, look.head_bottom, look.robe), (12, 40, 5));
        assert_eq!(slots(&items, &[stack(1)]), ["top", "low"]);
        assert_eq!(slots(&items, &[stack(2), stack(4)]), ["mid", "garment"]);
        assert!(slots(&items, &[stack(5)]).is_empty());
        assert!(
            !dress(&mut novice(true), &items, &[stack(5), stack(99)]),
            "no view, unknown item: nothing to show"
        );
    }

    #[test]
    fn only_costume_slots_count_as_cosmetic() {
        assert!(cosmetic(&item(json!({"Costume_Head_Top": true}))));
        assert!(cosmetic(&item(
            json!({"Costume_Head_Mid": true, "Costume_Head_Low": true, "Head_Top": false})
        )));
        assert!(!cosmetic(&item(
            json!({"Costume_Head_Top": true, "Head_Top": true})
        )));
        assert!(!cosmetic(&item(json!({"Armor": true}))));
        assert!(!cosmetic(&item(json!({}))));
        let potion: midgard_yaml::Item =
            serde_json::from_value(json!({"Id": 501, "Type": "Healing"})).unwrap();
        assert!(!cosmetic(&potion));
    }
}
