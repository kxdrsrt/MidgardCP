//! Item groups (`db/item_group_db.yml`, rAthena `ItemGroupDatabase`): what boxes and other "open me" items give.
//!
//! Loading follows `ItemGroupDatabase::parseBodyNode` (itemdb.cpp): a group is found by name (`IG_` + name, case-
//! insensitive like script constants); a later definition merges into it: `SubGroups[].Clear` removes a sub group,
//! `List[].Index` overwrites that entry field by field, `List[].Clear: true` removes it; a missing `Algorithm`
//! keeps the old one (new sub groups: `SharedPool`). Entries with an unknown item, or without a rate outside the
//! `All` algorithm, are left out; empty sub groups are dropped (`loadingFinished`).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use midgard_core::GameMode;
use serde_json::{Map, Value};

use crate::db::{DbError, load_db_keyed, merge};
use crate::item::ItemDb;

/// `MAX_AMOUNT` (mmo.hpp).
const MAX_AMOUNT: u64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algorithm {
    /// One entry, chance `rate / total`; the chances stay the same.
    Random,
    /// Every entry.
    All,
    /// One entry; `rate` is the number of copies in a pool that refills when empty, so over a full cycle the share
    /// is `rate / total` too.
    SharedPool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupEntry {
    pub item_id: u32,
    /// 0 with `All`.
    pub rate: u32,
    pub amount: u32,
    pub announced: bool,
    /// Rental time in minutes (0 = permanent).
    pub duration: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubGroup {
    pub id: u16,
    pub algorithm: Algorithm,
    pub entries: Vec<GroupEntry>,
}

impl SubGroup {
    /// Chance (0–1) that an entry is the one taken from this sub group; `None` = every entry is given (`All` with
    /// `getgroupitem`). `all_given` says whether the command gives every entry of an `All` sub group. Exact rather
    /// than in 1/10000: big groups (BLUEBOX: 1 022 entries, total rate 8 327) would lose more than 1 % to rounding.
    pub fn chance(&self, entry: &GroupEntry, all_given: bool) -> Option<f64> {
        match self.algorithm {
            Algorithm::All if all_given => None,
            Algorithm::All => Some(1.0 / self.entries.len() as f64),
            Algorithm::Random | Algorithm::SharedPool => {
                let total: u64 = self.entries.iter().map(|e| u64::from(e.rate)).sum();
                Some(if total == 0 {
                    0.0
                } else {
                    f64::from(entry.rate) / total as f64
                })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemGroup {
    /// As written in the first definition (without `IG_`).
    pub name: String,
    /// By sub group number.
    pub subgroups: Vec<SubGroup>,
}

#[derive(Debug, Clone, Default)]
pub struct ItemGroups {
    pub groups: Vec<ItemGroup>,
    by_name: HashMap<String, usize>,
}

impl ItemGroups {
    /// `db/item_group_db.yml` with its imports; a realm without the file has no groups.
    pub fn load(root: &Path, mode: GameMode, items: &ItemDb) -> Result<Self, DbError> {
        if !root.join("db/item_group_db.yml").exists() {
            return Ok(Self::default());
        }
        let names: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let key = |node: &Value| {
            let name = node.get("Group")?.as_str()?.trim().to_ascii_uppercase();
            let mut names = names.borrow_mut();
            let at = names.iter().position(|n| *n == name).unwrap_or_else(|| {
                names.push(name);
                names.len() - 1
            });
            Some(at as u64)
        };
        let raw = load_db_keyed(
            root,
            "db/item_group_db.yml",
            "Group",
            &key,
            mode,
            &merge_group,
        )?;
        Ok(Self::from_raw(raw.entries.into_values(), items))
    }

    fn from_raw(raw: impl Iterator<Item = Value>, items: &ItemDb) -> Self {
        let mut out = Self::default();
        for g in raw {
            let name = g
                .get("Group")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let mut subgroups = Vec::new();
            for (id, sub) in g
                .get("Sub")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                let Ok(id) = id.parse::<u16>() else { continue };
                let algorithm = match sub
                    .get("Algorithm")
                    .and_then(Value::as_str)
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("random") => Algorithm::Random,
                    Some("all") => Algorithm::All,
                    _ => Algorithm::SharedPool,
                };
                let mut list: Vec<(u64, &Value)> = sub
                    .get("List")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .filter_map(|(i, e)| Some((i.parse().ok()?, e)))
                    .collect();
                list.sort_by_key(|(i, _)| *i);
                let entries: Vec<GroupEntry> = list
                    .into_iter()
                    .filter_map(|(_, e)| {
                        let item = items.by_aegis(e.get("Item")?.as_str()?)?;
                        let rate = e
                            .get("Rate")
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                            .min(u64::from(u16::MAX));
                        let rate = if algorithm == Algorithm::All { 0 } else { rate };
                        if algorithm != Algorithm::All && rate == 0 {
                            return None;
                        }
                        Some(GroupEntry {
                            item_id: item.id,
                            rate: rate as u32,
                            amount: e
                                .get("Amount")
                                .and_then(Value::as_u64)
                                .unwrap_or(1)
                                .clamp(1, MAX_AMOUNT) as u32,
                            announced: e.get("Announced").and_then(Value::as_bool).unwrap_or(false),
                            duration: e.get("Duration").and_then(Value::as_u64).unwrap_or(0) as u32,
                        })
                    })
                    .collect();
                if !entries.is_empty() {
                    subgroups.push(SubGroup {
                        id,
                        algorithm,
                        entries,
                    });
                }
            }
            subgroups.sort_by_key(|s| s.id);
            out.by_name
                .insert(name.to_ascii_uppercase(), out.groups.len());
            out.groups.push(ItemGroup { name, subgroups });
        }
        out
    }

    /// By name, with or without `IG_`, any case.
    pub fn get(&self, name: &str) -> Option<&ItemGroup> {
        let upper = name.trim().to_ascii_uppercase();
        let upper = upper.strip_prefix("IG_").unwrap_or(&upper);
        self.by_name.get(upper).map(|&i| &self.groups[i])
    }

    pub fn len(&self) -> usize {
        self.groups.len()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
}

/// Normalised form: `{ "Group": name, "Sub": { "<n>": { "Algorithm": …, "List": { "<index>": entry } } } }`.
fn merge_group(dst: &mut Value, src: Value) {
    let Value::Object(dst) = dst else { return };
    if !dst.contains_key("Group")
        && let Some(name) = src.get("Group")
    {
        dst.insert("Group".into(), name.clone());
    }
    let subs = dst
        .entry("Sub")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .expect("object");
    for sub in src
        .get("SubGroups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(clear) = sub.get("Clear").and_then(Value::as_u64) {
            subs.remove(&clear.to_string());
            continue;
        }
        let (Some(id), Some(list)) = (
            sub.get("SubGroup").and_then(Value::as_u64),
            sub.get("List").and_then(Value::as_array),
        ) else {
            continue;
        };
        let target = subs
            .entry(id.to_string())
            .or_insert_with(|| serde_json::json!({ "Algorithm": "SharedPool", "List": {} }));
        if let Some(a) = sub.get("Algorithm") {
            target["Algorithm"] = a.clone();
        }
        let entries = target["List"].as_object_mut().expect("object");
        for e in list {
            let Some(index) = e.get("Index").and_then(Value::as_u64) else {
                continue;
            };
            let key = index.to_string();
            if e.get("Clear").and_then(Value::as_bool) == Some(true) {
                entries.remove(&key);
                continue;
            }
            match entries.get_mut(&key) {
                Some(old) => merge(old, e.clone()),
                None if e.get("Item").is_some() => {
                    entries.insert(key, e.clone());
                }
                None => {}
            }
        }
    }
}

/// How an item script uses a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupUse {
    /// Group name as written after `IG_`.
    pub group: String,
    /// `getgroupitem` gives one entry of every sub group (all of an `All` one); `getrandgroupitem` and
    /// `groupranditem` take one entry of a single sub group.
    pub subgroup: Option<u16>,
}

/// Group commands in an item script, in order (`getgroupitem(IG_x)`, `getrandgroupitem(IG_x{,amount{,sub}})`,
/// `groupranditem(IG_x{,sub})`, with or without parentheses). A non-literal sub group counts as the default 1.
pub fn group_uses(script: &str) -> Vec<GroupUse> {
    let script = strip_comments(script);
    let script = script.as_str();
    let lower = script.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while at < lower.len() {
        let rest = &lower[at..];
        let Some((pos, cmd)) = ["getrandgroupitem", "groupranditem", "getgroupitem"]
            .iter()
            .filter_map(|c| rest.find(c).map(|p| (p, *c)))
            .min_by_key(|(p, _)| *p)
        else {
            break;
        };
        let start = at + pos + cmd.len();
        at = start;
        // Not part of a longer word (e.g. `getgroupitems`).
        if lower[..at - cmd.len()]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            continue;
        }
        let args_start = lower[start..]
            .trim_start()
            .trim_start_matches('(')
            .trim_start();
        let offset = lower.len() - args_start.len();
        let end = args_start.find([')', ';']).unwrap_or(args_start.len());
        let args: Vec<&str> = script[offset..offset + end]
            .split(',')
            .map(str::trim)
            .collect();
        let Some(group) = args[0]
            .get(..3)
            .filter(|p| p.eq_ignore_ascii_case("IG_"))
            .map(|_| &args[0][3..])
        else {
            continue;
        };
        if group.is_empty() || !group.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let sub_arg = match cmd {
            "getgroupitem" => None,
            "getrandgroupitem" => Some(args.get(2)),
            _ => Some(args.get(1)),
        };
        out.push(GroupUse {
            group: group.to_string(),
            subgroup: sub_arg.map(|a| a.and_then(|s| s.parse().ok()).unwrap_or(1)),
        });
    }
    out
}

/// rAthena script comments (`// …` to the end of the line, `/* … */`) become spaces; strings are kept as they are.
fn strip_comments(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    let mut chars = script.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut prev = ' ';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
                out.push(' ');
            }
            _ => out.push(c),
        }
    }
    out
}

