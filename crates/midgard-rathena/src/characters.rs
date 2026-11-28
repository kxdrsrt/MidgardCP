//! Characters of the game accounts a web account owns, and self-service fixes.
//!
//! Ownership: every query takes the caller's game account ids and filters on them in SQL, so a char id from the
//! request can never reach another account's character (docs/04-security.md §4).
//!
//! Writes only touch offline characters, in one statement with `online = 0` in its WHERE clause. That is safe
//! because the char server drops its cached copy when a character goes offline (`char_set_char_offline`) and
//! reads it fresh from SQL when it is selected again (`char_mmo_char_fromsql`, char.cpp).

use serde::Serialize;
use sqlx::{AssertSqlSafe, MySqlPool, Row};

#[derive(Debug, Clone, Serialize)]
pub struct CharSummary {
    pub char_id: u32,
    pub account_id: u32,
    pub slot: u32,
    pub name: String,
    pub class: u16,
    pub base_level: u32,
    pub job_level: u32,
    pub zeny: i64,
    pub guild: Option<String>,
    pub last_map: String,
    pub online: bool,
    /// Deletion requested (rAthena deletes after a delay).
    pub deleting: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub str: u32,
    pub agi: u32,
    pub vit: u32,
    pub int: u32,
    pub dex: u32,
    pub luk: u32,
    pub max_hp: i64,
    pub max_sp: i64,
    pub status_point: i64,
    pub skill_point: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct EquipItem {
    pub nameid: u32,
    /// `equip` bit mask (EQP_* in mmo.hpp).
    pub slots: u32,
    pub refine: u32,
    /// Card ids; empty for forged/brewed items and pet eggs, whose card fields hold a creator.
    pub cards: Vec<u32>,
    pub options: Vec<(i32, i32)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CharDetail {
    pub summary: CharSummary,
    pub stats: Stats,
    pub save_map: String,
    pub equipment: Vec<EquipItem>,
}

fn id_list(ids: &[u32]) -> String {
    ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

const SUMMARY_COLS: &str = "CAST(c.`char_id` AS SIGNED), CAST(c.`account_id` AS SIGNED), CAST(c.`char_num` AS SIGNED), \
     c.`name`, CAST(c.`class` AS SIGNED), CAST(c.`base_level` AS SIGNED), CAST(c.`job_level` AS SIGNED), \
     CAST(c.`zeny` AS SIGNED), g.`name`, c.`last_map`, CAST(c.`online` AS SIGNED), CAST(c.`delete_date` AS SIGNED)";

fn summary(r: &sqlx::mysql::MySqlRow) -> Result<CharSummary, sqlx::Error> {
    Ok(CharSummary {
        char_id: r.try_get::<i64, _>(0)? as u32,
        account_id: r.try_get::<i64, _>(1)? as u32,
        slot: r.try_get::<i64, _>(2)? as u32,
        name: r.try_get(3)?,
        class: r.try_get::<i64, _>(4)? as u16,
        base_level: r.try_get::<i64, _>(5)? as u32,
        job_level: r.try_get::<i64, _>(6)? as u32,
        zeny: r.try_get(7)?,
        guild: r.try_get(8)?,
        last_map: r.try_get(9)?,
        online: r.try_get::<i64, _>(10)? != 0,
        deleting: r.try_get::<i64, _>(11)? != 0,
    })
}

/// Characters of these game accounts, by account and slot.
pub async fn list(read: &MySqlPool, accounts: &[u32]) -> Result<Vec<CharSummary>, sqlx::Error> {
    if accounts.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT {SUMMARY_COLS} FROM `char` c LEFT JOIN `guild` g ON g.`guild_id` = c.`guild_id` AND c.`guild_id` > 0 \
         WHERE c.`account_id` IN ({}) ORDER BY c.`account_id`, c.`char_num`",
        id_list(accounts)
    )))
    .fetch_all(read)
    .await?;
    rows.iter().map(summary).collect()
}

