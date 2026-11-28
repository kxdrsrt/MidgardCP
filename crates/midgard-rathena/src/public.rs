//! Read-only queries for the public pages: online count, who is online, rankings, castle owners.
//! GM accounts (`login.group_id >= gm_min`) never appear and are not counted. Autotrade = a vending or buying
//! store with `autotrade = 1` (the character stays `online = 1` while nobody plays it).
//! All numbers are cast to signed 64 bit in SQL so the column widths of a server version do not matter.

use serde::Serialize;
use sqlx::{AssertSqlSafe, MySqlPool, Row};

const AUTOTRADE: &str = "(EXISTS (SELECT 1 FROM `vendings` v WHERE v.`char_id` = c.`char_id` AND v.`autotrade` = 1) \
     OR EXISTS (SELECT 1 FROM `buyingstores` b WHERE b.`char_id` = c.`char_id` AND b.`autotrade` = 1))";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct OnlineCount {
    pub players: u32,
    pub autotraders: u32,
}

pub async fn online_count(read: &MySqlPool, gm_min: i32) -> Result<OnlineCount, sqlx::Error> {
    let row = sqlx::query(AssertSqlSafe(format!(
        "SELECT CAST(COUNT(*) AS SIGNED), CAST(COALESCE(SUM({AUTOTRADE}), 0) AS SIGNED) \
         FROM `char` c JOIN `login` l ON l.`account_id` = c.`account_id` \
         WHERE c.`online` = 1 AND l.`group_id` < ?"
    )))
    .bind(gm_min)
    .fetch_one(read)
    .await?;
    let total: i64 = row.try_get(0)?;
    let at: i64 = row.try_get(1)?;
    Ok(OnlineCount {
        players: (total - at).max(0) as u32,
        autotraders: at.max(0) as u32,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct OnlineChar {
    pub name: String,
    pub class: u16,
    pub base_level: u32,
    pub job_level: u32,
    pub guild: Option<String>,
    pub autotrade: bool,
}

/// Everybody online (at most `limit`), highest base level first.
pub async fn who_is_online(
    read: &MySqlPool,
    gm_min: i32,
    limit: u32,
) -> Result<Vec<OnlineChar>, sqlx::Error> {
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT c.`name`, CAST(c.`class` AS SIGNED), CAST(c.`base_level` AS SIGNED), CAST(c.`job_level` AS SIGNED), \
                g.`name`, CAST({AUTOTRADE} AS SIGNED) \
         FROM `char` c JOIN `login` l ON l.`account_id` = c.`account_id` \
         LEFT JOIN `guild` g ON g.`guild_id` = c.`guild_id` AND c.`guild_id` > 0 \
         WHERE c.`online` = 1 AND l.`group_id` < ? \
         ORDER BY c.`base_level` DESC, c.`name` LIMIT ?"
    )))
    .bind(gm_min)
    .bind(limit)
    .fetch_all(read)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(OnlineChar {
                name: r.try_get(0)?,
                class: r.try_get::<i64, _>(1)? as u16,
                base_level: r.try_get::<i64, _>(2)? as u32,
                job_level: r.try_get::<i64, _>(3)? as u32,
                guild: r.try_get(4)?,
                autotrade: r.try_get::<i64, _>(5)? != 0,
            })
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharRanking<'a> {
    Base,
    Job,
    Zeny,
    /// Permanent character variables (`char_reg_num`, index 0).
    Pvp {
        kills: &'a str,
        deaths: &'a str,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct RankedChar {
    pub rank: u32,
    pub char_id: u32,
    pub name: String,
    pub class: u16,
    pub base_level: u32,
    pub job_level: u32,
    pub guild: Option<String>,
    /// Zeny, PvP kills or MVP kills; levels for base/job.
    pub value: i64,
    /// PvP deaths.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deaths: Option<i64>,
}

// rAthena matches variable names without regard to case and stores the spelling it saw first in any script
// (`add_str` in script.cpp), but `char_reg_num.key` is a binary column: compare case-insensitively.
const KEY_K: &str = "CONVERT(k.`key` USING utf8mb4) COLLATE utf8mb4_general_ci";
const KEY_D: &str = "CONVERT(d.`key` USING utf8mb4) COLLATE utf8mb4_general_ci";

fn class_filter(classes: &[u16]) -> String {
    if classes.is_empty() {
        String::new()
    } else {
        let list: Vec<String> = classes.iter().map(u16::to_string).collect();
        format!(" AND c.`class` IN ({})", list.join(","))
    }
}

const CHAR_COLS: &str = "CAST(c.`char_id` AS SIGNED), c.`name`, CAST(c.`class` AS SIGNED), \
     CAST(c.`base_level` AS SIGNED), CAST(c.`job_level` AS SIGNED), g.`name`";
const CHAR_FROM: &str = "FROM `char` c JOIN `login` l ON l.`account_id` = c.`account_id` \
     LEFT JOIN `guild` g ON g.`guild_id` = c.`guild_id` AND c.`guild_id` > 0";

fn ranked(
    rows: Vec<sqlx::mysql::MySqlRow>,
    with_deaths: bool,
) -> Result<Vec<RankedChar>, sqlx::Error> {
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            Ok(RankedChar {
                rank: i as u32 + 1,
                char_id: r.try_get::<i64, _>(0)? as u32,
                name: r.try_get(1)?,
                class: r.try_get::<i64, _>(2)? as u16,
                base_level: r.try_get::<i64, _>(3)? as u32,
                job_level: r.try_get::<i64, _>(4)? as u32,
                guild: r.try_get(5)?,
                value: r.try_get(6)?,
                deaths: if with_deaths {
                    Some(r.try_get(7)?)
                } else {
                    None
                },
            })
        })
        .collect()
}

