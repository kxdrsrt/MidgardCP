//! Open shops: vending (players sell) and buying stores (players buy).
//!
//! rAthena writes **every** open shop to `vendings`/`buyingstores` (not only autotrade ones), updates the amounts on
//! each sale and empties the tables when the map server starts (`vending.cpp`, `buyingstore.cpp`), so they mirror
//! what players see in town.

use sqlx::{MySqlPool, Row};

use crate::characters::cards_and_options;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// A vending shop: the owner sells.
    Sell,
    /// A buying store: the owner buys.
    Buy,
}

#[derive(Debug, Clone)]
pub struct Listing {
    pub side: Side,
    pub shop_id: u32,
    pub title: String,
    /// Character name of the shop owner.
    pub owner: String,
    pub map: String,
    pub x: u16,
    pub y: u16,
    pub autotrade: bool,
    pub item_id: u32,
    pub refine: u32,
    pub cards: Vec<u32>,
    pub options: Vec<(i32, i32)>,
    pub amount: u32,
    /// Zeny per piece.
    pub price: u32,
}

/// Every item in every open shop of the realm.
pub async fn listings(read: &MySqlPool) -> Result<Vec<Listing>, sqlx::Error> {
    let sell = sqlx::query(
        "SELECT CAST(v.`id` AS SIGNED), v.`title`, c.`name`, v.`map`, CAST(v.`x` AS SIGNED), CAST(v.`y` AS SIGNED), \
                CAST(v.`autotrade` AS SIGNED), CAST(ci.`nameid` AS SIGNED), CAST(ci.`refine` AS SIGNED), \
                CAST(vi.`amount` AS SIGNED), CAST(vi.`price` AS SIGNED), \
                CAST(ci.`card0` AS SIGNED), CAST(ci.`card1` AS SIGNED), CAST(ci.`card2` AS SIGNED), CAST(ci.`card3` AS SIGNED), \
                ci.`option_id0`, ci.`option_val0`, ci.`option_id1`, ci.`option_val1`, ci.`option_id2`, ci.`option_val2`, \
                ci.`option_id3`, ci.`option_val3`, ci.`option_id4`, ci.`option_val4` \
         FROM `vendings` v \
         JOIN `vending_items` vi ON vi.`vending_id` = v.`id` \
         JOIN `cart_inventory` ci ON ci.`id` = vi.`cartinventory_id` \
         JOIN `char` c ON c.`char_id` = v.`char_id` \
         WHERE vi.`amount` > 0",
    )
    .fetch_all(read)
    .await?;
    let buy = sqlx::query(
        "SELECT CAST(b.`id` AS SIGNED), b.`title`, c.`name`, b.`map`, CAST(b.`x` AS SIGNED), CAST(b.`y` AS SIGNED), \
                CAST(b.`autotrade` AS SIGNED), CAST(bi.`item_id` AS SIGNED), CAST(bi.`amount` AS SIGNED), CAST(bi.`price` AS SIGNED) \
         FROM `buyingstores` b \
         JOIN `buyingstore_items` bi ON bi.`buyingstore_id` = b.`id` \
         JOIN `char` c ON c.`char_id` = b.`char_id` \
         WHERE bi.`amount` > 0",
    )
    .fetch_all(read)
    .await?;
    let mut out = Vec::with_capacity(sell.len() + buy.len());
    let num = |r: &sqlx::mysql::MySqlRow, i: usize| r.try_get::<i64, _>(i);
    for r in &sell {
        let (cards, options) = cards_and_options(r, 11)?;
        out.push(Listing {
            side: Side::Sell,
            shop_id: num(r, 0)? as u32,
            title: r.try_get(1)?,
            owner: r.try_get(2)?,
            map: r.try_get(3)?,
            x: num(r, 4)? as u16,
            y: num(r, 5)? as u16,
            autotrade: num(r, 6)? != 0,
            item_id: num(r, 7)? as u32,
            refine: num(r, 8)? as u32,
            amount: num(r, 9)? as u32,
            price: num(r, 10)? as u32,
            cards,
            options,
        });
    }
    for r in &buy {
        out.push(Listing {
            side: Side::Buy,
            shop_id: num(r, 0)? as u32,
            title: r.try_get(1)?,
            owner: r.try_get(2)?,
            map: r.try_get(3)?,
            x: num(r, 4)? as u16,
            y: num(r, 5)? as u16,
            autotrade: num(r, 6)? != 0,
            item_id: num(r, 7)? as u32,
            refine: 0,
            amount: num(r, 8)? as u32,
            price: num(r, 9)? as u32,
            cards: Vec::new(),
            options: Vec::new(),
        });
    }
    Ok(out)
}
