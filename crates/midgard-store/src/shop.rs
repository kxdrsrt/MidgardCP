//! Shop (migration 0022): products are item bundles priced in one web currency. A purchase runs under a lock on the
//! account: the per-account limit, the ledger debit, the order and the inbox entries commit together or not at all.
//! A refund takes the order's inbox entries back only while none of them has left the inbox.

use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use sqlx::{PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::StoreError;
use crate::ledger::{self, Posted, Posting};
use crate::reward::{self, Reward};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stack {
    pub nameid: u32,
    pub amount: u32,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Product {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub category: String,
    pub items: Json<Vec<Stack>>,
    pub currency: String,
    pub price: i64,
    pub per_account: Option<i32>,
    pub available_from: Option<OffsetDateTime>,
    pub available_until: Option<OffsetDateTime>,
    pub active: bool,
    pub sort: i32,
}

impl Product {
    /// Active and inside its time window.
    pub fn on_sale(&self, now: OffsetDateTime) -> bool {
        self.active
            && self.available_from.is_none_or(|t| t <= now)
            && self.available_until.is_none_or(|t| now < t)
    }
}

/// Everything staff can set on a product.
#[derive(Debug, Clone)]
pub struct ProductInput {
    pub name: String,
    pub description: String,
    pub category: String,
    pub items: Vec<Stack>,
    pub currency: String,
    pub price: i64,
    pub per_account: Option<i32>,
    pub available_from: Option<OffsetDateTime>,
    pub available_until: Option<OffsetDateTime>,
    pub active: bool,
    pub sort: i32,
}

const PRODUCT_COLUMNS: &str = "id, name, description, category, items, currency, price, per_account, \
     available_from, available_until, active, sort";

/// All products (shop order: `sort`, then name).
pub async fn products(pool: &PgPool) -> Result<Vec<Product>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {PRODUCT_COLUMNS} FROM shop_product ORDER BY sort, name, id"
    )))
    .fetch_all(pool)
    .await?)
}

pub async fn product(pool: &PgPool, id: Uuid) -> Result<Option<Product>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {PRODUCT_COLUMNS} FROM shop_product WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await?)
}

pub async fn create_product(pool: &PgPool, p: &ProductInput) -> Result<Uuid, StoreError> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO shop_product (id, name, description, category, items, currency, price, per_account, \
         available_from, available_until, active, sort) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(id)
    .bind(&p.name)
    .bind(&p.description)
    .bind(&p.category)
    .bind(Json(&p.items))
    .bind(&p.currency)
    .bind(p.price)
    .bind(p.per_account)
    .bind(p.available_from)
    .bind(p.available_until)
    .bind(p.active)
    .bind(p.sort)
    .execute(pool)
    .await?;
    Ok(id)
}

/// `false` if there is no such product. Orders keep what was bought then; a change only affects new purchases.
pub async fn update_product(pool: &PgPool, id: Uuid, p: &ProductInput) -> Result<bool, StoreError> {
    let n = sqlx::query(
        "UPDATE shop_product SET name = $2, description = $3, category = $4, items = $5, currency = $6, price = $7, \
         per_account = $8, available_from = $9, available_until = $10, active = $11, sort = $12, updated_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(&p.name)
    .bind(&p.description)
    .bind(&p.category)
    .bind(Json(&p.items))
    .bind(&p.currency)
    .bind(p.price)
    .bind(p.per_account)
    .bind(p.available_from)
    .bind(p.available_until)
    .bind(p.active)
    .bind(p.sort)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deleted {
    Done,
    NotFound,
    /// Someone bought it: orders point to it, so it can only be switched off.
    HasOrders,
}

pub async fn delete_product(pool: &PgPool, id: Uuid) -> Result<Deleted, StoreError> {
    let bought: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM shop_order WHERE product_id = $1)")
            .bind(id)
            .fetch_one(pool)
            .await?;
    if bought {
        return Ok(Deleted::HasOrders);
    }
    let n = sqlx::query("DELETE FROM shop_product WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await;
    match n {
        Ok(r) if r.rows_affected() == 1 => Ok(Deleted::Done),
        Ok(_) => Ok(Deleted::NotFound),
        // An order came in between.
        Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => Ok(Deleted::HasOrders),
        Err(e) => Err(e.into()),
    }
}

/// Purchases per product (not refunded).
pub async fn sold(pool: &PgPool) -> Result<Vec<(Uuid, i64)>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT product_id, COUNT(*) FROM shop_order WHERE refunded_at IS NULL GROUP BY product_id",
    )
    .fetch_all(pool)
    .await?)
}

