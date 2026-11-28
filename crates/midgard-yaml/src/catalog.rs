//! Everything the item and monster pages need from one realm, loaded once and searched in memory: items, monsters,
//! their drops after the server's rates, and the reverse index "which monsters drop this item".

use std::collections::HashMap;
use std::path::Path;

use midgard_core::GameMode;

use crate::db::DbError;
use crate::drops::{DropConf, ItemRatios, MobDrops, mob_drops, mob_exp};
use crate::groups::{ItemGroups, found_in};
use crate::item::{Item, ItemDb};
use crate::mob::{Mob, MobDb};
use crate::spawns::Spawns;

/// A monster that drops an item, at the server's rate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DroppedBy {
    pub mob_id: u32,
    /// 1/10000 after the server's rates, before player bonuses (see [`crate::drops::shown_rate`]).
    pub rate: u32,
    /// From the MVP reward list (goes to the MVP's killer), not the normal drops.
    pub mvp: bool,
    pub steal_protected: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MobFilter<'a> {
    pub mvp: bool,
    pub race: Option<&'a str>,
    pub element: Option<&'a str>,
    pub size: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub struct GameData {
    pub mode: GameMode,
    pub items: ItemDb,
    pub mobs: MobDb,
    pub conf: DropConf,
    pub ratios: ItemRatios,
    pub groups: ItemGroups,
    pub spawns: Spawns,
    /// Castle maps behind the bits of Euphy's `$WOE_CONTROL` (`None`: no such controller loaded).
    pub woe_castles: Option<Vec<String>>,
    drops: HashMap<u32, MobDrops>,
    /// Item → boxes that can give it (best chance, `None` = always).
    found_in: HashMap<u32, Vec<(u32, Option<f64>)>>,
    dropped_by: HashMap<u32, Vec<DroppedBy>>,
    /// Lower-case `name`/`AegisName` per entry, same order as `items.items` / `mobs.mobs`.
    item_keys: Vec<(String, String)>,
    mob_keys: Vec<(String, String)>,
}

impl GameData {
    pub fn load(root: &Path, mode: GameMode) -> Result<Self, DbError> {
        let items = ItemDb::load(root, mode)?;
        let mobs = MobDb::load(root, mode)?;
        let conf = DropConf::read(root);
        let ratios = ItemRatios::load(root, &items, &mobs)?;
        let groups = ItemGroups::load(root, mode, &items)?;
        let spawns = Spawns::load(root, mode, &mobs);
        let mut d = Self::build(mode, items, mobs, conf, ratios).with_groups(groups);
        d.woe_castles = crate::woe::controller_castles(root, &spawns.files, mode);
        d.spawns = spawns;
        Ok(d)
    }

    pub fn with_groups(mut self, groups: ItemGroups) -> Self {
        self.found_in = found_in(&self.items, &groups);
        self.groups = groups;
        self
    }

    /// Boxes (item ids) that can give `item_id`, with the best chance 0–1 (`None` = always).
    pub fn found_in(&self, item_id: u32) -> &[(u32, Option<f64>)] {
        self.found_in.get(&item_id).map_or(&[], Vec::as_slice)
    }

