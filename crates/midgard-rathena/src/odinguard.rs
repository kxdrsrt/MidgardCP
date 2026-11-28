//! OdinGuard's tables (docs/07-ecosystem.md §2; OdinGuard `docs/INTEGRATION.md` §9a, `server/sql/odinguard.sql`):
//! read with the read user; writes only what OdinGuard documents for panels – `og_ban` rows, `og_flag.state =
//! 'cleared'`, `og_command` (kick/message). Times are `DATETIME` in the game server's local time and stay so
//! (`YYYY-MM-DDTHH:MM:SS`); expiries are computed by the database (`NOW() + INTERVAL`), in the same clock.

use sqlx::{MySqlPool, Row};

const TIME: &str = "%Y-%m-%dT%H:%i:%s";

/// `true` if the realm has OdinGuard's tables (error 1146 = table missing).
pub async fn present(read: &MySqlPool) -> Result<bool, sqlx::Error> {
    match sqlx::query("SELECT 1 FROM `og_flag` LIMIT 0")
        .execute(read)
        .await
    {
        Ok(_) => Ok(true),
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42S02") => Ok(false),
        Err(e) => Err(e),
    }
}

/// OdinGuard machine ids are 64 hex characters.
pub fn machine_id_ok(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Debug, Clone)]
pub struct Flag {
    pub id: u64,
    pub time: String,
    pub unique_id: String,
    pub account_id: u32,
    pub char_name: String,
    pub rule: String,
    pub score: i32,
    /// The rule asks for a ban (the ban wave turns it into one).
    pub ban: bool,
    pub detail: String,
    /// `open`, `banned`, `cleared`.
    pub state: String,
}

/// Flags, newest first; `state` and `account_id` filter. Returns the total too.
pub async fn flags(
    read: &MySqlPool,
    state: Option<&str>,
    account_id: Option<u32>,
    limit: u32,
    offset: u32,
) -> Result<(u64, Vec<Flag>), sqlx::Error> {
    let filter = "WHERE (? IS NULL OR `state` = ?) AND (? IS NULL OR `account_id` = ?)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM `og_flag` {filter}"
    )))
    .bind(state)
    .bind(state)
    .bind(account_id)
    .bind(account_id)
    .fetch_one(read)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT `id`, DATE_FORMAT(`time`, '{TIME}') AS t, `unique_id`, `account_id`, `char_name`, `rule`, `score`, `ban`, \
         `detail`, CAST(`state` AS CHAR) AS st FROM `og_flag` {filter} ORDER BY `id` DESC LIMIT ? OFFSET ?"
    )))
    .bind(state)
    .bind(state)
    .bind(account_id)
    .bind(account_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(read)
    .await?;
    let list = rows
        .iter()
        .map(|r| Flag {
            id: r.get("id"),
            time: r.get::<Option<String>, _>("t").unwrap_or_default(),
            unique_id: r.get("unique_id"),
            account_id: r.get("account_id"),
            char_name: r.get("char_name"),
            rule: r.get("rule"),
            score: r.get("score"),
            ban: r.get::<i8, _>("ban") != 0,
            detail: r.get("detail"),
            state: r.get("st"),
        })
        .collect();
    Ok((total.max(0) as u64, list))
}

#[derive(Debug, Clone)]
pub struct Event {
    pub id: u64,
    pub time: String,
    pub unique_id: String,
    pub account_id: u32,
    pub char_name: String,
    pub kind: String,
    pub detail: String,
    pub action: String,
}

/// An account's newest events.
pub async fn events(
    read: &MySqlPool,
    account_id: u32,
    limit: u32,
) -> Result<Vec<Event>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT `id`, DATE_FORMAT(`time`, '{TIME}') AS t, `unique_id`, `account_id`, `char_name`, `type`, `detail`, \
         `action` FROM `og_event` WHERE `account_id` = ? ORDER BY `id` DESC LIMIT ?"
    )))
    .bind(account_id)
    .bind(limit)
    .fetch_all(read)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Event {
            id: r.get("id"),
            time: r.get::<Option<String>, _>("t").unwrap_or_default(),
            unique_id: r.get("unique_id"),
            account_id: r.get("account_id"),
            char_name: r.get("char_name"),
            kind: r.get("type"),
            detail: r.get("detail"),
            action: r.get("action"),
        })
        .collect())
}

