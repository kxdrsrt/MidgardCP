//! Vendor search (docs/05-features.md): what is for sale in the open vending shops and what buying stores want,
//! with item names from the realm's database. Read from the realm at most once a minute (cached), so visitors
//! cannot put load on the game database.

use std::collections::HashSet;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use midgard_rathena::market::{self, Side};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::game_accounts::realm;
use super::{ApiError, ApiResult, Problem};
use crate::app::AppState;
use crate::gamedata::game_data;

const TTL: Duration = Duration::from_secs(60);
const PAGE_DEFAULT: u32 = 50;
const PAGE_MAX: u32 = 100;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MarketQuery {
    /// `sell` (vending shops, default) or `buy` (buying stores).
    side: Option<String>,
    /// Item id, name or AegisName (part of it); up to 100 characters.
    q: Option<String>,
    offset: Option<u32>,
    /// 1–100 (default 50).
    limit: Option<u32>,
}

#[derive(Serialize, ToSchema)]
pub struct MarketCard {
    item_id: u32,
    name: String,
}

#[derive(Serialize, ToSchema)]
pub struct MarketListing {
    item_id: u32,
    name: String,
    slots: u8,
    refine: u32,
    cards: Vec<MarketCard>,
    /// Random options `[id, value]`.
    options: Vec<[i32; 2]>,
    amount: u32,
    /// Zeny per piece.
    price: u32,
    shop_title: String,
    owner: String,
    map: String,
    x: u16,
    y: u16,
    autotrade: bool,
}

#[derive(Serialize, ToSchema)]
pub struct MarketPage {
    side: String,
    total: u32,
    /// Open shops of this side (all items, before the search).
    shops: u32,
    computed_at: String,
    entries: Vec<MarketListing>,
}

/// Items in open shops: cheapest first for `sell`, best price first for `buy`. Refreshed every 60 s.
#[utoipa::path(operation_id = "market", get, path = "/realms/{realm}/market", tag = "public",
    params(("realm" = String, Path, description = "Realm id"), MarketQuery),
    responses((status = OK, body = MarketPage, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Unknown realm or turned off"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)"),
        (status = SERVICE_UNAVAILABLE, body = Problem, content_type = "application/problem+json", description = "Realm database not reachable")))]
pub async fn market(
    State(st): State<AppState>,
    Path(realm_id): Path<String>,
    Query(qs): Query<MarketQuery>,
) -> ApiResult<Json<MarketPage>> {
    if !st.api.config.public.market {
        return Err(ApiError::not_found());
    }
    let side = match qs.side.as_deref().unwrap_or("sell") {
        "sell" => Side::Sell,
        "buy" => Side::Buy,
        _ => return Err(ApiError::bad("side_invalid")),
    };
    let q = qs.q.as_deref().unwrap_or("").trim();
    if q.chars().count() > 100 {
        return Err(ApiError::bad("query_too_long"));
    }
    let (cfg, pools) = realm(&st, &realm_id)?;
    let read = pools.read.clone();
    let all = st
        .api
        .cache
        .get(&format!("market:{realm_id}"), TTL, || async move {
            market::listings(&read).await
        })
        .await
        .map_err(|e| {
            tracing::warn!(realm = %realm_id, "market query failed: {e}");
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "realm_unavailable")
        })?;
    let data = game_data(&st, cfg).await;
    // Matching item ids from the database search; without realm data only an exact id matches.
    let wanted: Option<HashSet<u32>> = (!q.is_empty()).then(|| match &data {
        Some(d) => d.search_items(q, None).iter().map(|i| i.id).collect(),
        None => q.parse().into_iter().collect(),
    });
    let item = |id: u32| data.as_ref().and_then(|d| d.items.get(id));
    let name = |id: u32| item(id).map_or_else(|| format!("Item {id}"), |i| i.name.clone());
    let side_rows: Vec<&market::Listing> = all.value.iter().filter(|l| l.side == side).collect();
    let shops = side_rows
        .iter()
        .map(|l| l.shop_id)
        .collect::<HashSet<_>>()
        .len() as u32;
    let mut hits: Vec<&market::Listing> = side_rows
        .into_iter()
        .filter(|l| wanted.as_ref().is_none_or(|w| w.contains(&l.item_id)))
        .collect();
    match side {
        Side::Sell => hits.sort_by_key(|l| (l.price, l.item_id)),
        Side::Buy => hits.sort_by_key(|l| (std::cmp::Reverse(l.price), l.item_id)),
    }
    let limit = qs.limit.unwrap_or(PAGE_DEFAULT).clamp(1, PAGE_MAX) as usize;
    let entries = hits
        .iter()
        .skip(qs.offset.unwrap_or(0) as usize)
        .take(limit)
        .map(|l| MarketListing {
            item_id: l.item_id,
            name: name(l.item_id),
            slots: item(l.item_id).map_or(0, |i| i.slots),
            refine: l.refine,
            cards: l
                .cards
                .iter()
                .map(|&c| MarketCard {
                    item_id: c,
                    name: name(c),
                })
                .collect(),
            options: l.options.iter().map(|&(i, v)| [i, v]).collect(),
            amount: l.amount,
            price: l.price,
            shop_title: l.title.clone(),
            owner: l.owner.clone(),
            map: l.map.clone(),
            x: l.x,
            y: l.y,
            autotrade: l.autotrade,
        })
        .collect();
    Ok(Json(MarketPage {
        side: if side == Side::Sell { "sell" } else { "buy" }.into(),
        total: hits.len() as u32,
        shops,
        computed_at: super::admin::rfc3339(all.at),
        entries,
    }))
}
