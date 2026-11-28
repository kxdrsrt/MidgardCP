//! Schema detection: what this realm's database actually has, and what MidgardCP may do with it.
//! FluxCP assumes one schema version; MidgardCP reads `information_schema` and switches features accordingly.

use std::collections::{BTreeMap, BTreeSet};

use midgard_core::DeliveryMode;
use serde::Serialize;
use sqlx::{MySqlPool, Row};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TableInfo {
    pub engine: String,
    pub columns: BTreeSet<String>,
}

impl TableInfo {
    pub fn transactional(&self) -> bool {
        self.engine.eq_ignore_ascii_case("InnoDB")
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Problem {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Capabilities {
    pub rodex: bool,
    pub enchantgrade: bool,
    pub random_options: bool,
    pub vip: bool,
    pub outfit_body: bool,
    pub web_tables: bool,
    pub clan: bool,
    pub achievement: bool,
    pub homunculus: bool,
    pub odinguard: bool,
    /// OdinGuard command queue (`og_command`): kick a player who is online right now.
    pub odinguard_commands: bool,
    pub receipt: bool,
    pub claim: bool,
    /// Log tables found (in the log database if one is configured).
    pub logs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProbeReport {
    pub realm: String,
    pub server_version: String,
    pub database: String,
    /// `ok`, `degraded` (required columns missing) or `limited` (warnings only).
    pub status: &'static str,
    pub capabilities: Capabilities,
    /// Tables without transactions (MyISAM): MidgardCP never needs atomicity across them.
    pub non_transactional: Vec<String>,
    pub delivery: DeliveryMode,
    pub delivery_ready: bool,
    pub problems: Vec<Problem>,
    pub grants: Vec<String>,
}

const REQUIRED: &[(&str, &[&str])] = &[
    (
        "login",
        &[
            "account_id",
            "userid",
            "user_pass",
            "sex",
            "email",
            "group_id",
            "state",
            "unban_time",
            "lastlogin",
            "last_ip",
        ],
    ),
    (
        "char",
        &[
            "char_id",
            "account_id",
            "char_num",
            "name",
            "class",
            "base_level",
            "job_level",
            "base_exp",
            "job_exp",
            "zeny",
            "online",
            "last_map",
            "last_x",
            "last_y",
            "save_map",
            "save_x",
            "save_y",
            "guild_id",
            "party_id",
            "hair",
            "hair_color",
            "clothes_color",
            "weapon",
            "shield",
            "head_top",
            "head_mid",
            "head_bottom",
            "robe",
            "sex",
            "fame",
            "delete_date",
        ],
    ),
    ("inventory", ITEM_COLUMNS),
    ("storage", ITEM_COLUMNS),
    (
        "guild",
        &[
            "guild_id",
            "name",
            "char_id",
            "master",
            "guild_lv",
            "exp",
            "average_lv",
            "emblem_id",
        ],
    ),
    ("guild_member", &["guild_id", "char_id", "position"]),
    ("acc_reg_num", &["account_id", "key", "index", "value"]),
];

const ITEM_COLUMNS: &[&str] = &[
    "id",
    "nameid",
    "amount",
    "equip",
    "identify",
    "refine",
    "attribute",
    "card0",
    "card1",
    "card2",
    "card3",
    "bound",
    "unique_id",
];

const MAIL: &[&str] = &[
    "id",
    "send_name",
    "send_id",
    "dest_name",
    "dest_id",
    "title",
    "message",
    "time",
    "status",
    "zeny",
    "type",
];
const MAIL_ATTACHMENTS: &[&str] = &[
    "id",
    "index",
    "nameid",
    "amount",
    "refine",
    "attribute",
    "identify",
    "card0",
    "card1",
    "card2",
    "card3",
    "option_id0",
    "option_val0",
    "option_parm0",
    "unique_id",
    "bound",
];
const RECEIPT: &[&str] = &["delivery_id", "escrow_item_id", "state"];
const CLAIM: &[&str] = &[
    "id",
    "delivery_id",
    "account_id",
    "kind",
    "nameid",
    "amount",
    "state",
    "claimed_char_id",
];
const ODINGUARD: &[&str] = &["og_client", "og_component", "og_ban", "og_event", "og_flag"];
pub const LOG_TABLES: &[&str] = &[
    "atcommandlog",
    "branchlog",
    "cashlog",
    "chatlog",
    "feedinglog",
    "loginlog",
    "mvplog",
    "npclog",
    "picklog",
    "zenylog",
];

/// Pure analysis of a schema snapshot (unit-testable without a database).
pub fn analyze(
    tables: &BTreeMap<String, TableInfo>,
    log_tables: &BTreeSet<String>,
    delivery: DeliveryMode,
    packetver: Option<u32>,
) -> (Capabilities, Vec<Problem>, bool) {
    let mut problems = Vec::new();
    let has = |t: &str, cols: &[&str]| {
        tables
            .get(t)
            .is_some_and(|ti| cols.iter().all(|c| ti.columns.contains(*c)))
    };
    let innodb = |t: &str| tables.get(t).is_some_and(TableInfo::transactional);

    for (table, cols) in REQUIRED {
        match tables.get(*table) {
            None => problems.push(Problem {
                severity: Severity::Error,
                code: "missing_table",
                message: format!("required table `{table}` is missing"),
            }),
            Some(ti) => {
                let missing: Vec<_> = cols
                    .iter()
                    .filter(|c| !ti.columns.contains(**c))
                    .copied()
                    .collect();
                if !missing.is_empty() {
                    problems.push(Problem {
                        severity: Severity::Error,
                        code: "missing_columns",
                        message: format!("table `{table}` lacks {}", missing.join(", ")),
                    });
                }
            }
        }
    }

    let rodex_tables = has("mail", MAIL) && has("mail_attachments", MAIL_ATTACHMENTS);
    let caps = Capabilities {
        rodex: rodex_tables && innodb("mail") && innodb("mail_attachments"),
        enchantgrade: has("inventory", &["enchantgrade"]),
        random_options: has("inventory", &["option_id0", "option_val0", "option_parm0"]),
        vip: has("login", &["vip_time"]),
        outfit_body: has("char", &["body"]),
        web_tables: tables.contains_key("guild_emblems"),
        clan: tables.contains_key("clan"),
        achievement: tables.contains_key("achievement"),
        homunculus: tables.contains_key("homunculus"),
        odinguard: ODINGUARD.iter().all(|t| tables.contains_key(*t)),
        odinguard_commands: has(
            "og_command",
            &["id", "account_id", "unique_id", "command", "arg", "state"],
        ),
        receipt: has("midgardcp_receipt", RECEIPT) && innodb("midgardcp_receipt"),
        claim: has("midgardcp_claim", CLAIM) && innodb("midgardcp_claim"),
        logs: LOG_TABLES
            .iter()
            .filter(|t| log_tables.contains(**t))
            .map(|t| t.to_string())
            .collect(),
    };

    if rodex_tables && !caps.rodex {
        problems.push(Problem {
            severity: Severity::Warning,
            code: "rodex_not_innodb",
            message: "`mail`/`mail_attachments` are not InnoDB; RODEX delivery is off".into(),
        });
    }
    for t in ["midgardcp_receipt", "midgardcp_claim"] {
        if tables.contains_key(t) && !innodb(t) {
            problems.push(Problem {
                severity: Severity::Error,
                code: "companion_not_innodb",
                message: format!("`{t}` must be InnoDB (see companion/sql/midgardcp_tables.sql)"),
            });
        }
    }
    if caps.logs.is_empty() {
        problems.push(Problem {
            severity: Severity::Info,
            code: "no_log_tables",
            message: "no rAthena log tables found; log viewers stay off".into(),
        });
    }

    let delivery_ready = match delivery {
        DeliveryMode::None => true,
        DeliveryMode::Rodex => {
            let mut ok = true;
            if !caps.rodex {
                ok = false;
                problems.push(Problem {
                    severity: Severity::Error,
                    code: "rodex_unavailable",
                    message: "delivery = rodex, but the RODEX tables are missing or not InnoDB"
                        .into(),
                });
            }
            if packetver.is_none() {
                ok = false;
                problems.push(Problem {
                    severity: Severity::Error,
                    code: "packetver_unknown",
                    message: "delivery = rodex needs `packetver` in the realm config (attachment limits depend on it)"
                        .into(),
                });
            }
            if !caps.receipt {
                problems.push(Problem {
                    severity: Severity::Warning,
                    code: "receipt_missing",
                    message: "`midgardcp_receipt` is missing: every unclear delivery needs an admin decision".into(),
                });
            }
            ok
        }
        DeliveryMode::Claim => {
            let ok = caps.claim && caps.receipt;
            if !ok {
                problems.push(Problem {
                    severity: Severity::Error,
                    code: "claim_unavailable",
                    message:
                        "delivery = claim needs `midgardcp_claim` and `midgardcp_receipt` (InnoDB)"
                            .into(),
                });
            }
            ok
        }
    };
    problems.sort_by_key(|p| std::cmp::Reverse(p.severity));
    (caps, problems, delivery_ready)
}

/// RODEX limits by PACKETVER (`src/common/mmo.hpp`): attachments per mail and message length.
pub fn rodex_limits(packetver: u32) -> (usize, usize) {
    if packetver < 20150513 {
        (1, 200)
    } else {
        (5, 500)
    }
}

pub async fn snapshot(
    pool: &MySqlPool,
) -> Result<(String, String, BTreeMap<String, TableInfo>), sqlx::Error> {
    let version: String = sqlx::query_scalar("SELECT VERSION()")
        .fetch_one(pool)
        .await?;
    let database: Option<String> = sqlx::query_scalar("SELECT DATABASE()")
        .fetch_one(pool)
        .await?;
    let database = database.unwrap_or_default();
    let mut tables: BTreeMap<String, TableInfo> = BTreeMap::new();
    let rows = sqlx::query(
        "SELECT CAST(TABLE_NAME AS CHAR), CAST(COALESCE(ENGINE, '') AS CHAR) FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = DATABASE()",
    )
    .fetch_all(pool)
    .await?;
    for r in rows {
        let name: String = r.try_get(0)?;
        let engine: String = r.try_get(1)?;
        tables.insert(
            name.to_ascii_lowercase(),
            TableInfo {
                engine,
                columns: BTreeSet::new(),
            },
        );
    }
    let rows = sqlx::query(
        "SELECT CAST(TABLE_NAME AS CHAR), CAST(COLUMN_NAME AS CHAR) FROM information_schema.COLUMNS \
         WHERE TABLE_SCHEMA = DATABASE()",
    )
    .fetch_all(pool)
    .await?;
    for r in rows {
        let t: String = r.try_get(0)?;
        let c: String = r.try_get(1)?;
        if let Some(ti) = tables.get_mut(&t.to_ascii_lowercase()) {
            ti.columns.insert(c.to_ascii_lowercase());
        }
    }
    Ok((version, database, tables))
}

pub async fn grants(pool: &MySqlPool) -> Result<Vec<String>, sqlx::Error> {
    let rows = sqlx::query("SHOW GRANTS FOR CURRENT_USER()")
        .fetch_all(pool)
        .await?;
    rows.iter().map(|r| r.try_get::<String, _>(0)).collect()
}

pub fn grant_problems(grants: &[String]) -> Vec<Problem> {
    let mut out = Vec::new();
    for g in grants {
        let upper = g.to_ascii_uppercase();
        if upper.contains("ALL PRIVILEGES")
            || upper.contains(" SUPER")
            || upper.contains("GRANT OPTION")
        {
            out.push(Problem {
                severity: Severity::Warning,
                code: "grant_too_wide",
                message: format!(
                    "database user has wide rights ({}); use companion/sql/grants.sql",
                    redact_grant(g)
                ),
            });
        }
    }
    out
}

fn redact_grant(g: &str) -> String {
    match g.find(" IDENTIFIED BY") {
        Some(i) => format!("{} IDENTIFIED BY <redacted>", &g[..i]),
        None => g.to_string(),
    }
}

pub async fn probe(
    realm: &str,
    read: &MySqlPool,
    logs: &MySqlPool,
    delivery: DeliveryMode,
    packetver: Option<u32>,
) -> Result<ProbeReport, sqlx::Error> {
    let (server_version, database, tables) = snapshot(read).await?;
    let log_tables: BTreeSet<String> = if std::ptr::eq(read, logs) {
        tables.keys().cloned().collect()
    } else {
        snapshot(logs).await?.2.into_keys().collect()
    };
    let (capabilities, mut problems, delivery_ready) =
        analyze(&tables, &log_tables, delivery, packetver);
    let grants = grants(read).await.unwrap_or_default();
    problems.extend(grant_problems(&grants));
    let non_transactional = tables
        .iter()
        .filter(|(_, t)| !t.transactional() && !t.engine.is_empty())
        .map(|(n, _)| n.clone())
        .collect();
    let status = if problems
        .iter()
        .any(|p| p.severity == Severity::Error && p.code.starts_with("missing"))
    {
        "degraded"
    } else if problems.iter().any(|p| p.severity >= Severity::Warning) {
        "limited"
    } else {
        "ok"
    };
    Ok(ProbeReport {
        realm: realm.to_string(),
        server_version,
        database,
        status,
        capabilities,
        non_transactional,
        delivery,
        delivery_ready,
        problems,
        grants: grants.iter().map(|g| redact_grant(g)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(engine: &str, cols: &[&str]) -> TableInfo {
        TableInfo {
            engine: engine.into(),
            columns: cols.iter().map(|c| c.to_string()).collect(),
        }
    }

    fn base() -> BTreeMap<String, TableInfo> {
        let mut t = BTreeMap::new();
        for (name, cols) in REQUIRED {
            t.insert(name.to_string(), table("MyISAM", cols));
        }
        t
    }

    #[test]
    fn minimal_schema_is_ok_but_without_delivery() {
        let (caps, problems, ready) = analyze(&base(), &BTreeSet::new(), DeliveryMode::None, None);
        assert!(ready);
        assert!(!caps.rodex && !caps.receipt);
        assert!(
            problems.iter().all(|p| p.severity < Severity::Warning),
            "{problems:?}"
        );
    }

    #[test]
    fn rodex_needs_innodb_packetver_and_warns_without_receipt() {
        let mut t = base();
        t.insert("mail".into(), table("MyISAM", MAIL));
        t.insert("mail_attachments".into(), table("InnoDB", MAIL_ATTACHMENTS));
        let (caps, problems, ready) =
            analyze(&t, &BTreeSet::new(), DeliveryMode::Rodex, Some(20180620));
        assert!(!caps.rodex && !ready);
        assert!(problems.iter().any(|p| p.code == "rodex_not_innodb"));

        t.insert("mail".into(), table("InnoDB", MAIL));
        let (caps, problems, ready) = analyze(&t, &BTreeSet::new(), DeliveryMode::Rodex, None);
        assert!(caps.rodex && !ready);
        assert!(problems.iter().any(|p| p.code == "packetver_unknown"));

        let (_, problems, ready) =
            analyze(&t, &BTreeSet::new(), DeliveryMode::Rodex, Some(20180620));
        assert!(ready);
        assert!(problems.iter().any(|p| p.code == "receipt_missing"));
    }

    #[test]
    fn claim_needs_both_companion_tables_as_innodb() {
        let mut t = base();
        t.insert("midgardcp_claim".into(), table("InnoDB", CLAIM));
        let (_, _, ready) = analyze(&t, &BTreeSet::new(), DeliveryMode::Claim, None);
        assert!(!ready);
        t.insert("midgardcp_receipt".into(), table("MyISAM", RECEIPT));
        let (caps, problems, ready) = analyze(&t, &BTreeSet::new(), DeliveryMode::Claim, None);
        assert!(!ready && !caps.receipt);
        assert!(problems.iter().any(|p| p.code == "companion_not_innodb"));
        t.insert("midgardcp_receipt".into(), table("InnoDB", RECEIPT));
        assert!(analyze(&t, &BTreeSet::new(), DeliveryMode::Claim, None).2);
    }

    #[test]
    fn missing_columns_are_errors() {
        let mut t = base();
        t.insert("char".into(), table("MyISAM", &["char_id", "account_id"]));
        let (_, problems, _) = analyze(&t, &BTreeSet::new(), DeliveryMode::None, None);
        assert_eq!(problems[0].code, "missing_columns");
        assert!(problems[0].message.contains("online"));
    }

    #[test]
    fn rodex_limits_follow_packetver() {
        assert_eq!(rodex_limits(20140115), (1, 200));
        assert_eq!(rodex_limits(20180620), (5, 500));
    }

    #[test]
    fn wide_grants_warn_and_passwords_are_redacted() {
        let p = grant_problems(&[
            "GRANT ALL PRIVILEGES ON *.* TO `r`@`%` IDENTIFIED BY PASSWORD '*ABC'".into(),
        ]);
        assert_eq!(p.len(), 1);
        assert!(!p[0].message.contains("*ABC"));
    }
}