/// The account's purchases per product (not refunded), for the per-account limits.
pub async fn bought(pool: &PgPool, account_id: Uuid) -> Result<Vec<(Uuid, i64)>, StoreError> {
    Ok(sqlx::query_as(
        "SELECT product_id, COUNT(*) FROM shop_order WHERE account_id = $1 AND refunded_at IS NULL \
         GROUP BY product_id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bought {
    Done {
        order_id: Uuid,
        balance: i64,
    },
    /// The same `client_key` was used before: that order, nothing new.
    Again {
        order_id: Uuid,
    },
    /// No such product, switched off, outside its window, or `allowed` said no.
    NotOnSale,
    Limit,
    Insufficient {
        balance: i64,
    },
}

/// Buys one product. `allowed` sees the product under the lock (policy checks such as "cosmetics only").
pub async fn buy(
    pool: &PgPool,
    account_id: Uuid,
    product_id: Uuid,
    client_key: Uuid,
    allowed: impl FnOnce(&Product) -> bool,
) -> Result<Bought, StoreError> {
    let mut tx = pool.begin().await?;
    // One purchase per account at a time: the limit count and the debit see each other's results.
    sqlx::query("SELECT 1 FROM account WHERE id = $1 FOR UPDATE")
        .bind(account_id)
        .execute(&mut *tx)
        .await?;
    let earlier: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM shop_order WHERE account_id = $1 AND client_key = $2")
            .bind(account_id)
            .bind(client_key)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(order_id) = earlier {
        return Ok(Bought::Again { order_id });
    }
    let p: Option<Product> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {PRODUCT_COLUMNS} FROM shop_product WHERE id = $1 FOR SHARE"
    )))
    .bind(product_id)
    .fetch_optional(&mut *tx)
    .await?;
    let now = OffsetDateTime::now_utc();
    let Some(p) = p.filter(|p| p.on_sale(now) && !p.items.is_empty() && allowed(p)) else {
        return Ok(Bought::NotOnSale);
    };
    if let Some(limit) = p.per_account {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM shop_order WHERE account_id = $1 AND product_id = $2 AND refunded_at IS NULL",
        )
        .bind(account_id)
        .bind(product_id)
        .fetch_one(&mut *tx)
        .await?;
        if n >= i64::from(limit) {
            return Ok(Bought::Limit);
        }
    }
    let order_id = Uuid::now_v7();
    let order_ref = order_id.to_string();
    let idem = format!("shop:{order_id}");
    let (ledger_id, balance) = match ledger::post_in(
        &mut tx,
        &Posting {
            account_id,
            currency: &p.currency,
            amount: -p.price,
            reason: "shop",
            ref_type: Some("shop_order"),
            ref_id: Some(&order_ref),
            idem_key: Some(&idem),
            created_by: None,
        },
    )
    .await?
    {
        Posted::Booked { id, balance } => (id, balance),
        Posted::Insufficient { balance } => return Ok(Bought::Insufficient { balance }),
        Posted::Duplicate => return Err(StoreError::Invariant("shop order id reused")),
    };
    sqlx::query(
        "INSERT INTO shop_order (id, account_id, product_id, client_key, name, items, currency, price, ledger_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(order_id)
    .bind(account_id)
    .bind(product_id)
    .bind(client_key)
    .bind(&p.name)
    .bind(&p.items)
    .bind(&p.currency)
    .bind(p.price)
    .bind(ledger_id)
    .execute(&mut *tx)
    .await?;
    for s in p.items.iter() {
        let item = Reward::Item {
            nameid: s.nameid,
            amount: s.amount,
        };
        reward::pay_in(&mut tx, account_id, "shop", &order_ref, &item, None).await?;
    }
    tx.commit().await?;
    Ok(Bought::Done { order_id, balance })
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OrderRow {
    pub id: Uuid,
    pub account_id: Uuid,
    pub display_name: String,
    pub product_id: Uuid,
    pub name: String,
    pub items: Json<Vec<Stack>>,
    pub currency: String,
    pub price: i64,
    pub created_at: OffsetDateTime,
    pub refunded_at: Option<OffsetDateTime>,
    pub refund_reason: Option<String>,
    /// States of the order's inbox entries.
    pub states: Vec<String>,
}

const ORDER_SELECT: &str = "SELECT o.id, o.account_id, a.display_name, o.product_id, o.name, o.items, o.currency, \
     o.price, o.created_at, o.refunded_at, o.refund_reason, \
     COALESCE((SELECT array_agg(e.state ORDER BY e.created_at, e.id) FROM escrow_item e \
               WHERE e.source = 'shop' AND e.source_ref = o.id::text), '{}') AS states \
     FROM shop_order o JOIN account a ON a.id = o.account_id";

/// The account's orders, newest first.
pub async fn orders_of(
    pool: &PgPool,
    account_id: Uuid,
    limit: i64,
) -> Result<Vec<OrderRow>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{ORDER_SELECT} WHERE o.account_id = $1 ORDER BY o.created_at DESC, o.id DESC LIMIT $2"
    )))
    .bind(account_id)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// Recent orders of every account (staff), optionally of one product.