/// Top `limit` characters; `classes` limits the ranking to these class ids (see [`crate::jobs::same_class`]).
pub async fn char_ranking(
    read: &MySqlPool,
    kind: CharRanking<'_>,
    gm_min: i32,
    classes: &[u16],
    limit: u32,
) -> Result<Vec<RankedChar>, sqlx::Error> {
    let filter = class_filter(classes);
    let (value, order) = match kind {
        CharRanking::Base => (
            "CAST(c.`base_level` AS SIGNED)",
            "c.`base_level` DESC, c.`base_exp` DESC",
        ),
        CharRanking::Job => (
            "CAST(c.`job_level` AS SIGNED)",
            "c.`job_level` DESC, c.`job_exp` DESC",
        ),
        CharRanking::Zeny => ("CAST(c.`zeny` AS SIGNED)", "c.`zeny` DESC"),
        CharRanking::Pvp { kills, deaths } => {
            let rows = sqlx::query(AssertSqlSafe(format!(
                "SELECT {CHAR_COLS}, CAST(k.`value` AS SIGNED) AS kills, CAST(COALESCE(d.`value`, 0) AS SIGNED) AS deaths \
                 {CHAR_FROM} \
                 JOIN `char_reg_num` k ON k.`char_id` = c.`char_id` AND {KEY_K} = ? AND k.`index` = 0 \
                 LEFT JOIN `char_reg_num` d ON d.`char_id` = c.`char_id` AND {KEY_D} = ? AND d.`index` = 0 \
                 WHERE l.`group_id` < ? AND k.`value` > 0{filter} \
                 ORDER BY kills DESC, deaths ASC, c.`char_id` LIMIT ?"
            )))
            .bind(kills)
            .bind(deaths)
            .bind(gm_min)
            .bind(limit)
            .fetch_all(read)
            .await?;
            return ranked(rows, true);
        }
    };
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT {CHAR_COLS}, {value} {CHAR_FROM} WHERE l.`group_id` < ?{filter} \
         ORDER BY {order}, c.`char_id` LIMIT ?"
    )))
    .bind(gm_min)
    .bind(limit)
    .fetch_all(read)
    .await?;
    ranked(rows, false)
}