#[derive(Debug, Clone)]
pub struct Ban {
    pub id: u32,
    pub unique_id: String,
    pub reason: String,
    pub banned_by: String,
    pub created: String,
    /// `None` = permanent.
    pub expires: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Machine {
    pub unique_id: String,
    pub first_seen: String,
    pub last_seen: String,
    pub last_ip: String,
    pub build: String,
    /// Bans in force on this machine.
    pub bans: Vec<Ban>,
    /// Part of the account's machine lock (`og_account_lock`).
    pub locked: bool,
}

/// Bans in force (permanent or not yet expired), newest first; `unique_id` filters.
pub async fn active_bans(
    read: &MySqlPool,
    unique_id: Option<&str>,
    limit: u32,
) -> Result<Vec<Ban>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT `id`, `unique_id`, `reason`, `banned_by`, DATE_FORMAT(`created`, '{TIME}') AS c, \
         DATE_FORMAT(`expires`, '{TIME}') AS e FROM `og_ban` WHERE (`expires` IS NULL OR `expires` > NOW()) \
         AND (? IS NULL OR `unique_id` = ?) ORDER BY `id` DESC LIMIT ?"
    )))
    .bind(unique_id)
    .bind(unique_id)
    .bind(limit)
    .fetch_all(read)
    .await?;
    Ok(rows
        .iter()
        .map(|r| Ban {
            id: r.get("id"),
            unique_id: r.get("unique_id"),
            reason: r.get("reason"),
            banned_by: r.get("banned_by"),
            created: r.get::<Option<String>, _>("c").unwrap_or_default(),
            expires: r.get("e"),
        })
        .collect())
}

/// The machines an account logged in from, last used first, with their bans and lock state.
pub async fn machines(read: &MySqlPool, account_id: u32) -> Result<Vec<Machine>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT c.`unique_id`, DATE_FORMAT(c.`first_seen`, '{TIME}') AS f, DATE_FORMAT(c.`last_seen`, '{TIME}') AS l, \
         c.`last_ip`, c.`build`, EXISTS(SELECT 1 FROM `og_account_lock` k WHERE k.`account_id` = c.`account_id` \
         AND k.`unique_id` = c.`unique_id`) AS locked FROM `og_client` c WHERE c.`account_id` = ? \
         ORDER BY c.`last_seen` DESC LIMIT 50"
    )))
    .bind(account_id)
    .fetch_all(read)
    .await;
    // `og_account_lock` came with OdinGuard 1.0; older servers have machines without locks.
    let rows = match rows {
        Ok(r) => r,
        Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42S02") => {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT `unique_id`, DATE_FORMAT(`first_seen`, '{TIME}') AS f, DATE_FORMAT(`last_seen`, '{TIME}') AS l, \
                 `last_ip`, `build`, 0 AS locked FROM `og_client` WHERE `account_id` = ? ORDER BY `last_seen` DESC LIMIT 50"
            )))
            .bind(account_id)
            .fetch_all(read)
            .await?
        }
        Err(e) => return Err(e),
    };
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let unique_id: String = r.get("unique_id");
        out.push(Machine {
            bans: active_bans(read, Some(&unique_id), 10).await?,
            first_seen: r.get::<Option<String>, _>("f").unwrap_or_default(),
            last_seen: r.get::<Option<String>, _>("l").unwrap_or_default(),
            last_ip: r.get("last_ip"),
            build: r.get("build"),
            locked: r.get::<i64, _>("locked") != 0,
            unique_id,
        });
    }
    Ok(out)
}

/// Other accounts that share a machine with this one, or at least `min_components` hardware hashes (OdinGuard's
/// fuzzy matching: a reinstalled machine gets a new id but keeps its disks and board). `(account_id, why)`, where
/// `why` is `machine` or `hardware`.
pub async fn related(
    read: &MySqlPool,
    account_id: u32,
    min_components: u32,
) -> Result<Vec<(u32, String)>, sqlx::Error> {
    let same: Vec<u32> = sqlx::query_scalar(
        "SELECT DISTINCT o.`account_id` FROM `og_client` a JOIN `og_client` o ON o.`unique_id` = a.`unique_id` \
         WHERE a.`account_id` = ? AND o.`account_id` <> a.`account_id` AND o.`account_id` <> 0 LIMIT 100",
    )
    .bind(account_id)
    .fetch_all(read)
    .await?;
    let hardware: Vec<u32> = sqlx::query_scalar(
        "SELECT DISTINCT oc.`account_id` FROM `og_client` a \
         JOIN `og_component` ac ON ac.`unique_id` = a.`unique_id` \
         JOIN `og_component` oc2 ON oc2.`hash` = ac.`hash` AND oc2.`name` = ac.`name` AND oc2.`unique_id` <> ac.`unique_id` \
         JOIN `og_client` oc ON oc.`unique_id` = oc2.`unique_id` \
         WHERE a.`account_id` = ? AND oc.`account_id` <> a.`account_id` AND oc.`account_id` <> 0 \
         GROUP BY oc.`account_id`, oc2.`unique_id` HAVING COUNT(DISTINCT ac.`name`) >= ? LIMIT 100",
    )
    .bind(account_id)
    .bind(min_components)
    .fetch_all(read)
    .await?;
    let mut out: Vec<(u32, String)> = same
        .into_iter()
        .map(|a| (a, "machine".to_string()))
        .collect();
    for a in hardware {
        if !out.iter().any(|(x, _)| *x == a) {
            out.push((a, "hardware".into()));
        }
    }
    out.sort_by_key(|(a, _)| *a);
    Ok(out)
}