pub async fn recent_orders(
    pool: &PgPool,
    product_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<OrderRow>, StoreError> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{ORDER_SELECT} WHERE ($1::uuid IS NULL OR o.product_id = $1) ORDER BY o.created_at DESC, o.id DESC LIMIT $2"
    )))
    .bind(product_id)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refunded {
    Done {
        account_id: Uuid,
        balance: i64,
    },
    NotFound,
    AlreadyRefunded,
    /// At least one stack left the inbox (sent, in game or received): nothing changed.
    Delivered,
}

/// Takes the order's inbox entries back and books the price back – only while every entry is still waiting.
pub async fn refund(
    pool: &PgPool,
    order_id: Uuid,
    staff_id: Uuid,
    reason: &str,
) -> Result<Refunded, StoreError> {
    let mut tx = pool.begin().await?;
    let row: Option<(Uuid, String, i64, Option<OffsetDateTime>)> = sqlx::query_as(
        "SELECT account_id, currency, price, refunded_at FROM shop_order WHERE id = $1 FOR UPDATE",
    )
    .bind(order_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((account_id, currency, price, refunded_at)) = row else {
        return Ok(Refunded::NotFound);
    };
    if refunded_at.is_some() {
        return Ok(Refunded::AlreadyRefunded);
    }
    if !revoke_all(&mut tx, order_id, reason).await? {
        return Ok(Refunded::Delivered);
    }
    let order_ref = order_id.to_string();
    let idem = format!("shop-refund:{order_id}");
    let (ledger_id, balance) = match ledger::post_in(
        &mut tx,
        &Posting {
            account_id,
            currency: &currency,
            amount: price,
            reason: "refund",
            ref_type: Some("shop_order"),
            ref_id: Some(&order_ref),
            idem_key: Some(&idem),
            created_by: Some(staff_id),
        },
    )
    .await?
    {
        Posted::Booked { id, balance } => (id, balance),
        // Under the order's lock with `refunded_at` unset, the refund key cannot have been booked.
        Posted::Duplicate | Posted::Insufficient { .. } => {
            return Err(StoreError::Invariant("shop refund booked twice"));
        }
    };
    sqlx::query(
        "UPDATE shop_order SET refunded_at = now(), refund_ledger_id = $2, refunded_by = $3, refund_reason = $4 \
         WHERE id = $1",
    )
    .bind(order_id)
    .bind(ledger_id)
    .bind(staff_id)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Refunded::Done {
        account_id,
        balance,
    })
}

/// `pending → revoked` for every stack of the order; `false` (and nothing changed once the caller rolls back) if any
/// of them was not waiting. The update locks the rows, so a delivery starting in between either won before (not
/// pending) or waits and then finds them revoked.
async fn revoke_all(
    tx: &mut Transaction<'_, Postgres>,
    order_id: Uuid,
    reason: &str,
) -> Result<bool, StoreError> {
    let order_ref = order_id.to_string();
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM escrow_item WHERE source = 'shop' AND source_ref = $1",
    )
    .bind(&order_ref)
    .fetch_one(&mut **tx)
    .await?;
    let revoked = sqlx::query(
        "UPDATE escrow_item SET state = 'revoked', note = $2, updated_at = now() \
         WHERE source = 'shop' AND source_ref = $1 AND state = 'pending'",
    )
    .bind(&order_ref)
    .bind(reason)
    .execute(&mut **tx)
    .await?
    .rows_affected();
    Ok(i64::try_from(revoked).is_ok_and(|n| n == total))
}