/// One character if it belongs to one of `accounts`.
pub async fn detail(
    read: &MySqlPool,
    accounts: &[u32],
    char_id: u32,
) -> Result<Option<CharDetail>, sqlx::Error> {
    if accounts.is_empty() {
        return Ok(None);
    }
    let Some(r) = sqlx::query(AssertSqlSafe(format!(
        "SELECT {SUMMARY_COLS}, CAST(c.`str` AS SIGNED), CAST(c.`agi` AS SIGNED), CAST(c.`vit` AS SIGNED), \
                CAST(c.`int` AS SIGNED), CAST(c.`dex` AS SIGNED), CAST(c.`luk` AS SIGNED), CAST(c.`max_hp` AS SIGNED), \
                CAST(c.`max_sp` AS SIGNED), CAST(c.`status_point` AS SIGNED), CAST(c.`skill_point` AS SIGNED), c.`save_map` \
         FROM `char` c LEFT JOIN `guild` g ON g.`guild_id` = c.`guild_id` AND c.`guild_id` > 0 \
         WHERE c.`char_id` = ? AND c.`account_id` IN ({})",
        id_list(accounts)
    )))
    .bind(char_id)
    .fetch_optional(read)
    .await?
    else {
        return Ok(None);
    };
    let n = |i: usize| r.try_get::<i64, _>(i);
    let stats = Stats {
        str: n(12)? as u32,
        agi: n(13)? as u32,
        vit: n(14)? as u32,
        int: n(15)? as u32,
        dex: n(16)? as u32,
        luk: n(17)? as u32,
        max_hp: n(18)?,
        max_sp: n(19)?,
        status_point: n(20)?,
        skill_point: n(21)?,
    };
    let save_map: String = r.try_get(22)?;
    let equipment = equipment(read, char_id).await?;
    Ok(Some(CharDetail {
        summary: summary(&r)?,
        stats,
        save_map,
        equipment,
    }))
}

/// Card item ids and random options (`(option id, value)`) of one item row.
pub(crate) type CardsAndOptions = (Vec<u32>, Vec<(i32, i32)>);

/// `card0..3` as `CAST(… AS SIGNED)` from column `first`, followed by `option_id0, option_val0 … option_val4`.
/// Forged, brewed and pet-egg items keep their creator in the card fields, so they have no cards.
pub(crate) fn cards_and_options(
    row: &sqlx::mysql::MySqlRow,
    first: usize,
) -> Result<CardsAndOptions, sqlx::Error> {
    let cards: Vec<u32> = (first..first + 4)
        .map(|i| row.try_get::<i64, _>(i).map(|v| v as u32))
        .collect::<Result<_, _>>()?;
    // CARD0_CREATE 0x00FE, CARD0_FORGE 0x00FF, CARD0_PET 0x0100 (itemdb.hpp): card fields hold a creator.
    let cards = if (0x00FE..=0x0100).contains(&cards[0]) {
        Vec::new()
    } else {
        cards.into_iter().filter(|&c| c != 0).collect()
    };
    let mut options = Vec::new();
    for k in 0..5 {
        let id: i16 = row.try_get(first + 4 + 2 * k)?;
        let val: i16 = row.try_get(first + 5 + 2 * k)?;
        if id != 0 {
            options.push((i32::from(id), i32::from(val)));
        }
    }
    Ok((cards, options))
}

/// Equipped items of a character (no ownership check: callers decide who may see them).
pub async fn equipment(read: &MySqlPool, char_id: u32) -> Result<Vec<EquipItem>, sqlx::Error> {
    let items = sqlx::query(
        "SELECT CAST(`nameid` AS SIGNED), CAST(`equip` AS SIGNED), CAST(`refine` AS SIGNED), \
                CAST(`card0` AS SIGNED), CAST(`card1` AS SIGNED), CAST(`card2` AS SIGNED), CAST(`card3` AS SIGNED), \
                `option_id0`, `option_val0`, `option_id1`, `option_val1`, `option_id2`, `option_val2`, \
                `option_id3`, `option_val3`, `option_id4`, `option_val4` \
         FROM `inventory` WHERE `char_id` = ? AND `equip` <> 0 ORDER BY `equip`",
    )
    .bind(char_id)
    .fetch_all(read)
    .await?;
    let mut equipment = Vec::with_capacity(items.len());
    for it in &items {
        let (cards, options) = cards_and_options(it, 3)?;
        equipment.push(EquipItem {
            nameid: it.try_get::<i64, _>(0)? as u32,
            slots: it.try_get::<i64, _>(1)? as u32,
            refine: it.try_get::<i64, _>(2)? as u32,
            cards,
            options,
        });
    }
    Ok(equipment)
}

