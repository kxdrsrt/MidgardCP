use std::collections::HashMap;
use std::path::Path;

use midgard_core::GameMode;
use serde::Deserialize;

use serde_json::Value;

use crate::db::{Db, DbError, DbSource, lenient, load_db_with, merge};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Drop {
    /// AegisName of the item.
    pub item: String,
    /// Base rate in 1/10000 before server rates.
    pub rate: u32,
    #[serde(default)]
    pub steal_protected: bool,
    #[serde(default)]
    pub random_option_group: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Mob {
    pub id: u32,
    #[serde(default)]
    pub aegis_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "one")]
    pub level: u32,
    #[serde(default = "one")]
    pub hp: u32,
    #[serde(default)]
    pub base_exp: u64,
    #[serde(default)]
    pub job_exp: u64,
    #[serde(default)]
    pub mvp_exp: u64,
    #[serde(default)]
    pub race: Option<String>,
    #[serde(default)]
    pub element: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub class: Option<String>,
    #[serde(default)]
    pub drops: Vec<Drop>,
    #[serde(default)]
    pub mvp_drops: Vec<Drop>,
    /// `Modes` (e.g. `Mvp: true`); rAthena's MVP flag comes only from here.
    #[serde(default)]
    pub modes: HashMap<String, bool>,
    /// `RaceGroups` (e.g. `Treasure: true` for treasure chests).
    #[serde(default)]
    pub race_groups: HashMap<String, bool>,
    /// Detail-page fields; `None` = not set (the page shows rAthena's default from `doc/mob_db.txt`).
    #[serde(default, deserialize_with = "lenient::u32")]
    pub element_level: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub sp: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub attack: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub attack2: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub defense: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub magic_defense: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub str: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub agi: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub vit: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub int: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub dex: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub luk: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub attack_range: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub skill_range: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub chase_range: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub walk_speed: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub attack_delay: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub attack_motion: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub damage_motion: Option<u32>,
}

fn one() -> u32 {
    1
}

impl Mob {
    pub fn is_mvp(&self) -> bool {
        self.mvp_exp > 0 || !self.mvp_drops.is_empty()
    }

    fn flag(map: &HashMap<String, bool>, name: &str) -> bool {
        map.iter().any(|(k, &v)| v && k.eq_ignore_ascii_case(name))
    }

    /// rAthena's `BOSSTYPE_MVP`: the `Mvp` mode (not the MVP experience).
    pub fn mvp_mode(&self) -> bool {
        Self::flag(&self.modes, "Mvp")
    }

    /// rAthena's `BOSSTYPE_MINIBOSS`: class `Boss` without the `Mvp` mode.
    pub fn boss_class(&self) -> bool {
        self.class
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case("Boss"))
    }

    pub fn treasure(&self) -> bool {
        Self::flag(&self.race_groups, "Treasure")
    }
}

#[derive(Debug, Clone)]
pub struct MobDb {
    pub source: DbSource,
    pub mobs: Vec<Mob>,
    by_id: HashMap<u32, usize>,
    by_aegis: HashMap<String, usize>,
}

impl MobDb {
    pub fn load(root: &Path, mode: GameMode) -> Result<Self, DbError> {
        Self::from_db(load_db_with(root, "db/mob_db.yml", "Id", mode, &merge_mob)?)
    }

    pub fn from_db(mut raw: Db) -> Result<Self, DbError> {
        let mut mobs = Vec::with_capacity(raw.entries.len());
        for (id, v) in std::mem::take(&mut raw.entries) {
            let mob: Mob = serde_json::from_value(v).map_err(|e| DbError::Shape {
                path: "db/mob_db.yml".into(),
                message: format!("monster {id}: {e}"),
            })?;
            mobs.push(mob);
        }
        let by_id = mobs.iter().enumerate().map(|(i, m)| (m.id, i)).collect();
        let by_aegis = mobs
            .iter()
            .enumerate()
            .map(|(i, m)| (m.aegis_name.to_ascii_lowercase(), i))
            .collect();
        Ok(Self {
            source: raw.into_source(),
            mobs,
            by_id,
            by_aegis,
        })
    }

    pub fn get(&self, id: u32) -> Option<&Mob> {
        self.by_id.get(&id).map(|&i| &self.mobs[i])
    }

    pub fn by_aegis(&self, name: &str) -> Option<&Mob> {
        self.by_aegis
            .get(&name.to_ascii_lowercase())
            .map(|&i| &self.mobs[i])
    }
}

/// `MAX_MOB_DROP` / `MAX_MVP_DROP` (mob.hpp).
const MAX_DROPS: usize = 10;
const MAX_MVP_DROPS: usize = 3;

/// rAthena's `mob_db` rule: `Drops` and `MvpDrops` are not replaced as a whole. An entry with `Index` overwrites
/// that slot (or adds the next one; a gap is ignored), an entry without `Index` is appended while there is room
/// (`MobDatabase::parseDropNode`). Everything else follows the generic rule.
pub fn merge_mob(dst: &mut Value, src: Value) {
    let Value::Object(src) = src else {
        *dst = src;
        return;
    };
    if !dst.is_object() {
        *dst = Value::Object(serde_json::Map::new());
    }
    let Value::Object(d) = dst else {
        unreachable!()
    };
    for (k, v) in src {
        let max = match k.as_str() {
            "Drops" => MAX_DROPS,
            "MvpDrops" => MAX_MVP_DROPS,
            _ => {
                match d.get_mut(&k) {
                    Some(old) => merge(old, v),
                    None => {
                        d.insert(k, v);
                    }
                }
                continue;
            }
        };
        let list = d.entry(k).or_insert_with(|| Value::Array(Vec::new()));
        if !list.is_array() {
            *list = Value::Array(Vec::new());
        }
        let Value::Array(list) = list else {
            unreachable!()
        };
        for entry in v.as_array().into_iter().flatten() {
            match entry
                .get("Index")
                .and_then(Value::as_u64)
                .map(|i| i as usize)
            {
                Some(i) if i >= max || i > list.len() => {}
                Some(i) if i == list.len() => list.push(entry.clone()),
                Some(i) => list[i] = entry.clone(),
                None if list.len() < max => list.push(entry.clone()),
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::merge_mob;

    #[test]
    fn drops_with_index_overwrite_slots_like_rathena() {
        let mut m = json!({});
        merge_mob(
            &mut m,
            json!({ "Id": 1751, "Name": "Randgris", "Drops": [
            { "Item": "A", "Rate": 1 }, { "Item": "B", "Rate": 2 }, { "Item": "C", "Rate": 3 } ] }),
        );
        merge_mob(
            &mut m,
            json!({ "Id": 1751, "Drops": [
            { "Index": 1, "Item": "X", "Rate": 9 },
            { "Index": 3, "Item": "D", "Rate": 4 },
            { "Index": 7, "Item": "gap", "Rate": 5 },
            { "Item": "E", "Rate": 6 } ] }),
        );
        let items: Vec<&str> = m["Drops"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["Item"].as_str().unwrap())
            .collect();
        assert_eq!(items, ["A", "X", "C", "D", "E"]);
        assert_eq!(m["Name"], "Randgris", "other fields keep the generic rule");
        merge_mob(
            &mut m,
            json!({ "MvpDrops": [{ "Item": "1" }, { "Item": "2" }, { "Item": "3" }, { "Item": "4" }] }),
        );
        assert_eq!(m["MvpDrops"].as_array().unwrap().len(), 3, "MAX_MVP_DROP");
    }
}