    pub fn build(
        mode: GameMode,
        items: ItemDb,
        mobs: MobDb,
        conf: DropConf,
        ratios: ItemRatios,
    ) -> Self {
        let mut drops = HashMap::with_capacity(mobs.mobs.len());
        let mut dropped_by: HashMap<u32, Vec<DroppedBy>> = HashMap::new();
        for mob in &mobs.mobs {
            let d = mob_drops(mob, &items, &conf, &ratios);
            for (list, mvp) in [(&d.drops, false), (&d.mvp_drops, true)] {
                for x in list {
                    dropped_by.entry(x.item_id).or_default().push(DroppedBy {
                        mob_id: mob.id,
                        rate: x.rate,
                        mvp,
                        steal_protected: x.steal_protected,
                    });
                }
            }
            drops.insert(mob.id, d);
        }
        for list in dropped_by.values_mut() {
            list.sort_by(|a, b| b.rate.cmp(&a.rate).then(a.mob_id.cmp(&b.mob_id)));
        }
        let key = |name: &str, aegis: &str| (name.to_lowercase(), aegis.to_ascii_lowercase());
        let item_keys = items
            .items
            .iter()
            .map(|i| key(&i.name, &i.aegis_name))
            .collect();
        let mob_keys = mobs
            .mobs
            .iter()
            .map(|m| key(&m.name, &m.aegis_name))
            .collect();
        Self {
            mode,
            items,
            mobs,
            conf,
            ratios,
            groups: ItemGroups::default(),
            spawns: Spawns::default(),
            woe_castles: None,
            drops,
            found_in: HashMap::new(),
            dropped_by,
            item_keys,
            mob_keys,
        }
    }

    pub fn mob_drops(&self, mob_id: u32) -> Option<&MobDrops> {
        self.drops.get(&mob_id)
    }

    /// Highest rate first.
    pub fn dropped_by(&self, item_id: u32) -> &[DroppedBy] {
        self.dropped_by.get(&item_id).map_or(&[], Vec::as_slice)
    }

    /// Base, job and MVP experience after the server's rates.
    pub fn mob_exp(&self, mob: &Mob) -> [u64; 3] {
        mob_exp(mob, &self.conf)
    }

    /// Items whose id, name or AegisName matches `q` (an empty `q` matches all), optionally of one `Type`.
    /// Best match first: exact id, exact name, name prefix, the rest; then by id.
    pub fn search_items(&self, q: &str, kind: Option<&str>) -> Vec<&Item> {
        let q = Needle::new(q);
        let hits = self
            .items
            .items
            .iter()
            .zip(&self.item_keys)
            .filter(|(i, _)| kind.is_none_or(|k| i.kind.eq_ignore_ascii_case(k)))
            .filter_map(|(i, k)| rank(&q, i.id, k).map(|r| (r, i.id, i)));
        sorted(hits)
    }

    pub fn search_mobs(&self, q: &str, f: &MobFilter) -> Vec<&Mob> {
        let q = Needle::new(q);
        let is = |v: &Option<String>, want: Option<&str>, default: &str| {
            want.is_none_or(|w| v.as_deref().unwrap_or(default).eq_ignore_ascii_case(w))
        };
        let hits = self
            .mobs
            .mobs
            .iter()
            .zip(&self.mob_keys)
            .filter(|(m, _)| !f.mvp || m.is_mvp())
            .filter(|(m, _)| {
                is(&m.race, f.race, "Formless") && is(&m.element, f.element, "Neutral")
            })
            .filter(|(m, _)| is(&m.size, f.size, "Small"))
            .filter_map(|(m, k)| rank(&q, m.id, k).map(|r| (r, m.id, m)));
        sorted(hits)
    }
}

/// The search text, prepared once per search instead of once per entry.
struct Needle {
    text: String,
    id: Option<u32>,
}

impl Needle {
    fn new(q: &str) -> Self {
        let q = q.trim();
        Self {
            text: q.to_lowercase(),
            id: q.parse().ok(),
        }
    }
}

/// Lower is better: exact id, then exact / prefix / part of the name, each before the same match on the AegisName
/// only (players search by the shown name; `Tassel` is `Sword_Tassel` internally). `None` = no match.
fn rank(q: &Needle, id: u32, (name, aegis): &(String, String)) -> Option<u8> {
    let text = q.text.as_str();
    if text.is_empty() || q.id == Some(id) {
        return Some(0);
    }
    [
        name == text,
        aegis == text,
        name.starts_with(text),
        aegis.starts_with(text),
        name.contains(text),
        aegis.contains(text),
    ]
    .iter()
    .position(|&hit| hit)
    .map(|i| i as u8 + 1)
}

