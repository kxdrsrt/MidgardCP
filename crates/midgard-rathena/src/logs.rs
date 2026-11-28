//! rAthena's log tables (`sql-files/logs.sql`, written when `conf/log_athena.conf` turns them on) for the staff log
//! viewer. Read-only, newest first, a page at a time with a cursor (the row id; `loginlog` has none and pages by
//! offset). Several tables have no index on `char_id`, so every query runs with a server-side time limit.

use sqlx::{AssertSqlSafe, MySqlPool, Row};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    /// `picklog`: items gained or lost.
    Pick,
    Zeny,
    Cash,
    Mvp,
    /// `atcommandlog`
    Command,
    Npc,
    /// `branchlog`: Dead Branch and similar.
    Branch,
    Chat,
    Login,
    Feeding,
}

impl LogKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pick" => Self::Pick,
            "zeny" => Self::Zeny,
            "cash" => Self::Cash,
            "mvp" => Self::Mvp,
            "command" => Self::Command,
            "npc" => Self::Npc,
            "branch" => Self::Branch,
            "chat" => Self::Chat,
            "login" => Self::Login,
            "feeding" => Self::Feeding,
            _ => return None,
        })
    }

    pub fn table(self) -> &'static str {
        match self {
            Self::Pick => "picklog",
            Self::Zeny => "zenylog",
            Self::Cash => "cashlog",
            Self::Mvp => "mvplog",
            Self::Command => "atcommandlog",
            Self::Npc => "npclog",
            Self::Branch => "branchlog",
            Self::Chat => "chatlog",
            Self::Login => "loginlog",
            Self::Feeding => "feedinglog",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LogFilter {
    pub char_id: Option<u32>,
    pub account_id: Option<u32>,
    /// Item (`picklog`, `feedinglog`) or monster (`mvplog`).
    pub item_id: Option<u32>,
    pub map: Option<String>,
    /// `loginlog`: user name or IP address, exact.
    pub user: Option<String>,
    pub ip: Option<String>,
    /// Rows before this cursor (from a previous page).
    pub cursor: Option<String>,
    pub limit: u32,
}

#[derive(Debug, Clone, Default)]
pub struct LogRow {
    pub id: i64,
    /// `YYYY-MM-DDTHH:MM:SS` in the game server's local time (rAthena stores `DATETIME` without a zone).
    pub time: String,
    pub char_id: Option<u32>,
    pub account_id: Option<u32>,
    /// From the log row when it has one (it can differ from the current name).
    pub char_name: Option<String>,
    pub map: Option<String>,
    /// rAthena's type letter (`picklog.type`, `zenylog.type`, `chatlog.type`, …).
    pub code: Option<String>,
    /// Item or monster id.
    pub item_id: Option<u32>,
    pub amount: Option<i64>,
    pub refine: Option<u32>,
    pub cards: Vec<u32>,
    /// The other side: zeny source char, chat channel id, MVP prize item, feeding target.
    pub other_id: Option<i64>,
    /// Command, NPC message, chat message, login log text, whisper target.
    pub text: Option<String>,
    pub ip: Option<String>,
    /// `loginlog.rcode`.
    pub result: Option<i64>,
}

#[derive(Debug, Clone, Default)]
pub struct LogPage {
    pub rows: Vec<LogRow>,
    pub next: Option<String>,
}

type Shape = (
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
    Option<&'static str>,
);

/// Per table: id column, time column, the 16 columns read into a `LogRow` (in its field order after id and time),
/// and the columns the char, account, item and map filters use.
fn shape(kind: LogKind) -> Shape {
    match kind {
        LogKind::Pick => (
            "id",
            "time",
            "char_id, NULL, NULL, map, type, nameid, amount, refine, card0, card1, card2, card3, NULL, NULL, NULL, NULL",
            Some("char_id"),
            None,
            Some("nameid"),
            Some("map"),
        ),
        LogKind::Zeny => (
            "id",
            "time",
            "char_id, NULL, NULL, map, type, NULL, amount, NULL, 0, 0, 0, 0, src_id, NULL, NULL, NULL",
            Some("char_id"),
            None,
            None,
            Some("map"),
        ),
        LogKind::Cash => (
            "id",
            "time",
            "char_id, NULL, NULL, map, CONCAT(type, cash_type), NULL, amount, NULL, 0, 0, 0, 0, NULL, NULL, NULL, NULL",
            Some("char_id"),
            None,
            None,
            Some("map"),
        ),
        LogKind::Mvp => (
            "mvp_id",
            "mvp_date",
            "kill_char_id, NULL, NULL, map, NULL, monster_id, mvpexp, NULL, 0, 0, 0, 0, prize, NULL, NULL, NULL",
            Some("kill_char_id"),
            None,
            Some("monster_id"),
            Some("map"),
        ),
        LogKind::Command => (
            "atcommand_id",
            "atcommand_date",
            "char_id, account_id, char_name, map, NULL, NULL, NULL, NULL, 0, 0, 0, 0, NULL, command, NULL, NULL",
            Some("char_id"),
            Some("account_id"),
            None,
            Some("map"),
        ),
        LogKind::Npc => (
            "npc_id",
            "npc_date",
            "char_id, account_id, char_name, map, NULL, NULL, NULL, NULL, 0, 0, 0, 0, NULL, mes, NULL, NULL",
            Some("char_id"),
            Some("account_id"),
            None,
            Some("map"),
        ),
        LogKind::Branch => (
            "branch_id",
            "branch_date",
            "char_id, account_id, char_name, map, NULL, NULL, NULL, NULL, 0, 0, 0, 0, NULL, NULL, NULL, NULL",
            Some("char_id"),
            Some("account_id"),
            None,
            Some("map"),
        ),
        LogKind::Chat => (
            "id",
            "time",
            "src_charid, src_accountid, NULL, src_map, type, NULL, NULL, NULL, 0, 0, 0, 0, type_id, CONCAT(IF(dst_charname = '', '', CONCAT(dst_charname, CHAR(9))), message), NULL, NULL",
            Some("src_charid"),
            Some("src_accountid"),
            None,
            Some("src_map"),
        ),
        LogKind::Feeding => (
            "id",
            "time",
            "char_id, NULL, NULL, map, type, item_id, intimacy, NULL, 0, 0, 0, 0, target_id, NULL, NULL, NULL",
            Some("char_id"),
            None,
            Some("item_id"),
            Some("map"),
        ),
        LogKind::Login => (
            "NULL",
            "time",
            "NULL, NULL, user, NULL, NULL, NULL, NULL, NULL, 0, 0, 0, 0, NULL, log, ip, rcode",
            None,
            None,
            None,
            None,
        ),
    }
}

/// MariaDB and MySQL spell a per-query time limit differently.
async fn limited(pool: &MySqlPool, select: &str, seconds: u32) -> Result<String, sqlx::Error> {
    let version: String = sqlx::query_scalar("SELECT VERSION()")
        .fetch_one(pool)
        .await?;
    Ok(if version.to_ascii_lowercase().contains("mariadb") {
        format!("SET STATEMENT max_statement_time = {seconds} FOR {select}")
    } else {
        select.replacen(
            "SELECT",
            &format!("SELECT /*+ MAX_EXECUTION_TIME({}) */", seconds * 1000),
            1,
        )
    })
}

const TIME: &str = "%Y-%m-%dT%H:%i:%s";

/// One page of a log table, newest first.
pub async fn page(pool: &MySqlPool, kind: LogKind, f: &LogFilter) -> Result<LogPage, sqlx::Error> {
    let limit = f.limit.clamp(1, 200);
    let (id, time, cols, char_col, account_col, item_col, map_col) = shape(kind);
    let mut wheres: Vec<String> = Vec::new();
    let mut binds: Vec<BindVal> = Vec::new();
    let mut add = |col: Option<&str>, v: BindVal| -> bool {
        match col {
            Some(c) => {
                wheres.push(format!("`{c}` = ?"));
                binds.push(v);
                true
            }
            None => false,
        }
    };
    if let Some(c) = f.char_id {
        add(char_col, BindVal::U(c.into()));
    }
    if let Some(a) = f.account_id {
        add(account_col, BindVal::U(a.into()));
    }
    if let Some(i) = f.item_id {
        add(item_col, BindVal::U(i.into()));
    }
    if let Some(m) = &f.map {
        add(map_col, BindVal::S(m.clone()));
    }
    let mut offset = 0u64;
    if kind == LogKind::Login {
        if let Some(u) = &f.user {
            wheres.push("`user` = ?".into());
            binds.push(BindVal::S(u.clone()));
        }
        if let Some(ip) = &f.ip {
            wheres.push("`ip` = ?".into());
            binds.push(BindVal::S(ip.clone()));
        }
        offset = f
            .cursor
            .as_deref()
            .and_then(|c| c.parse().ok())
            .unwrap_or(0)
            .min(100_000);
    } else if let Some(before) = f.cursor.as_deref().and_then(|c| c.parse::<i64>().ok()) {
        wheres.push(format!("`{id}` < ?"));
        binds.push(BindVal::I(before));
    }
    let id_expr = if id == "NULL" {
        "'0'".to_string()
    } else {
        format!("CAST(`{id}` AS CHAR)")
    };
    let order = if id == "NULL" {
        format!("`{time}` DESC")
    } else {
        format!("`{id}` DESC")
    };
    let select = format!(
        "SELECT {id_expr}, DATE_FORMAT(`{time}`, '{TIME}'), {} FROM `{}` {} ORDER BY {order} LIMIT {} OFFSET {offset}",
        // Every column as text: the tables mix signed and unsigned integers, enums and NULL.
        split_top(cols)
            .iter()
            .map(|c| format!("CAST({c} AS CHAR)"))
            .collect::<Vec<_>>()
            .join(", "),
        kind.table(),
        if wheres.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", wheres.join(" AND "))
        },
        limit + 1,
    );
    let sql = limited(pool, &select, 5).await?;
    let mut q = sqlx::query(AssertSqlSafe(sql));
    for b in binds {
        q = match b {
            BindVal::U(v) => q.bind(v),
            BindVal::I(v) => q.bind(v),
            BindVal::S(v) => q.bind(v),
        };
    }
    let rows = q.fetch_all(pool).await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows.iter().take(limit as usize) {
        let num = |i: usize| -> Result<Option<i64>, sqlx::Error> {
            // Columns are a mix of signed/unsigned ints, enums and NULL; read through text so every type works.
            Ok(r.try_get::<Option<String>, _>(i)?
                .and_then(|s| s.parse().ok()))
        };
        let txt =
            |i: usize| -> Result<Option<String>, sqlx::Error> { r.try_get::<Option<String>, _>(i) };
        let cards: Vec<u32> = (10..14)
            .filter_map(|i| num(i).ok().flatten())
            .filter(|&c| c > 0)
            .map(|c| c as u32)
            .collect();
        let cards = if cards.first().is_some_and(|c| (0xFE..=0x100).contains(c)) {
            Vec::new()
        } else {
            cards
        };
        out.push(LogRow {
            id: num(0)?.unwrap_or(0),
            time: txt(1)?.unwrap_or_default(),
            char_id: num(2)?
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v > 0),
            account_id: num(3)?
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v > 0),
            char_name: txt(4)?.filter(|s| !s.is_empty()),
            map: txt(5)?.filter(|s| !s.is_empty()),
            code: txt(6)?,
            item_id: num(7)?
                .and_then(|v| u32::try_from(v).ok())
                .filter(|&v| v > 0),
            amount: num(8)?,
            refine: num(9)?.and_then(|v| u32::try_from(v).ok()),
            cards,
            other_id: num(14)?,
            text: txt(15)?,
            ip: txt(16)?,
            result: num(17)?,
        });
    }
    let next = (rows.len() > limit as usize).then(|| {
        if kind == LogKind::Login {
            (offset + u64::from(limit)).to_string()
        } else {
            out.last().map(|r| r.id.to_string()).unwrap_or_default()
        }
    });
    Ok(LogPage { rows: out, next })
}

