//! rAthena `.conf` files: `key: value` lines, `//` comment lines, `import: <path>` (relative to the rAthena root,
//! read in place, so later lines win). Keys are case-insensitive like rAthena's `strcmpi`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct Conf {
    values: HashMap<String, String>,
    pub files: Vec<PathBuf>,
    /// Imports that do not exist (rAthena warns and goes on; `conf/import/*` is often generated at deploy time).
    pub missing: Vec<PathBuf>,
}

impl Conf {
    /// Reads `rel` (e.g. `conf/battle_athena.conf`) and its imports. A missing top file gives an empty `Conf`.
    pub fn read(root: &Path, rel: &str) -> Self {
        let mut conf = Self::default();
        conf.read_file(root, Path::new(rel), 0);
        conf
    }

    fn read_file(&mut self, root: &Path, rel: &Path, depth: u32) {
        let Ok(bytes) = std::fs::read(root.join(rel)) else {
            self.missing.push(rel.to_path_buf());
            return;
        };
        if depth > 16 {
            return;
        }
        self.files.push(rel.to_path_buf());
        // rAthena confs are Latin-1 or UTF-8; only ASCII keys and values matter here.
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines() {
            let line = line.trim_start();
            if line.starts_with("//") {
                continue;
            }
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim().to_string();
            if key.is_empty() {
                continue;
            }
            if key == "import" {
                self.read_file(root, Path::new(&value), depth + 1);
            } else {
                self.values.insert(key, value);
            }
        }
    }

    /// Sets a value as if a later line said `key: value`.
    pub fn set(&mut self, key: &str, value: &str) {
        self.values
            .insert(key.to_ascii_lowercase(), value.to_string());
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values
            .get(&key.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// rAthena's `config_switch`: on/yes → 1, off/no → 0, else the number.
    pub fn switch(&self, key: &str) -> Option<i64> {
        let v = self.get(key)?;
        Some(match v.to_ascii_lowercase().as_str() {
            "on" | "yes" => 1,
            "off" | "no" => 0,
            other => other.split_whitespace().next()?.parse().ok()?,
        })
    }
}

/// The rAthena settings MidgardCP depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct RealmSettings {
    /// `feature.rodex` (patched servers; absent = on).
    pub rodex_enabled: bool,
    /// `mail_return_days` of the char-server: server mail is deleted after this many days (0 = never).
    pub mail_return_days: u32,
    /// MVP kills end up in the `mvplog` table: `log_mvpdrop` and `sql_logs` in `conf/log_athena.conf`
    /// (rAthena's default is off, so the MVP ranking stays empty unless the owner turns it on).
    pub mvp_log: bool,
    pub rates: Rates,
}

/// Experience and drop rates from `conf/battle/exp.conf` and `drops.conf` (and their imports), in rAthena's unit:
/// 100 = 1x.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Rates {
    pub base_exp: u32,
    pub job_exp: u32,
    pub drop_common: u32,
    pub drop_equip: u32,
    pub drop_card: u32,
    /// MVP reward items (`item_rate_mvp`).
    pub drop_mvp: u32,
}

impl Rates {
    fn read(battle: &Conf) -> Self {
        let rate = |k: &str| {
            battle
                .switch(k)
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(100)
        };
        Self {
            base_exp: rate("base_exp_rate"),
            job_exp: rate("job_exp_rate"),
            drop_common: rate("item_rate_common"),
            drop_equip: rate("item_rate_equip"),
            drop_card: rate("item_rate_card"),
            drop_mvp: rate("item_rate_mvp"),
        }
    }
}

impl RealmSettings {
    pub fn read(root: &Path) -> Self {
        let battle = Conf::read(root, "conf/battle_athena.conf");
        let chars = Conf::read(root, "conf/char_athena.conf");
        let logs = Conf::read(root, "conf/log_athena.conf");
        Self {
            mvp_log: logs.switch("log_mvpdrop").is_some_and(|v| v != 0)
                && logs.switch("sql_logs").is_none_or(|v| v != 0),
            rodex_enabled: battle.switch("feature.rodex").is_none_or(|v| v != 0),
            rates: Rates::read(&battle),
            mail_return_days: chars
                .switch("mail_return_days")
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(15),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn imports_are_read_in_place_and_later_lines_win() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        write(
            r,
            "conf/battle_athena.conf",
            "import: conf/battle/feature.conf\nimport: conf/import/battle_conf.txt\n",
        );
        write(
            r,
            "conf/battle/feature.conf",
            "// RODEX\nFeature.Rodex: on\nfeature.banking: yes\n",
        );
        write(
            r,
            "conf/import/battle_conf.txt",
            "// off on this server\n  feature.rodex:   off  \n",
        );
        write(
            r,
            "conf/char_athena.conf",
            "mail_return_days: 15\nimport: conf/import/char_conf.txt\n",
        );
        write(
            r,
            "conf/log_athena.conf",
            "log_mvpdrop: no\nsql_logs: yes\nimport: conf/import/log_conf.txt\n",
        );
        let s = RealmSettings::read(r);
        assert_eq!(
            (s.rates.base_exp, s.rates.drop_card),
            (100, 100),
            "rAthena's default is 1x"
        );
        write(
            r,
            "conf/import/battle_conf.txt",
            "feature.rodex: off\nimport: conf/import/rates_conf.txt\n",
        );
        write(
            r,
            "conf/import/rates_conf.txt",
            "base_exp_rate: 100000\nitem_rate_card: 5000\n",
        );
        let s = RealmSettings::read(r);
        assert_eq!(
            (s.rates.base_exp, s.rates.job_exp, s.rates.drop_card),
            (100_000, 100, 5000)
        );
        assert!(!s.rodex_enabled);
        assert_eq!(s.mail_return_days, 15);
        assert!(!s.mvp_log, "rAthena's default");
        write(r, "conf/import/log_conf.txt", "log_mvpdrop: yes\n");
        assert!(RealmSettings::read(r).mvp_log);
        let c = Conf::read(r, "conf/char_athena.conf");
        assert_eq!(c.missing, vec![PathBuf::from("conf/import/char_conf.txt")]);
        assert_eq!(
            Conf::read(r, "conf/battle_athena.conf").switch("feature.banking"),
            Some(1)
        );
    }

    #[test]
    fn stock_rathena_has_rodex_on() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "conf/char_athena.conf", "mail_return_days: 0\n");
        let s = RealmSettings::read(dir.path());
        assert!(s.rodex_enabled);
        assert_eq!(s.mail_return_days, 0);
    }
}