/// Accounts that logged in from this machine (to protect GM accounts from a machine ban).
pub async fn accounts_on(read: &MySqlPool, unique_id: &str) -> Result<Vec<u32>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT `account_id` FROM `og_client` WHERE `unique_id` = ? AND `account_id` <> 0",
    )
    .bind(unique_id)
    .fetch_all(read)
    .await
}

/// Bans a machine; `days` = `None` for good. `banned_by` is cut to 24 characters, `reason` to 255. Returns the ban id.
pub async fn ban_machine(
    write: &MySqlPool,
    unique_id: &str,
    reason: &str,
    banned_by: &str,
    days: Option<u32>,
) -> Result<u64, sqlx::Error> {
    let by: String = banned_by.chars().take(24).collect();
    let reason: String = reason.chars().take(255).collect();
    let r = sqlx::query(
        "INSERT INTO `og_ban` (`unique_id`, `reason`, `banned_by`, `expires`) \
         VALUES (?, ?, ?, IF(? IS NULL, NULL, NOW() + INTERVAL ? DAY))",
    )
    .bind(unique_id)
    .bind(reason)
    .bind(by)
    .bind(days)
    .bind(days)
    .execute(write)
    .await?;
    Ok(r.last_insert_id())
}

/// Lifts one ban; `None` if it does not exist. Returns the machine it was on.
pub async fn lift_ban(write: &MySqlPool, ban_id: u32) -> Result<Option<String>, sqlx::Error> {
    let machine: Option<String> =
        sqlx::query_scalar("SELECT `unique_id` FROM `og_ban` WHERE `id` = ?")
            .bind(ban_id)
            .fetch_optional(write)
            .await?;
    if machine.is_some() {
        sqlx::query("DELETE FROM `og_ban` WHERE `id` = ?")
            .bind(ban_id)
            .execute(write)
            .await?;
    }
    Ok(machine)
}

/// A false positive: `open` → `cleared`. `false` if there is no open flag with this id.
pub async fn clear_flag(write: &MySqlPool, flag_id: u64) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query("UPDATE `og_flag` SET `state` = 'cleared' WHERE `id` = ? AND `state` = 'open'")
            .bind(flag_id)
            .execute(write)
            .await?
            .rows_affected()
            == 1,
    )
}

/// Kicks whoever is online on this machine now (OdinGuard's map servers poll `og_command`).
pub async fn kick_machine(
    write: &MySqlPool,
    unique_id: &str,
    reason: &str,
    issued_by: &str,
) -> Result<(), sqlx::Error> {
    let by: String = issued_by.chars().take(24).collect();
    let reason: String = reason.chars().take(255).collect();
    sqlx::query("INSERT INTO `og_command` (`unique_id`, `command`, `arg`, `issued_by`) VALUES (?, 'kick', ?, ?)")
        .bind(unique_id)
        .bind(reason)
        .bind(by)
        .execute(write)
        .await?;
    Ok(())
}

/// `(account_id, userid, group_id)` from `login` for these accounts (missing ones are left out).
pub async fn account_names(
    read: &MySqlPool,
    ids: &[u32],
) -> Result<Vec<(u32, String, i32)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = sqlx::QueryBuilder::new(
        "SELECT `account_id`, `userid`, CAST(`group_id` AS SIGNED) AS g FROM `login` WHERE `account_id` IN (",
    );
    let mut list = q.separated(", ");
    for id in ids {
        list.push_bind(*id);
    }
    q.push(") ORDER BY `account_id`");
    let rows = q.build().fetch_all(read).await?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                r.get::<u32, _>("account_id"),
                r.get::<String, _>("userid"),
                r.get::<i64, _>("g") as i32,
            )
        })
        .collect())
}