/// Splits a column list at the commas that are not inside parentheses.
fn split_top(cols: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0, 0);
    for (i, c) in cols.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(cols[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(cols[start..].trim());
    out
}

enum BindVal {
    U(u64),
    I(i64),
    S(String),
}

/// Current names of characters (for logs that only store the id).
pub async fn char_names(read: &MySqlPool, ids: &[u32]) -> Result<Vec<(u32, String)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks = vec!["?"; ids.len()].join(",");
    let mut q = sqlx::query(AssertSqlSafe(format!(
        "SELECT CAST(`char_id` AS SIGNED), `name` FROM `char` WHERE `char_id` IN ({marks})"
    )));
    for id in ids {
        q = q.bind(id);
    }
    q.fetch_all(read)
        .await?
        .iter()
        .map(|r| Ok((r.try_get::<i64, _>(0)? as u32, r.try_get(1)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_reads_the_same_sixteen_columns() {
        for k in [
            "pick", "zeny", "cash", "mvp", "command", "npc", "branch", "chat", "login", "feeding",
        ] {
            let kind = LogKind::parse(k).unwrap();
            assert_eq!(split_top(shape(kind).2).len(), 16, "{k}");
        }
        assert_eq!(split_top("a, CONCAT(b, c), d"), ["a", "CONCAT(b, c)", "d"]);
    }
}
