//! Drop rates as rAthena computes them (`mob.cpp`, rAthena 2026).
//!
//! When the map server loads `mob_db`, every drop's base rate is scaled once (`mob_drop_ratio_adjust`):
//! - the scale (`item_rate_*`, 100 = 1x) depends on the item type (healing, usable/cash, equipment, card, other) and
//!   the monster (normal, `Class: Boss`, `Modes: Mvp`); treasure chests (`RaceGroups: Treasure`) use
//!   `item_rate_treasure`, MVP rewards `item_rate_mvp`;
//! - `db/mob_item_ratio.yml` can replace the scale for an item (for all or listed monsters; 0 removes the drop);
//! - `drop_rateincrease` adds 1 to normal drops below 50 % first; `item_logarithmic_drops` switches the formula;
//! - the result is clamped to `item_drop_*_min` / `_max` (`mob_drop_adjust`).
//!
//! At kill time `mob_getdroprate` only adds player bonuses (LUK, items, VIP, Renewal level penalty), then caps at
//! 100 % and raises 0 to 0.01 % unless `drop_rate0item`. [`shown_rate`] applies those caps without a player, which
//! is what `@mobinfo` shows for a character without drop bonuses.

use std::collections::HashMap;
use std::path::Path;

use serde_json::Value;

use crate::conf::Conf;
use crate::db::{DbError, parse_options};
use crate::item::{Item, ItemDb};
use crate::mob::{Drop, Mob, MobDb};

/// Drop settings from `conf/battle_athena.conf` and its imports; defaults as in rAthena's `battle.cpp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropConf {
    rates: HashMap<&'static str, i64>,
    pub logarithmic: bool,
    pub rate_increase: bool,
    pub rate0item: bool,
    /// `base_exp_rate`, `job_exp_rate`, `mvp_exp_rate` (100 = 1x).
    pub exp_rates: [i64; 3],
}

const KEYS: &[(&str, i64)] = &[
    ("item_rate_common", 100),
    ("item_rate_common_boss", 100),
    ("item_rate_common_mvp", 100),
    ("item_rate_heal", 100),
    ("item_rate_heal_boss", 100),
    ("item_rate_heal_mvp", 100),
    ("item_rate_use", 100),
    ("item_rate_use_boss", 100),
    ("item_rate_use_mvp", 100),
    ("item_rate_equip", 100),
    ("item_rate_equip_boss", 100),
    ("item_rate_equip_mvp", 100),
    ("item_rate_card", 100),
    ("item_rate_card_boss", 100),
    ("item_rate_card_mvp", 100),
    ("item_rate_mvp", 100),
    ("item_rate_treasure", 100),
    ("item_drop_common_min", 1),
    ("item_drop_common_max", 10000),
    ("item_drop_heal_min", 1),
    ("item_drop_heal_max", 10000),
    ("item_drop_use_min", 1),
    ("item_drop_use_max", 10000),
    ("item_drop_equip_min", 1),
    ("item_drop_equip_max", 10000),
    ("item_drop_card_min", 1),
    ("item_drop_card_max", 10000),
    ("item_drop_mvp_min", 1),
    ("item_drop_mvp_max", 10000),
    ("item_drop_treasure_min", 1),
    ("item_drop_treasure_max", 10000),
];

impl DropConf {
    pub fn read(root: &Path) -> Self {
        Self::from_conf(&Conf::read(root, "conf/battle_athena.conf"))
    }

    pub fn from_conf(c: &Conf) -> Self {
        Self {
            rates: KEYS
                .iter()
                .map(|&(k, default)| (k, c.switch(k).unwrap_or(default)))
                .collect(),
            logarithmic: c.switch("item_logarithmic_drops").is_some_and(|v| v != 0),
            rate_increase: c.switch("drop_rateincrease").is_some_and(|v| v != 0),
            rate0item: c.switch("drop_rate0item").is_some_and(|v| v != 0),
            exp_rates: ["base_exp_rate", "job_exp_rate", "mvp_exp_rate"]
                .map(|k| c.switch(k).unwrap_or(100)),
        }
    }

    fn get(&self, key: &str) -> i64 {
        self.rates.get(key).copied().unwrap_or(100)
    }

    /// `item_drop_*_min/max` are `uint16` in rAthena.
    fn bound(&self, key: &str) -> f64 {
        f64::from(self.get(key).clamp(0, i64::from(u16::MAX)) as u16)
    }
}

