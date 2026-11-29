//! Staff actions on game accounts (docs/02-rathena-integration.md: `BanAccount`, `Unban`, `KickOnline`).
//!
//! rAthena's login server refuses `state <> 0` with code `state - 1` (5 → "blocked by the GM team") and
//! `unban_time` in the future with "prohibited until …" (`login.cpp`, `login_mmo_auth`). A ban only takes effect at
//! the next login; `kick` asks OdinGuard's map-server queue to disconnect a player who is online now.

use serde::Serialize;
use sqlx::{MySqlPool, Row};

/// rAthena's permanent block (client message "blocked by the GM team").
pub const STATE_BLOCKED: i64 = 5;

#[derive(Debug, Clone, Serialize)]
pub struct GameAccountAdmin {
    pub account_id: u32,
    pub userid: String,
    pub group_id: i32,
    pub state: i64,
    /// Unix time; 0 = none.
    pub unban_time: i64,
    pub last_login: Option<String>,
    pub last_ip: String,
    pub characters: Vec<(String, u16, u32, bool)>,
}

pub async fn game_account(
    read: &MySqlPool,
    account_id: u32,
) -> Result<Option<GameAccountAdmin>, sqlx::Error> {
    let Some(r) = sqlx::query(
        "SELECT CAST(`account_id` AS SIGNED), CAST(`userid` AS CHAR), CAST(`group_id` AS SIGNED), \
                CAST(`state` AS SIGNED), CAST(`unban_time` AS SIGNED), \
                CAST(IF(`lastlogin` IS NULL OR `lastlogin` = '0000-00-00 00:00:00', NULL, `lastlogin`) AS CHAR), \
                CAST(`last_ip` AS CHAR) \
         FROM `login` WHERE `account_id` = ? AND `sex` <> 'S'",
    )
    .bind(account_id)
    .fetch_optional(read)
    .await?
    else {
        return Ok(None);
    };
    let chars = sqlx::query(
        "SELECT `name`, CAST(`class` AS SIGNED), CAST(`base_level` AS SIGNED), CAST(`online` AS SIGNED) \
         FROM `char` WHERE `account_id` = ? ORDER BY `char_num`",
    )
    .bind(account_id)
    .fetch_all(read)
    .await?
    .iter()
    .map(|c| {
        Ok((
            c.try_get(0)?,
            c.try_get::<i64, _>(1)? as u16,
            c.try_get::<i64, _>(2)? as u32,
            c.try_get::<i64, _>(3)? != 0,
        ))
    })
    .collect::<Result<_, sqlx::Error>>()?;
    Ok(Some(GameAccountAdmin {
        account_id: r.try_get::<i64, _>(0)? as u32,
        userid: r.try_get(1)?,
        group_id: r.try_get::<i64, _>(2)? as i32,
        state: r.try_get(3)?,
        unban_time: r.try_get(4)?,
        last_login: r.try_get(5)?,
        last_ip: r.try_get(6)?,
        characters: chars,
    }))
}

/// One row of the staff search over a realm's game accounts.
#[derive(Debug, Clone, Serialize)]
pub struct GameAccountRow {
    pub account_id: u32,
    pub userid: String,
    pub group_id: i32,
    pub state: i64,
    pub last_login: Option<String>,
}

/// Game accounts whose name contains `q` or whose id is `q` (empty `q`: the newest), at most `limit`.
pub async fn search(
    read: &MySqlPool,
    q: &str,
    limit: i64,
) -> Result<Vec<GameAccountRow>, sqlx::Error> {
    let q = q.trim();
    let pattern = format!(
        "%{}%",
        q.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let id = q.trim_start_matches('#').parse::<i64>().unwrap_or(-1);
    sqlx::query(
        "SELECT CAST(`account_id` AS SIGNED), CAST(`userid` AS CHAR), CAST(`group_id` AS SIGNED), \
                CAST(`state` AS SIGNED), \
                CAST(IF(`lastlogin` IS NULL OR `lastlogin` = '0000-00-00 00:00:00', NULL, `lastlogin`) AS CHAR) \
         FROM `login` WHERE `sex` <> 'S' AND (? = '' OR `userid` LIKE ? OR `account_id` = ?) \
         ORDER BY `account_id` DESC LIMIT ?",
    )
    .bind(q)
    .bind(pattern)
    .bind(id)
    .bind(limit)
    .fetch_all(read)
    .await?
    .iter()
    .map(|r| {
        Ok(GameAccountRow {
            account_id: r.try_get::<i64, _>(0)? as u32,
            userid: r.try_get(1)?,
            group_id: r.try_get::<i64, _>(2)? as i32,
            state: r.try_get(3)?,
            last_login: r.try_get(4)?,
        })
    })
    .collect()
}

/// Sets the group of a game account (the new group counts at its next login). `true` if the account exists.
pub async fn set_group(
    write: &MySqlPool,
    account_id: u32,
    group_id: i32,
) -> Result<bool, sqlx::Error> {
    sqlx::query("UPDATE `login` SET `group_id` = ? WHERE `account_id` = ? AND `sex` <> 'S'")
        .bind(group_id)
        .bind(account_id)
        .execute(write)
        .await?;
    exists(write, account_id).await
}

/// Blocks permanently (`until` = None) or until a unix time. `true` if the account exists.
pub async fn ban(
    write: &MySqlPool,
    account_id: u32,
    until: Option<i64>,
) -> Result<bool, sqlx::Error> {
    let q = match until {
        None => {
            sqlx::query("UPDATE `login` SET `state` = ? WHERE `account_id` = ? AND `sex` <> 'S'")
                .bind(STATE_BLOCKED)
                .bind(account_id)
        }
        Some(t) => sqlx::query(
            "UPDATE `login` SET `unban_time` = ? WHERE `account_id` = ? AND `sex` <> 'S'",
        )
        .bind(t)
        .bind(account_id),
    };
    q.execute(write).await?;
    exists(write, account_id).await
}

/// Lifts a ban: clears `unban_time` and the permanent block (other `state` values are left alone).
pub async fn unban(write: &MySqlPool, account_id: u32) -> Result<bool, sqlx::Error> {
    sqlx::query(
        "UPDATE `login` SET `unban_time` = 0, `state` = IF(`state` = ?, 0, `state`) \
         WHERE `account_id` = ? AND `sex` <> 'S'",
    )
    .bind(STATE_BLOCKED)
    .bind(account_id)
    .execute(write)
    .await?;
    exists(write, account_id).await
}

async fn exists(pool: &MySqlPool, account_id: u32) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT 1 FROM `login` WHERE `account_id` = ? AND `sex` <> 'S'",
    )
    .bind(account_id)
    .fetch_optional(pool)
    .await?
    .is_some())
}

/// Queues a kick for OdinGuard's map servers (capability `odinguard_commands`). `issued_by` is cut to 24 bytes.
pub async fn kick(
    write: &MySqlPool,
    account_id: u32,
    reason: &str,
    issued_by: &str,
) -> Result<(), sqlx::Error> {
    let by: String = issued_by.chars().take(24).collect();
    let reason: String = reason.chars().take(255).collect();
    sqlx::query("INSERT INTO `og_command` (`account_id`, `command`, `arg`, `issued_by`) VALUES (?, 'kick', ?, ?)")
        .bind(account_id)
        .bind(reason)
        .bind(by)
        .execute(write)
        .await?;
    Ok(())
}