/// What a character looks like (the columns the client draws it from).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Look {
    pub class: u16,
    pub male: bool,
    pub hair: u16,
    pub hair_color: u16,
    pub clothes_color: u16,
    /// Alternative outfit.
    pub body: u16,
    /// View ids, as the map server sends them to clients.
    pub weapon: u16,
    pub shield: u16,
    pub head_top: u16,
    pub head_mid: u16,
    pub head_bottom: u16,
    pub robe: u16,
}

/// The look of a character; with `accounts`, only if one of them owns it (the profile route checks visibility
/// itself and passes `None`).
pub async fn look(
    read: &MySqlPool,
    accounts: Option<&[u32]>,
    char_id: u32,
) -> Result<Option<Look>, sqlx::Error> {
    let owner = match accounts {
        Some([]) => return Ok(None),
        Some(ids) => format!(" AND `account_id` IN ({})", id_list(ids)),
        None => String::new(),
    };
    let Some(r) = sqlx::query(AssertSqlSafe(format!(
        "SELECT CAST(`class` AS SIGNED), CAST(`sex` AS CHAR), CAST(`hair` AS SIGNED), CAST(`hair_color` AS SIGNED), \
                CAST(`clothes_color` AS SIGNED), CAST(`body` AS SIGNED), CAST(`weapon` AS SIGNED), \
                CAST(`shield` AS SIGNED), CAST(`head_top` AS SIGNED), CAST(`head_mid` AS SIGNED), \
                CAST(`head_bottom` AS SIGNED), CAST(`robe` AS SIGNED) \
         FROM `char` WHERE `char_id` = ?{owner}"
    )))
    .bind(char_id)
    .fetch_optional(read)
    .await?
    else {
        return Ok(None);
    };
    let n = |i: usize| -> Result<u16, sqlx::Error> {
        Ok(u16::try_from(r.try_get::<i64, _>(i)?).unwrap_or(0))
    };
    Ok(Some(Look {
        class: n(0)?,
        male: r.try_get::<String, _>(1)? != "F",
        hair: n(2)?,
        hair_color: n(3)?,
        clothes_color: n(4)?,
        body: n(5)?,
        weapon: n(6)?,
        shield: n(7)?,
        head_top: n(8)?,
        head_mid: n(9)?,
        head_bottom: n(10)?,
        robe: n(11)?,
    }))
}

/// A character by exact name (rAthena names are unique), with guild id and emblem version.
pub async fn by_name(
    read: &MySqlPool,
    name: &str,
) -> Result<Option<(CharSummary, u32, u32)>, sqlx::Error> {
    let Some(r) = sqlx::query(AssertSqlSafe(format!(
        "SELECT {SUMMARY_COLS}, CAST(c.`guild_id` AS SIGNED), CAST(IF(g.`emblem_len` > 0, g.`emblem_id`, 0) AS SIGNED) \
         FROM `char` c LEFT JOIN `guild` g ON g.`guild_id` = c.`guild_id` AND c.`guild_id` > 0 \
         WHERE c.`name` = ? AND c.`delete_date` = 0"
    )))
    .bind(name)
    .fetch_optional(read)
    .await?
    else {
        return Ok(None);
    };
    Ok(Some((
        summary(&r)?,
        r.try_get::<i64, _>(12)? as u32,
        r.try_get::<i64, _>(13)? as u32,
    )))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FixOutcome {
    Done,
    /// The character (or one of the two) is online; nothing changed.
    Online,
    NotFound,
    /// `save_map` is empty: moving there would leave the character on no map.
    NoSavePoint,
}

async fn classify(
    read: &MySqlPool,
    accounts: &[u32],
    char_id: u32,
) -> Result<FixOutcome, sqlx::Error> {
    let online: Option<i64> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT CAST(`online` AS SIGNED) FROM `char` WHERE `char_id` = ? AND `account_id` IN ({})",
        id_list(accounts)
    )))
    .bind(char_id)
    .fetch_optional(read)
    .await?;
    Ok(match online {
        None => FixOutcome::NotFound,
        Some(0) => FixOutcome::Done, // matched but nothing to change (already at the save point, …)
        Some(_) => FixOutcome::Online,
    })
}