/// `db/mob_item_ratio.yml` (+ imports): item id → (ratio, monsters; empty = all).
#[derive(Debug, Clone, Default)]
pub struct ItemRatios {
    by_item: HashMap<u32, (i64, Vec<u32>)>,
}

impl ItemRatios {
    pub fn load(root: &Path, items: &ItemDb, mobs: &MobDb) -> Result<Self, DbError> {
        let mut r = Self::default();
        let path = root.join("db/mob_item_ratio.yml");
        if path.exists() {
            r.load_file(root, &path, items, mobs, 0)?;
        }
        Ok(r)
    }

    fn load_file(
        &mut self,
        root: &Path,
        path: &Path,
        items: &ItemDb,
        mobs: &MobDb,
        depth: u32,
    ) -> Result<(), DbError> {
        if depth > 16 {
            return Err(DbError::TooDeep {
                path: path.to_path_buf(),
            });
        }
        let text = std::fs::read_to_string(path).map_err(|source| DbError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let doc: Value = if text.trim().is_empty() {
            Value::Null
        } else {
            serde_saphyr::from_str_with_options(&text, parse_options()).map_err(|e| {
                DbError::Parse {
                    path: path.to_path_buf(),
                    message: e.to_string(),
                }
            })?
        };
        for node in doc
            .get("Body")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            // Unknown items and monsters are skipped with a warning by rAthena; the same here.
            let Some(item) = node
                .get("Item")
                .and_then(Value::as_str)
                .and_then(|n| items.by_aegis(n))
            else {
                continue;
            };
            let ratio = node.get("Ratio").and_then(Value::as_i64);
            let entry = match (self.by_item.get_mut(&item.id), ratio) {
                (Some(e), _) => e,
                (None, Some(_)) => self.by_item.entry(item.id).or_default(),
                (None, None) => continue,
            };
            if let Some(ratio) = ratio {
                entry.0 = ratio;
            }
            if let Some(list) = node.get("List").and_then(Value::as_object) {
                for (name, active) in list {
                    let Some(mob) = mobs.by_aegis(name) else {
                        continue;
                    };
                    if active.as_bool().unwrap_or(false) {
                        if !entry.1.contains(&mob.id) {
                            entry.1.push(mob.id);
                        }
                    } else {
                        entry.1.retain(|&m| m != mob.id);
                    }
                }
            }
        }
        let imports = doc
            .get("Footer")
            .and_then(|f| f.get("Imports"))
            .and_then(Value::as_array);
        for imp in imports.into_iter().flatten() {
            if let Some(rel) = imp.get("Path").and_then(Value::as_str) {
                let target = root.join(rel);
                if target.exists() {
                    self.load_file(root, &target, items, mobs, depth + 1)?;
                }
            }
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.by_item.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_item.is_empty()
    }

    /// `item_dropratio_adjust`.
    fn adjust(&self, item_id: u32, mob_id: u32, rate_adjust: i64) -> i64 {
        match self.by_item.get(&item_id) {
            Some((ratio, mobs)) if mobs.is_empty() || mobs.contains(&mob_id) => *ratio,
            _ => rate_adjust,
        }
    }
}

/// `mob_drop_adjust`: the base rate scaled by `rate_adjust` (100 = 1x), clamped, truncated.
fn adjust(base: i64, rate_adjust: i64, min: f64, max: f64, logarithmic: bool) -> u32 {
    let mut rate = base as f64;
    if logarithmic && rate_adjust > 0 && rate_adjust != 100 && base > 0 {
        rate =
            rate * (5.0 - rate.log10()).powf((rate_adjust as f64 / 100.0).ln() / 5f64.ln()) + 0.5;
    } else {
        rate = rate * rate_adjust as f64 / 100.0;
    }
    // `cap_value(rate, min, max)` on doubles, then `(uint32)`.
    rate.max(min).min(max) as u32
}

/// One drop after the server's rates, in 1/10000 (100 = 1 %), before player bonuses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropRate {
    pub item_id: u32,
    pub rate: u32,
    pub steal_protected: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MobDrops {
    pub drops: Vec<DropRate>,
    pub mvp_drops: Vec<DropRate>,
}

fn item_of<'a>(items: &'a ItemDb, d: &Drop) -> Option<&'a Item> {
    items.by_aegis(&d.item)
}