/// Characters by MVP kills from `mvplog` (log database). `None` when the server does not log MVPs.
pub async fn mvp_ranking(
    read: &MySqlPool,
    logs: &MySqlPool,
    gm_min: i32,
    limit: u32,
) -> Result<Option<Vec<RankedChar>>, sqlx::Error> {
    // Log and game database may be separate: count first, then look the characters up. Fetch more than needed
    // because GMs are filtered out afterwards.
    let counts = match sqlx::query(
        "SELECT CAST(`kill_char_id` AS SIGNED), CAST(COUNT(*) AS SIGNED) AS n FROM `mvplog` \
         WHERE `kill_char_id` > 0 GROUP BY `kill_char_id` ORDER BY n DESC, `kill_char_id` LIMIT ?",
    )
    .bind(limit.saturating_mul(2).saturating_add(20))
    .fetch_all(logs)
    .await
    {
        Ok(rows) => rows,
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42S02") => return Ok(None),
        Err(e) => return Err(e),
    };
    if counts.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut by_char = Vec::with_capacity(counts.len());
    for r in &counts {
        by_char.push((r.try_get::<i64, _>(0)?, r.try_get::<i64, _>(1)?));
    }
    let ids: Vec<String> = by_char.iter().map(|(id, _)| id.to_string()).collect();
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT {CHAR_COLS}, CAST(0 AS SIGNED) {CHAR_FROM} WHERE l.`group_id` < ? AND c.`char_id` IN ({})",
        ids.join(",")
    )))
    .bind(gm_min)
    .fetch_all(read)
    .await?;
    let mut chars = ranked(rows, false)?;
    chars.retain(|c| by_char.iter().any(|(id, _)| *id == i64::from(c.char_id)));
    for c in &mut chars {
        c.value = by_char
            .iter()
            .find(|(id, _)| *id == i64::from(c.char_id))
            .map_or(0, |(_, n)| *n);
    }
    chars.sort_by(|a, b| b.value.cmp(&a.value).then(a.char_id.cmp(&b.char_id)));
    chars.truncate(limit as usize);
    for (i, c) in chars.iter_mut().enumerate() {
        c.rank = i as u32 + 1;
    }
    Ok(Some(chars))
}

#[derive(Debug, Clone, Serialize)]
pub struct RankedGuild {
    pub rank: u32,
    pub guild_id: u32,
    pub name: String,
    pub master: String,
    pub level: u32,
    pub exp: i64,
    pub members: u32,
    pub average_level: u32,
    pub castles: u32,
    pub emblem_id: u32,
}

/// Guilds by level and experience; guilds led by a GM account are left out.
pub async fn guild_ranking(
    read: &MySqlPool,
    gm_min: i32,
    limit: u32,
) -> Result<Vec<RankedGuild>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT CAST(g.`guild_id` AS SIGNED), g.`name`, g.`master`, CAST(g.`guild_lv` AS SIGNED), CAST(g.`exp` AS SIGNED), \
                CAST((SELECT COUNT(*) FROM `guild_member` m WHERE m.`guild_id` = g.`guild_id`) AS SIGNED), \
                CAST(g.`average_lv` AS SIGNED), \
                CAST((SELECT COUNT(*) FROM `guild_castle` gc WHERE gc.`guild_id` = g.`guild_id`) AS SIGNED), \
                CAST(g.`emblem_id` AS SIGNED) \
         FROM `guild` g \
         LEFT JOIN `char` mc ON mc.`char_id` = g.`char_id` \
         LEFT JOIN `login` l ON l.`account_id` = mc.`account_id` \
         WHERE COALESCE(l.`group_id`, 0) < ? \
         ORDER BY g.`guild_lv` DESC, g.`exp` DESC, g.`guild_id` LIMIT ?",
    )
    .bind(gm_min)
    .bind(limit)
    .fetch_all(read)
    .await?;
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            Ok(RankedGuild {
                rank: i as u32 + 1,
                guild_id: r.try_get::<i64, _>(0)? as u32,
                name: r.try_get(1)?,
                master: r.try_get(2)?,
                level: r.try_get::<i64, _>(3)? as u32,
                exp: r.try_get(4)?,
                members: r.try_get::<i64, _>(5)? as u32,
                average_level: r.try_get::<i64, _>(6)? as u32,
                castles: r.try_get::<i64, _>(7)? as u32,
                emblem_id: r.try_get::<i64, _>(8)? as u32,
            })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