/// `when`: extra SQL condition on the character row (a constant from this module).
async fn fix(
    write: &MySqlPool,
    accounts: &[u32],
    char_id: u32,
    set: &str,
    when: &str,
) -> Result<FixOutcome, sqlx::Error> {
    if accounts.is_empty() {
        return Ok(FixOutcome::NotFound);
    }
    let n = sqlx::query(AssertSqlSafe(format!(
        "UPDATE `char` SET {set} WHERE `char_id` = ? AND `account_id` IN ({}) AND `online` = 0 AND {when}",
        id_list(accounts)
    )))
    .bind(char_id)
    .execute(write)
    .await?
    .rows_affected();
    if n == 1 {
        Ok(FixOutcome::Done)
    } else {
        // MariaDB counts changed rows: 0 can also mean "already like that".
        classify(write, accounts, char_id).await
    }
}

/// Moves an offline character to its save point (the usual fix for a character stuck on a broken map).
pub async fn reset_position(
    write: &MySqlPool,
    accounts: &[u32],
    char_id: u32,
) -> Result<FixOutcome, sqlx::Error> {
    let out = fix(
        write,
        accounts,
        char_id,
        "`last_map` = `save_map`, `last_x` = `save_x`, `last_y` = `save_y`",
        "`save_map` <> ''",
    )
    .await?;
    // `Done` also covers "matched, nothing changed": tell that apart from "refused, no save point".
    if out == FixOutcome::Done {
        let save: Option<String> =
            sqlx::query_scalar("SELECT `save_map` FROM `char` WHERE `char_id` = ?")
                .bind(char_id)
                .fetch_optional(write)
                .await?;
        if save.as_deref() == Some("") {
            return Ok(FixOutcome::NoSavePoint);
        }
    }
    Ok(out)
}

/// Resets hair and clothes colour and the outfit (`body`): a palette the client lacks crashes it on login.
pub async fn reset_look(
    write: &MySqlPool,
    accounts: &[u32],
    char_id: u32,
) -> Result<FixOutcome, sqlx::Error> {
    fix(
        write,
        accounts,
        char_id,
        "`hair_color` = 0, `clothes_color` = 0, `body` = 0",
        "1",
    )
    .await
}

/// Swaps the slots of two offline characters of the same game account, both or neither (one statement; the
/// derived table makes MariaDB evaluate the offline check once before updating).
pub async fn swap_slots(
    write: &MySqlPool,
    accounts: &[u32],
    a: u32,
    b: u32,
) -> Result<FixOutcome, sqlx::Error> {
    if accounts.is_empty() || a == b {
        return Ok(FixOutcome::NotFound);
    }
    let list = id_list(accounts);
    let pair: Vec<(i64, i64, i64)> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT CAST(`account_id` AS SIGNED), CAST(`char_num` AS SIGNED), CAST(`online` AS SIGNED) FROM `char` \
         WHERE `char_id` IN (?, ?) AND `account_id` IN ({list})"
    )))
    .bind(a)
    .bind(b)
    .fetch_all(write)
    .await?;
    if pair.len() != 2 || pair[0].0 != pair[1].0 {
        return Ok(FixOutcome::NotFound);
    }
    let n = sqlx::query(AssertSqlSafe(format!(
        "UPDATE `char` c JOIN (SELECT \
             MAX(CASE WHEN `char_id` = ? THEN `char_num` END) AS na, \
             MAX(CASE WHEN `char_id` = ? THEN `char_num` END) AS nb, \
             SUM(`online` <> 0) AS busy, COUNT(DISTINCT `account_id`) AS accs, COUNT(*) AS cnt \
           FROM `char` WHERE `char_id` IN (?, ?) AND `account_id` IN ({list})) t \
         SET c.`char_num` = IF(c.`char_id` = ?, t.nb, t.na) \
         WHERE c.`char_id` IN (?, ?) AND t.busy = 0 AND t.accs = 1 AND t.cnt = 2"
    )))
    .bind(a)
    .bind(b)
    .bind(a)
    .bind(b)
    .bind(a)
    .bind(a)
    .bind(b)
    .execute(write)
    .await?
    .rows_affected();
    Ok(match n {
        2 => FixOutcome::Done,
        _ if pair.iter().any(|p| p.2 != 0) => FixOutcome::Online,
        _ => FixOutcome::NotFound,
    })
}