/// The drops of a monster as the map server holds them after loading (removed drops are left out).
pub fn mob_drops(mob: &Mob, items: &ItemDb, conf: &DropConf, ratios: &ItemRatios) -> MobDrops {
    let mut out = MobDrops::default();
    for d in &mob.mvp_drops {
        let Some(item) = item_of(items, d) else {
            continue;
        };
        if d.rate == 0 {
            continue;
        }
        let rate_adjust = ratios.adjust(item.id, mob.id, conf.get("item_rate_mvp"));
        if rate_adjust == 0 {
            continue;
        }
        let rate = adjust(
            i64::from(d.rate),
            rate_adjust,
            conf.bound("item_drop_mvp_min"),
            conf.bound("item_drop_mvp_max"),
            conf.logarithmic,
        );
        out.mvp_drops.push(DropRate {
            item_id: item.id,
            rate,
            steal_protected: d.steal_protected,
        });
    }
    let (mvp, boss) = (mob.mvp_mode(), !mob.mvp_mode() && mob.boss_class());
    for d in &mob.drops {
        let Some(item) = item_of(items, d) else {
            continue;
        };
        if d.rate == 0 {
            continue;
        }
        let mut base = i64::from(d.rate);
        if conf.rate_increase && base < 5000 {
            base += 1;
        }
        let (prefix, group) = if mob.treasure() {
            ("item_rate_treasure", "treasure")
        } else {
            match item.kind.to_ascii_lowercase().as_str() {
                "healing" => ("item_rate_heal", "heal"),
                "usable" | "cash" => ("item_rate_use", "use"),
                "weapon" | "armor" | "petarmor" => ("item_rate_equip", "equip"),
                "card" => ("item_rate_card", "card"),
                _ => ("item_rate_common", "common"),
            }
        };
        let key = if group == "treasure" {
            prefix.to_string()
        } else if mvp {
            format!("{prefix}_mvp")
        } else if boss {
            format!("{prefix}_boss")
        } else {
            prefix.to_string()
        };
        let rate_adjust = ratios.adjust(item.id, mob.id, conf.get(&key));
        if rate_adjust == 0 {
            continue;
        }
        let rate = adjust(
            base,
            rate_adjust,
            conf.bound(&format!("item_drop_{group}_min")),
            conf.bound(&format!("item_drop_{group}_max")),
            conf.logarithmic,
        );
        out.drops.push(DropRate {
            item_id: item.id,
            rate,
            steal_protected: d.steal_protected,
        });
    }
    out
}

/// Base, job and MVP experience as the map server holds them after loading (`MobDatabase::parseBodyNode`:
/// `exp * rate / 100` in double, capped at `MAX_EXP`). `MAX_EXP` is `INT64_MAX` for `PACKETVER >= 20170830`, which
/// MidgardCP assumes (older clients cap at `INT32_MAX`).
pub fn mob_exp(mob: &Mob, conf: &DropConf) -> [u64; 3] {
    let scale =
        |exp: u64, rate: i64| (exp as f64 * rate as f64 / 100.0).clamp(0.0, i64::MAX as f64) as u64;
    [
        scale(mob.base_exp, conf.exp_rates[0]),
        scale(mob.job_exp, conf.exp_rates[1]),
        scale(mob.mvp_exp, conf.exp_rates[2]),
    ]
}

/// The chance shown to a player without drop bonuses (`mob_getdroprate` without a source): at most 100 %, at least
/// 0.01 % unless `drop_rate0item`.
pub fn shown_rate(rate: u32, conf: &DropConf) -> u32 {
    let r = rate.min(10_000);
    if conf.rate0item { r } else { r.max(1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_and_logarithmic_like_rathena() {
        // 0.01 % at 25x: 1 * 2500 / 100 = 25.
        assert_eq!(adjust(1, 2500, 1.0, 10000.0, false), 25);
        // Clamped to the maximum (100 %) and the minimum.
        assert_eq!(adjust(5000, 2500, 1.0, 10000.0, false), 10000);
        assert_eq!(adjust(3, 10, 1.0, 10000.0, false), 1);
        // Truncation, not rounding: 7 * 150 / 100 = 10.5 → 10.
        assert_eq!(adjust(7, 150, 1.0, 10000.0, false), 10);
        // Logarithmic (Ishizu-Chan): x * (5 - log10 x) ^ (ln(y/100) / ln 5) + 0.5.
        let want = (100.0 * (5.0f64 - 2.0).powf((10.0f64).ln() / 5f64.ln()) + 0.5) as u32;
        assert_eq!(adjust(100, 1000, 1.0, 10000.0, true), want);
        assert_eq!(adjust(100, 100, 1.0, 10000.0, true), 100, "1x stays linear");
    }
}