fn sorted<'a, T>(hits: impl Iterator<Item = (u8, u32, &'a T)>) -> Vec<&'a T> {
    let mut v: Vec<_> = hits.collect();
    v.sort_by_key(|&(r, id, _)| (r, id));
    v.into_iter().map(|(_, _, x)| x).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use serde_json::json;

    fn data() -> GameData {
        let mut items = Db::default();
        for (id, aegis, name, kind) in [
            (909, "Jellopy", "Jellopy", "Etc"),
            (4001, "Poring_Card", "Poring Card", "Card"),
            (501, "Red_Potion", "Red Potion", "Healing"),
            (1202, "Knife_", "Knife", "Weapon"),
            (7301, "Sword_Tassel", "Tassel", "Etc"),
            (13031, "Swordbreaker_", "Swordbreaker", "Weapon"),
        ] {
            items.entries.insert(
                id,
                json!({"Id": id, "AegisName": aegis, "Name": name, "Type": kind}),
            );
        }
        let mut mobs = Db::default();
        mobs.entries.insert(
            1002,
            json!({"Id": 1002, "AegisName": "PORING", "Name": "Poring", "BaseExp": 2,
            "Drops": [{"Item": "Jellopy", "Rate": 7000}, {"Item": "Poring_Card", "Rate": 1}]}),
        );
        mobs.entries.insert(
            1113,
            json!({"Id": 1113, "AegisName": "DROPS", "Name": "Drops", "Element": "Fire",
            "Drops": [{"Item": "Jellopy", "Rate": 9000}]}),
        );
        mobs.entries.insert(
            1038,
            json!({"Id": 1038, "AegisName": "OSIRIS", "Name": "Osiris", "Class": "Boss",
            "Modes": {"Mvp": true}, "MvpDrops": [{"Item": "Red_Potion", "Rate": 5000}]}),
        );
        let items = ItemDb::from_db(items).unwrap();
        let mobs = MobDb::from_db(mobs).unwrap();
        let mut conf = crate::conf::Conf::default();
        conf.set("item_rate_common", "200");
        conf.set("base_exp_rate", "1000");
        GameData::build(
            GameMode::Renewal,
            items,
            mobs,
            DropConf::from_conf(&conf),
            ItemRatios::default(),
        )
    }

    #[test]
    fn reverse_drops_and_ranked_search() {
        let d = data();
        let by: Vec<_> = d
            .dropped_by(909)
            .iter()
            .map(|x| (x.mob_id, x.rate))
            .collect();
        assert_eq!(
            by,
            [(1002, 10000), (1113, 10000)],
            "7000 and 9000 at 2x, capped at 100 %"
        );
        assert!(d.dropped_by(501)[0].mvp, "MVP reward list");
        assert!(d.dropped_by(1202).is_empty());

        let names = |v: Vec<&Item>| v.iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(
            names(d.search_items("poring", None)),
            [4001],
            "prefix of the name"
        );
        assert_eq!(names(d.search_items("knife_", None)), [1202], "AegisName");
        assert_eq!(
            names(d.search_items("sword", None)),
            [13031, 7301],
            "a name match before an AegisName-only match"
        );
        assert_eq!(names(d.search_items("501", None)), [501], "id");
        assert_eq!(
            names(d.search_items("", Some("card"))),
            [4001],
            "type filter"
        );
        assert_eq!(d.search_items("", None).len(), 6);

        let ids = |v: Vec<&Mob>| v.iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(
            ids(d.search_mobs(
                "",
                &MobFilter {
                    mvp: true,
                    ..Default::default()
                }
            )),
            [1038]
        );
        assert_eq!(
            ids(d.search_mobs(
                "",
                &MobFilter {
                    element: Some("neutral"),
                    ..Default::default()
                }
            )),
            [1002, 1038],
            "missing Element = Neutral"
        );
        assert_eq!(d.mob_exp(d.mobs.get(1002).unwrap())[0], 20);
    }
}
