//! IP bans in rAthena's `ipbanlist` (login server, `ipban.cpp`).
//!
//! The login server refuses a connection if a row with `rtime > NOW()` matches one of `a.*.*.*`, `a.b.*.*`,
//! `a.b.c.*` or `a.b.c.d` – nothing else, so patterns are normalised to exactly those forms. It deletes expired rows
//! itself (`ipban_cleanup`). The table has no "permanent", so a permanent ban ends in 9999. IPv6 is not supported by
//! rAthena (IPv4 only). Needs `ipban_enable: yes` in `login_athena.conf` (rAthena's default).

use std::net::Ipv4Addr;

use serde::Serialize;
use sqlx::{MySqlPool, Row};

/// `rtime` of a permanent ban.
pub const PERMANENT: &str = "9999-12-31 23:59:59";

/// A pattern rAthena understands: the first `prefix` octets fixed, the rest `*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpPattern {
    octets: [u8; 4],
    /// 1–4 fixed octets.
    prefix: u8,
}

impl IpPattern {
    /// Accepts `1.2.3.4`, `1.2.3.*`, `1.2.*`, `1.2.*.*`, `1.*` and `/8`, `/16`, `/24`, `/32`. `*.*.*.*` and other
    /// masks are refused (rAthena could not enforce them).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if let Some((addr, bits)) = s.split_once('/') {
            let ip: Ipv4Addr = addr.trim().parse().ok()?;
            let prefix = match bits.trim() {
                "8" => 1,
                "16" => 2,
                "24" => 3,
                "32" => 4,
                _ => return None,
            };
            return Some(Self::new(ip.octets(), prefix));
        }
        let parts: Vec<&str> = s.split('.').collect();
        if parts.is_empty() || parts.len() > 4 {
            return None;
        }
        let fixed: Vec<&str> = parts.iter().copied().take_while(|p| *p != "*").collect();
        if fixed.is_empty() || parts[fixed.len()..].iter().any(|p| *p != "*") {
            return None;
        }
        // `1.2.3` without a star is ambiguous; only a full address may omit it.
        if fixed.len() < 4 && fixed.len() == parts.len() {
            return None;
        }
        let mut octets = [0u8; 4];
        for (o, p) in octets.iter_mut().zip(&fixed) {
            if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *o = p.parse().ok()?;
        }
        Some(Self::new(octets, fixed.len() as u8))
    }

    fn new(mut octets: [u8; 4], prefix: u8) -> Self {
        for o in &mut octets[usize::from(prefix)..] {
            *o = 0;
        }
        Self { octets, prefix }
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        ip.octets()[..usize::from(self.prefix)] == self.octets[..usize::from(self.prefix)]
    }

    /// How many addresses the pattern covers.
    pub fn size(&self) -> u64 {
        1 << (8 * (4 - u32::from(self.prefix)))
    }
}

impl std::fmt::Display for IpPattern {
    /// rAthena's form, e.g. `1.2.*.*`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = (0..4)
            .map(|i| {
                if i < usize::from(self.prefix) {
                    self.octets[i].to_string()
                } else {
                    "*".into()
                }
            })
            .collect();
        f.write_str(&parts.join("."))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct IpBan {
    pub pattern: String,
    /// `YYYY-MM-DD HH:MM:SS` in the database's time zone.
    pub since: String,
    /// `None` = permanent.
    pub until: Option<String>,
    pub reason: String,
}

/// Bans in force, newest first.
pub async fn list(read: &MySqlPool) -> Result<Vec<IpBan>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT CAST(`list` AS CHAR), CAST(`btime` AS CHAR), CAST(`rtime` AS CHAR), CAST(`reason` AS CHAR) \
         FROM `ipbanlist` WHERE `rtime` > NOW() ORDER BY `btime` DESC LIMIT 1000",
    )
    .fetch_all(read)
    .await?;
    rows.iter()
        .map(|r| {
            let until: String = r.try_get(2)?;
            Ok(IpBan {
                pattern: r.try_get(0)?,
                since: r.try_get(1)?,
                until: (!until.starts_with("9999")).then_some(until),
                reason: r.try_get(3)?,
            })
        })
        .collect()
}

/// Adds a ban; `days = None` is permanent. `false` if the same pattern was banned in the same second.
pub async fn ban(
    write: &MySqlPool,
    p: IpPattern,
    days: Option<u32>,
    reason: &str,
) -> Result<bool, sqlx::Error> {
    let reason: String = reason.chars().take(255).collect();
    let res = match days {
        Some(d) => {
            sqlx::query(
                "INSERT IGNORE INTO `ipbanlist` (`list`, `btime`, `rtime`, `reason`) \
                 VALUES (?, NOW(), NOW() + INTERVAL ? DAY, ?)",
            )
            .bind(p.to_string())
            .bind(d)
            .bind(&reason)
            .execute(write)
            .await?
        }
        None => {
            sqlx::query(
                "INSERT IGNORE INTO `ipbanlist` (`list`, `btime`, `rtime`, `reason`) VALUES (?, NOW(), ?, ?)",
            )
            .bind(p.to_string())
            .bind(PERMANENT)
            .bind(&reason)
            .execute(write)
            .await?
        }
    };
    Ok(res.rows_affected() == 1)
}

/// Removes every row of the pattern; `false` if there was none.
pub async fn unban(write: &MySqlPool, pattern: &str) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query("DELETE FROM `ipbanlist` WHERE `list` = ?")
        .bind(pattern)
        .execute(write)
        .await?
        .rows_affected()
        > 0)
}

#[cfg(test)]
mod tests {
    use super::IpPattern;

    #[test]
    fn patterns_in_rathenas_four_shapes() {
        let ok = [
            ("1.2.3.4", "1.2.3.4"),
            ("1.2.3.*", "1.2.3.*"),
            ("1.2.*", "1.2.*.*"),
            ("1.2.*.*", "1.2.*.*"),
            ("10.*", "10.*.*.*"),
            ("10.20.30.40/24", "10.20.30.*"),
            ("10.20.30.40/8", "10.*.*.*"),
            (" 8.8.8.8/32 ", "8.8.8.8"),
        ];
        for (input, want) in ok {
            assert_eq!(
                IpPattern::parse(input).map(|p| p.to_string()).as_deref(),
                Some(want),
                "{input}"
            );
        }
        for bad in [
            "*",
            "*.*.*.*",
            "1.2.3",
            "1.*.3.*",
            "1.2.3.256",
            "1.2.3.4/20",
            "::1",
            "1.2.3.4.5",
            "a.b.c.d",
            "1..2.*",
            "",
        ] {
            assert_eq!(IpPattern::parse(bad), None, "{bad}");
        }
        let p = IpPattern::parse("10.20.*").unwrap();
        assert!(
            p.contains("10.20.99.1".parse().unwrap()) && !p.contains("10.21.0.1".parse().unwrap())
        );
        assert_eq!(
            (p.size(), IpPattern::parse("1.2.3.4").unwrap().size()),
            (65_536, 1)
        );
    }
}
