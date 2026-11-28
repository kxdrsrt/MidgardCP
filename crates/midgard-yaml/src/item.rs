use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::db::{Db, DbError, DbSource, lenient, load_db};
use midgard_core::GameMode;
use serde::Deserialize;

/// The item fields MidgardCP uses (rAthena `ITEM_DB`, version 3). Other fields are not kept.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Item {
    pub id: u32,
    #[serde(default)]
    pub aegis_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_type", rename = "Type")]
    pub kind: String,
    #[serde(default)]
    pub sub_type: Option<String>,
    #[serde(default)]
    pub buy: Option<u32>,
    #[serde(default)]
    pub sell: Option<u32>,
    #[serde(default)]
    pub weight: u32,
    #[serde(default)]
    pub slots: u8,
    #[serde(default)]
    pub refineable: bool,
    #[serde(default)]
    pub view: Option<u32>,
    #[serde(default)]
    pub locations: Option<HashMap<String, bool>>,
    #[serde(default)]
    pub equip_level_min: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub equip_level_max: Option<u32>,
    /// `All: true` plus exceptions, or single jobs.
    #[serde(default, deserialize_with = "lenient::flags")]
    pub jobs: BTreeMap<String, bool>,
    #[serde(default, deserialize_with = "lenient::string")]
    pub gender: Option<String>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub weapon_level: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub armor_level: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub attack: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub magic_attack: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub defense: Option<u32>,
    #[serde(default, deserialize_with = "lenient::u32")]
    pub range: Option<u32>,
    #[serde(default)]
    pub script: Option<String>,
}

fn default_type() -> String {
    "Etc".into()
}

impl Item {
    /// rAthena: a missing `Buy` is twice `Sell`, a missing `Sell` is half of `Buy`.
    pub fn buy_price(&self) -> u32 {
        self.buy
            .unwrap_or_else(|| self.sell.unwrap_or(0).saturating_mul(2))
    }

    pub fn sell_price(&self) -> u32 {
        self.sell.unwrap_or_else(|| self.buy.unwrap_or(0) / 2)
    }

    /// Equipment, pet eggs and pet armour cannot stack (one row per item in the game tables).
    pub fn stackable(&self) -> bool {
        !matches!(
            self.kind.to_ascii_lowercase().as_str(),
            "weapon" | "armor" | "petegg" | "petarmor" | "shadowgear"
        )
    }
}

/// Items of one realm with a lookup by AegisName (case-insensitive, like rAthena's item search).
#[derive(Debug, Clone)]
pub struct ItemDb {
    pub source: DbSource,
    pub items: Vec<Item>,
    by_id: HashMap<u32, usize>,
    by_aegis: HashMap<String, usize>,
}

impl ItemDb {
    pub fn load(root: &Path, mode: GameMode) -> Result<Self, DbError> {
        let raw = load_db(root, "db/item_db.yml", "Id", mode)?;
        Self::from_db(raw)
    }

    pub fn from_db(mut raw: Db) -> Result<Self, DbError> {
        let mut items = Vec::with_capacity(raw.entries.len());
        for (id, v) in std::mem::take(&mut raw.entries) {
            let item: Item = serde_json::from_value(v).map_err(|e| DbError::Shape {
                path: "db/item_db.yml".into(),
                message: format!("item {id}: {e}"),
            })?;
            items.push(item);
        }
        let by_id = items.iter().enumerate().map(|(i, it)| (it.id, i)).collect();
        let by_aegis = items
            .iter()
            .enumerate()
            .map(|(i, it)| (it.aegis_name.to_ascii_lowercase(), i))
            .collect();
        Ok(Self {
            source: raw.into_source(),
            items,
            by_id,
            by_aegis,
        })
    }

    pub fn get(&self, id: u32) -> Option<&Item> {
        self.by_id.get(&id).map(|&i| &self.items[i])
    }

    pub fn by_aegis(&self, name: &str) -> Option<&Item> {
        self.by_aegis
            .get(&name.to_ascii_lowercase())
            .map(|&i| &self.items[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prices_and_stacking_follow_rathena_defaults() {
        let it: Item = serde_json::from_value(
            json!({"Id": 1201, "AegisName": "Knife", "Type": "Weapon", "Sell": 25}),
        )
        .unwrap();
        assert_eq!((it.buy_price(), it.sell_price()), (50, 25));
        assert!(!it.stackable());
        let etc: Item = serde_json::from_value(json!({"Id": 909, "Buy": 6})).unwrap();
        assert_eq!((etc.kind.as_str(), etc.sell_price()), ("Etc", 3));
        assert!(etc.stackable());
    }

    #[test]
    fn odd_detail_values_count_as_missing_instead_of_dropping_the_item() {
        let it: Item = serde_json::from_value(json!({
            "Id": 1201, "Type": "Weapon", "Attack": "17", "Range": -1, "WeaponLevel": 1,
            "Jobs": {"All": true, "Novice": "no"}, "Gender": 1,
        }))
        .unwrap();
        assert_eq!(
            (it.attack, it.range, it.weapon_level),
            (None, None, Some(1))
        );
        assert_eq!(it.jobs, BTreeMap::from([("All".to_string(), true)]));
        assert_eq!(it.gender, None);
    }
}