/// Reverse index: item id → (box item id, best chance 0–1 or `None` = always).
pub fn found_in(items: &ItemDb, groups: &ItemGroups) -> HashMap<u32, Vec<(u32, Option<f64>)>> {
    let mut best: HashMap<u32, BTreeMap<u32, Option<f64>>> = HashMap::new();
    for item in &items.items {
        for u in item.script.as_deref().map(group_uses).unwrap_or_default() {
            let Some(g) = groups.get(&u.group) else {
                continue;
            };
            for sub in g
                .subgroups
                .iter()
                .filter(|s| u.subgroup.is_none_or(|n| n == s.id))
            {
                for e in &sub.entries {
                    let chance = sub.chance(e, u.subgroup.is_none());
                    let slot = best
                        .entry(e.item_id)
                        .or_default()
                        .entry(item.id)
                        .or_insert(Some(0.0));
                    *slot = match (*slot, chance) {
                        (None, _) | (_, None) => None,
                        (Some(a), Some(b)) => Some(a.max(b)),
                    };
                }
            }
        }
    }
    best.into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use serde_json::json;

    fn items() -> ItemDb {
        let mut db = Db::default();
        for (id, aegis, script) in [
            (501, "Red_Potion", None),
            (502, "Orange_Potion", None),
            (909, "Jellopy", None),
            (603, "Old_Blue_Box", Some("getgroupitem(IG_BlueBox);")),
            (
                617,
                "Old_Violet_Box",
                Some("getrandgroupitem IG_BlueBox,1,2;"),
            ),
        ] {
            db.entries
                .insert(id, json!({"Id": id, "AegisName": aegis, "Script": script}));
        }
        ItemDb::from_db(db).unwrap()
    }

    fn load(defs: &[Value]) -> ItemGroups {
        let mut merged = json!({});
        for d in defs {
            merge_group(&mut merged, d.clone());
        }
        ItemGroups::from_raw(std::iter::once(merged), &items())
    }

    #[test]
    fn merge_like_rathena_and_chances() {
        let base = json!({"Group": "BlueBox", "SubGroups": [
            {"SubGroup": 0, "Algorithm": "All", "List": [{"Index": 0, "Item": "Jellopy", "Rate": 5}]},
            {"SubGroup": 1, "List": [
                {"Index": 0, "Item": "Red_Potion", "Rate": 5},
                {"Index": 1, "Item": "Orange_Potion", "Rate": 1},
                {"Index": 2, "Item": "No_Such_Item", "Rate": 9},
                {"Index": 3, "Item": "Jellopy"}]},
            {"SubGroup": 2, "Algorithm": "Random", "List": [{"Index": 0, "Item": "Jellopy", "Rate": 3}]}]});
        let import = json!({"Group": "BLUEBOX", "SubGroups": [
            {"Clear": 2},
            {"SubGroup": 1, "List": [{"Index": 1, "Rate": 3, "Amount": 2}, {"Index": 0, "Clear": true}, {"Index": 4, "Item": "Jellopy", "Rate": 1}]}]});
        let g = load(&[base, import]);
        let g = g.get("ig_bluebox").unwrap();
        assert_eq!(
            g.subgroups.iter().map(|s| s.id).collect::<Vec<_>>(),
            [0, 1],
            "sub group 2 cleared"
        );
        let all = &g.subgroups[0];
        assert_eq!(
            (all.algorithm, all.entries[0].rate),
            (Algorithm::All, 0),
            "All has no rate"
        );
        assert_eq!(all.chance(&all.entries[0], true), None);
        let one = &g.subgroups[1];
        assert_eq!(one.algorithm, Algorithm::SharedPool, "default algorithm");
        let got: Vec<_> = one
            .entries
            .iter()
            .map(|e| (e.item_id, e.rate, e.amount))
            .collect();
        assert_eq!(
            got,
            [(502, 3, 2), (909, 1, 1)],
            "index 0 cleared, unknown item and rate 0 left out, 1 updated"
        );
        assert_eq!(one.chance(&one.entries[0], true), Some(0.75));
    }

    #[test]
    fn group_commands_in_scripts() {
        assert_eq!(
            group_uses("getgroupitem(IG_BlueBox);"),
            [GroupUse {
                group: "BlueBox".into(),
                subgroup: None
            }]
        );
        assert_eq!(
            group_uses("if (rand(2)) getrandgroupitem IG_Food, 1, 2; else groupranditem(IG_Gift);"),
            [
                GroupUse {
                    group: "Food".into(),
                    subgroup: Some(2)
                },
                GroupUse {
                    group: "Gift".into(),
                    subgroup: Some(1)
                }
            ]
        );
        assert!(
            group_uses("getgroupitem(.@g); getitem 501,1;").is_empty(),
            "not a constant"
        );
        assert!(
            group_uses(
                "/*getgroupitem(IG_A);*/ // getgroupitem(IG_B);\n mes \"a // b\"; getgroupitem(IG_C);"
            ) == [GroupUse {
                group: "C".into(),
                subgroup: None
            }],
            "comments; `//` inside a string is not one"
        );

        let groups = load(&[json!({"Group": "BlueBox", "SubGroups": [
            {"SubGroup": 1, "List": [{"Index": 0, "Item": "Red_Potion", "Rate": 1}, {"Index": 1, "Item": "Jellopy", "Rate": 3}]},
            {"SubGroup": 2, "Algorithm": "All", "List": [{"Index": 0, "Item": "Orange_Potion"}]}]})]);
        let f = found_in(&items(), &groups);
        assert_eq!(f[&501], [(603, Some(0.25))]);
        assert_eq!(
            f[&502],
            [(603, None), (617, Some(1.0))],
            "getgroupitem gives all of an All sub group; sub group 2 only once"
        );
    }
}