pub struct CastleOwner {
    pub castle_id: u32,
    pub guild_id: u32,
    pub guild_name: Option<String>,
    /// Changes with every new emblem; 0 = none.
    pub emblem_id: u32,
    pub economy: u32,
    pub defense: u32,
}

/// Rows of `guild_castle` (rAthena creates one per castle once it was loaded; `guild_id` 0 = nobody).
pub async fn castle_owners(read: &MySqlPool) -> Result<Vec<CastleOwner>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT CAST(gc.`castle_id` AS SIGNED), CAST(gc.`guild_id` AS SIGNED), g.`name`, \
                CAST(gc.`economy` AS SIGNED), CAST(gc.`defense` AS SIGNED), \
                CAST(IF(g.`emblem_len` > 0, g.`emblem_id`, 0) AS SIGNED) \
         FROM `guild_castle` gc LEFT JOIN `guild` g ON g.`guild_id` = gc.`guild_id` AND gc.`guild_id` > 0 \
         ORDER BY gc.`castle_id`",
    )
    .fetch_all(read)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(CastleOwner {
                castle_id: r.try_get::<i64, _>(0)? as u32,
                guild_id: r.try_get::<i64, _>(1)? as u32,
                guild_name: r.try_get(2)?,
                economy: r.try_get::<i64, _>(3)? as u32,
                defense: r.try_get::<i64, _>(4)? as u32,
                emblem_id: r.try_get::<i64, _>(5)? as u32,
            })
        })
        .collect()
}

/// A guild's emblem as the client sent it (zlib-compressed BMP or GIF), stored hex-encoded by the char server
/// (`int_guild.cpp`): `(emblem_id, bytes)`, `None` if the guild has none.
pub async fn guild_emblem(
    read: &MySqlPool,
    guild_id: u32,
) -> Result<Option<(u32, Vec<u8>)>, sqlx::Error> {
    let Some(r) = sqlx::query(
        "SELECT CAST(`emblem_id` AS SIGNED), CAST(`emblem_len` AS SIGNED), CAST(`emblem_data` AS CHAR) \
         FROM `guild` WHERE `guild_id` = ? AND `emblem_len` > 0",
    )
    .bind(guild_id)
    .fetch_optional(read)
    .await?
    else {
        return Ok(None);
    };
    let id = r.try_get::<i64, _>(0)? as u32;
    let len = r.try_get::<i64, _>(1)?.max(0) as usize;
    let hex: Option<String> = r.try_get(2)?;
    let hex = hex.unwrap_or_default();
    let bytes: Option<Vec<u8>> = (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok())
        .collect();
    Ok(bytes.map(|mut b| {
        b.truncate(len);
        (id, b)
    }))
}

/// A permanent global script array (`$NAME`, table `mapreg`) as the script sees it. rAthena deletes an integer
/// element set to 0 instead of storing it, so missing indexes are 0 (the length is the highest index + 1).
pub async fn global_int_array(read: &MySqlPool, name: &str) -> Result<Vec<i64>, sqlx::Error> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT CAST(`index` AS SIGNED), `value` FROM `mapreg` WHERE `varname` = ? AND `index` < 4096",
    )
    .bind(name)
    .fetch_all(read)
    .await?;
    let len = rows.iter().map(|(i, _)| *i + 1).max().unwrap_or(0) as usize;
    let mut out = vec![0; len];
    for (i, v) in rows {
        out[i as usize] = v.trim().parse().unwrap_or(0);
    }
    Ok(out)
}

/// A character in a season ranking, with its game account (the season pays the web account linked to it).
#[derive(Debug, Clone, Serialize)]
pub struct SeasonChar {
    pub char_id: u32,
    pub account_id: u32,
    pub name: String,
    pub class: u16,
    pub base_level: u32,
    pub job_level: u32,
    pub guild: Option<String>,
    /// Base experience inside the level (orders equal levels).
    pub base_exp: i64,
}

const SEASON_COLS: &str = "CAST(c.`char_id` AS SIGNED), CAST(c.`account_id` AS SIGNED), c.`name`, \
     CAST(c.`class` AS SIGNED), CAST(c.`base_level` AS SIGNED), CAST(c.`job_level` AS SIGNED), g.`name`, \
     CAST(c.`base_exp` AS SIGNED)";

fn season_chars_of(rows: Vec<sqlx::mysql::MySqlRow>) -> Result<Vec<SeasonChar>, sqlx::Error> {
    rows.iter()
        .map(|r| {
            Ok(SeasonChar {
                char_id: r.try_get::<i64, _>(0)? as u32,
                account_id: r.try_get::<i64, _>(1)? as u32,
                name: r.try_get(2)?,
                class: r.try_get::<i64, _>(3)? as u16,
                base_level: r.try_get::<i64, _>(4)? as u32,
                job_level: r.try_get::<i64, _>(5)? as u32,
                guild: r.try_get(6)?,
                base_exp: r.try_get(7)?,
            })
        })
        .collect()
}

/// The `limit` highest characters by base level (then experience); GMs left out.
pub async fn season_by_level(
    read: &MySqlPool,
    gm_min: i32,
    limit: u32,
) -> Result<Vec<SeasonChar>, sqlx::Error> {
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT {SEASON_COLS} {CHAR_FROM} WHERE l.`group_id` < ? \
         ORDER BY c.`base_level` DESC, c.`base_exp` DESC, c.`char_id` LIMIT ?"
    )))
    .bind(gm_min)
    .bind(limit)
    .fetch_all(read)
    .await?;
    season_chars_of(rows)
}

/// These characters (GMs left out); unknown ids are skipped.
pub async fn season_chars(
    read: &MySqlPool,
    gm_min: i32,
    ids: &[u32],
) -> Result<Vec<SeasonChar>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let list: Vec<String> = ids.iter().map(u32::to_string).collect();
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT {SEASON_COLS} {CHAR_FROM} WHERE l.`group_id` < ? AND c.`char_id` IN ({})",
        list.join(",")
    )))
    .bind(gm_min)
    .fetch_all(read)
    .await?;
    season_chars_of(rows)
}

/// MVP kills per character between two Unix times (`mvp_date` is compared on the database's clock, the one the
/// map-server wrote it with). `None` when the server does not log MVPs (no `mvplog` table).
pub async fn mvp_kills_between(
    logs: &MySqlPool,
    from_unix: i64,
    to_unix: i64,
) -> Result<Option<Vec<(u32, i64)>>, sqlx::Error> {
    match sqlx::query_as::<_, (i64, i64)>(
        "SELECT CAST(`kill_char_id` AS SIGNED), CAST(COUNT(*) AS SIGNED) FROM `mvplog` \
         WHERE `kill_char_id` > 0 AND `mvp_date` >= FROM_UNIXTIME(?) AND `mvp_date` < FROM_UNIXTIME(?) \
         GROUP BY `kill_char_id`",
    )
    .bind(from_unix)
    .bind(to_unix)
    .fetch_all(logs)
    .await
    {
        Ok(rows) => Ok(Some(
            rows.into_iter().map(|(c, n)| (c as u32, n)).collect(),
        )),
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42S02") => Ok(None),
        Err(e) => Err(e),
    }
}

/// Every character's value of a permanent character variable (index 0), where it is above 0.
pub async fn char_var_values(read: &MySqlPool, var: &str) -> Result<Vec<(u32, i64)>, sqlx::Error> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT CAST(k.`char_id` AS SIGNED), CAST(k.`value` AS SIGNED) FROM `char_reg_num` k \
         WHERE {KEY_K} = ? AND k.`index` = 0 AND k.`value` > 0"
    )))
    .bind(var)
    .fetch_all(read)
    .await?;
    Ok(rows.into_iter().map(|(c, v)| (c as u32, v)).collect())
}
