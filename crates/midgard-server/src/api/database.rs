//! Item and monster database per realm (docs/05-features.md): search, details, drops at the server's rates and
//! "dropped by". Read from the realm's rAthena YAML in memory (`crate::gamedata`), never from the game database.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use midgard_core::{GameMode, RealmConfig};
use midgard_yaml::catalog::{GameData, MobFilter};
use midgard_yaml::drops::shown_rate;
use midgard_yaml::{Item, Mob};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::{ApiError, ApiResult, Problem};
use crate::app::AppState;
use crate::gamedata::{game_data, item_texts};

const PAGE_DEFAULT: u32 = 50;
const PAGE_MAX: u32 = 100;
const QUERY_MAX: usize = 100;

const ITEM_TYPES: &[&str] = &[
    "Healing",
    "Usable",
    "DelayConsume",
    "Cash",
    "Etc",
    "Weapon",
    "Armor",
    "Card",
    "PetEgg",
    "PetArmor",
    "Ammo",
    "ShadowGear",
];
const RACES: &[&str] = &[
    "Formless",
    "Undead",
    "Brute",
    "Plant",
    "Insect",
    "Fish",
    "Demon",
    "Demihuman",
    "Angel",
    "Dragon",
];
const ELEMENTS: &[&str] = &[
    "Neutral", "Water", "Earth", "Fire", "Wind", "Poison", "Holy", "Dark", "Ghost", "Undead",
];
const SIZES: &[&str] = &["Small", "Medium", "Large"];

/// The realm and its loaded data; 404 when the pages are off, the realm is unknown or has no rAthena data.
async fn data(
    st: &AppState,
    realm_id: &str,
) -> ApiResult<(&'static str, std::sync::Arc<GameData>)> {
    if !st.api.config.public.database {
        return Err(ApiError::not_found());
    }
    let cfg: &RealmConfig = st
        .api
        .config
        .realm(realm_id)
        .filter(|r| r.enabled)
        .ok_or_else(ApiError::not_found)?;
    let d = game_data(st, cfg).await.ok_or_else(ApiError::not_found)?;
    let mode = match d.mode {
        GameMode::Renewal => "renewal",
        GameMode::PreRenewal => "pre-renewal",
    };
    Ok((mode, d))
}

fn one_of(
    value: Option<&str>,
    allowed: &[&'static str],
    code: &'static str,
) -> ApiResult<Option<&'static str>> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(v) => allowed
            .iter()
            .find(|a| a.eq_ignore_ascii_case(v))
            .map(|a| Some(*a))
            .ok_or_else(|| ApiError::bad(code)),
    }
}

fn query(q: Option<&str>) -> ApiResult<&str> {
    let q = q.unwrap_or("").trim();
    if q.chars().count() > QUERY_MAX {
        return Err(ApiError::bad("query_too_long"));
    }
    Ok(q)
}

fn window<T>(all: Vec<T>, offset: Option<u32>, limit: Option<u32>) -> impl Iterator<Item = T> {
    let limit = limit.unwrap_or(PAGE_DEFAULT).clamp(1, PAGE_MAX) as usize;
    all.into_iter()
        .skip(offset.unwrap_or(0) as usize)
        .take(limit)
}

// ---------- items ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ItemQuery {
    /// Id, name or AegisName (part of it); up to 100 characters.
    q: Option<String>,
    /// rAthena item `Type`, e.g. `Weapon`, `Card`, `Healing`.
    #[serde(rename = "type")]
    #[param(rename = "type")]
    kind: Option<String>,
    offset: Option<u32>,
    /// 1–100 (default 50).
    limit: Option<u32>,
}

#[derive(Serialize, ToSchema)]
pub struct ItemSummary {
    id: u32,
    aegis_name: String,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    sub_type: Option<String>,
    slots: u8,
    /// In 0.1 (the game shows `weight / 10`).
    weight: u32,
    buy: u32,
    sell: u32,
}

fn item_summary(i: &Item) -> ItemSummary {
    ItemSummary {
        id: i.id,
        aegis_name: i.aegis_name.clone(),
        name: i.name.clone(),
        kind: i.kind.clone(),
        sub_type: i.sub_type.clone(),
        slots: i.slots,
        weight: i.weight,
        buy: i.buy_price(),
        sell: i.sell_price(),
    }
}

#[derive(Serialize, ToSchema)]
pub struct ItemPage {
    total: u32,
    entries: Vec<ItemSummary>,
}

/// Items of the realm, best match first (exact id, exact name, name prefix, the rest; then by id).
#[utoipa::path(operation_id = "list_items", get, path = "/realms/{realm}/items", tag = "database",
    params(("realm" = String, Path, description = "Realm id"), ItemQuery),
    responses((status = OK, body = ItemPage, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Unknown realm, no rAthena data or turned off"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)")))]
pub async fn items(
    State(st): State<AppState>,
    Path(realm_id): Path<String>,
    Query(qs): Query<ItemQuery>,
) -> ApiResult<Json<ItemPage>> {
    let q = query(qs.q.as_deref())?;
    let kind = one_of(qs.kind.as_deref(), ITEM_TYPES, "type_invalid")?;
    let (_, d) = data(&st, &realm_id).await?;
    let hits = d.search_items(q, kind);
    Ok(Json(ItemPage {
        total: hits.len() as u32,
        entries: window(hits, qs.offset, qs.limit)
            .map(item_summary)
            .collect(),
    }))
}

#[derive(Serialize, ToSchema)]
pub struct ItemSource {
    mob_id: u32,
    name: String,
    level: u32,
    /// 1/10000 at the server's rates, before player bonuses.
    rate: u32,
    /// From the MVP reward list.
    mvp: bool,
    steal_protected: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ItemDetail {
    #[serde(flatten)]
    item: ItemSummary,
    /// `renewal` or `pre-renewal` (the realm's rules).
    mode: &'static str,
    /// Name and description lines from the client (`^RRGGBB` colour codes as in the game); empty before
    /// `midgardcp assets import` or for untranslated items.
    client_name: Option<String>,
    description: Vec<String>,
    refineable: bool,
    equip_level_min: Option<u32>,
    equip_level_max: Option<u32>,
    /// Equip positions (`Locations`), e.g. `Head_Top`.
    locations: Vec<String>,
    /// `Jobs` as in the item database: `All: true` plus exceptions, or single jobs.
    jobs: BTreeMap<String, bool>,
    gender: Option<String>,
    weapon_level: Option<u32>,
    armor_level: Option<u32>,
    attack: Option<u32>,
    magic_attack: Option<u32>,
    defense: Option<u32>,
    range: Option<u32>,
    dropped_by: Vec<ItemSource>,
    /// What using the item gives (item groups named in its script), in script order.
    contents: Vec<GroupView>,
    /// Boxes that can give this item.
    found_in: Vec<BoxSource>,
}

#[derive(Serialize, ToSchema)]
pub struct GroupView {
    /// Group name (without `IG_`).
    group: String,
    /// `null`: every sub group gives something (`getgroupitem`); a number: only that sub group
    /// (`getrandgroupitem`, `groupranditem`).
    only_subgroup: Option<u16>,
    subgroups: Vec<SubGroupView>,
}

#[derive(Serialize, ToSchema)]
pub struct SubGroupView {
    id: u16,
    /// `random`, `all` or `shared_pool` (rAthena `Algorithm`).
    algorithm: &'static str,
    /// Every entry is given (not one of them).
    gives_all: bool,
    entries: Vec<GroupItemView>,
}

#[derive(Serialize, ToSchema)]
pub struct GroupItemView {
    item_id: u32,
    name: String,
    slots: u8,
    amount: u32,
    /// Chance 0–1 that this entry is the one taken from the sub group (exact: `rate / total`); `null` = always
    /// given.
    chance: Option<f64>,
    /// Server-wide announcement when someone gets it.
    announced: bool,
    /// Rental minutes (0 = permanent).
    duration: u32,
}

#[derive(Serialize, ToSchema)]
pub struct BoxSource {
    item_id: u32,
    name: String,
    /// Best chance 0–1; `null` = always in it.
    chance: Option<f64>,
}

/// 8 decimals (0.000001 %): enough for any group, and short enough that every JSON parser reads back the same
/// number.
fn fraction(x: f64) -> f64 {
    (x * 1e8).round() / 1e8
}

fn group_views(d: &GameData, item: &Item) -> Vec<GroupView> {
    use midgard_yaml::groups::{Algorithm, group_uses};
    let uses = item.script.as_deref().map(group_uses).unwrap_or_default();
    uses.into_iter()
        .filter_map(|u| {
            let g = d.groups.get(&u.group)?;
            let gives_all_of_all = u.subgroup.is_none();
            let subgroups = g
                .subgroups
                .iter()
                .filter(|s| u.subgroup.is_none_or(|n| n == s.id))
                .map(|s| SubGroupView {
                    id: s.id,
                    algorithm: match s.algorithm {
                        Algorithm::Random => "random",
                        Algorithm::All => "all",
                        Algorithm::SharedPool => "shared_pool",
                    },
                    gives_all: gives_all_of_all && s.algorithm == Algorithm::All,
                    entries: s
                        .entries
                        .iter()
                        .map(|e| {
                            let i = d.items.get(e.item_id);
                            GroupItemView {
                                item_id: e.item_id,
                                name: i.map_or_else(
                                    || format!("Item {}", e.item_id),
                                    |i| i.name.clone(),
                                ),
                                slots: i.map_or(0, |i| i.slots),
                                amount: e.amount,
                                chance: s.chance(e, gives_all_of_all).map(fraction),
                                announced: e.announced,
                                duration: e.duration,
                            }
                        })
                        .collect(),
                })
                .collect();
            Some(GroupView {
                group: g.name.clone(),
                only_subgroup: u.subgroup,
                subgroups,
            })
        })
        .collect()
}

/// One item with the client's description and every monster that drops it.
#[utoipa::path(operation_id = "item_detail", get, path = "/realms/{realm}/items/{id}", tag = "database",
    params(("realm" = String, Path, description = "Realm id"), ("id" = u32, Path, description = "Item id")),
    responses((status = OK, body = ItemDetail, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found")))]
pub async fn item(
    State(st): State<AppState>,
    Path((realm_id, id)): Path<(String, u32)>,
) -> ApiResult<Json<ItemDetail>> {
    let (mode, d) = data(&st, &realm_id).await?;
    let i = d.items.get(id).ok_or_else(ApiError::not_found)?;
    let texts = item_texts(&st).await;
    let text = texts.get(&id);
    let dropped_by = d
        .dropped_by(id)
        .iter()
        .filter_map(|s| {
            let m = d.mobs.get(s.mob_id)?;
            Some(ItemSource {
                mob_id: m.id,
                name: m.name.clone(),
                level: m.level,
                rate: shown_rate(s.rate, &d.conf),
                mvp: s.mvp,
                steal_protected: s.steal_protected,
            })
        })
        .collect();
    Ok(Json(ItemDetail {
        item: item_summary(i),
        mode,
        client_name: text.map(|t| t.name.clone()).filter(|n| !n.is_empty()),
        description: text.map(|t| t.description.clone()).unwrap_or_default(),
        refineable: i.refineable,
        equip_level_min: i.equip_level_min,
        equip_level_max: i.equip_level_max,
        locations: i
            .locations
            .iter()
            .flatten()
            .filter(|(_, on)| **on)
            .map(|(k, _)| k.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        jobs: i.jobs.clone(),
        gender: i.gender.clone(),
        weapon_level: i.weapon_level,
        armor_level: i.armor_level,
        attack: i.attack,
        magic_attack: i.magic_attack,
        defense: i.defense,
        range: i.range,
        dropped_by,
        contents: group_views(&d, i),
        found_in: {
            let mut boxes: Vec<BoxSource> = d
                .found_in(id)
                .iter()
                .filter_map(|&(box_id, chance)| {
                    Some(BoxSource {
                        item_id: box_id,
                        name: d.items.get(box_id)?.name.clone(),
                        chance: chance.map(fraction),
                    })
                })
                .collect();
            // Always-included first, then the best chance.
            boxes.sort_by(|a, b| {
                let key = |x: &BoxSource| x.chance.unwrap_or(f64::INFINITY);
                key(b).total_cmp(&key(a)).then(a.item_id.cmp(&b.item_id))
            });
            boxes
        },
    }))
}

// ---------- monsters ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MonsterQuery {
    /// Id, name or AegisName (part of it); up to 100 characters.
    q: Option<String>,
    /// Only MVPs.
    mvp: Option<bool>,
    race: Option<String>,
    element: Option<String>,
    size: Option<String>,
    offset: Option<u32>,
    /// 1–100 (default 50).
    limit: Option<u32>,
}

#[derive(Serialize, ToSchema)]
pub struct MonsterSummary {
    id: u32,
    aegis_name: String,
    name: String,
    level: u32,
    hp: u32,
    race: String,
    element: String,
    element_level: u32,
    size: String,
    mvp: bool,
    boss: bool,
    /// After the server's `base_exp_rate`.
    base_exp: u64,
    job_exp: u64,
}

fn text(v: &Option<String>, default: &str) -> String {
    v.clone().unwrap_or_else(|| default.to_string())
}

fn monster_summary(d: &GameData, m: &Mob) -> MonsterSummary {
    let [base_exp, job_exp, _] = d.mob_exp(m);
    MonsterSummary {
        id: m.id,
        aegis_name: m.aegis_name.clone(),
        name: m.name.clone(),
        level: m.level,
        hp: m.hp,
        race: text(&m.race, "Formless"),
        element: text(&m.element, "Neutral"),
        element_level: m.element_level.unwrap_or(1),
        size: text(&m.size, "Small"),
        mvp: m.is_mvp(),
        boss: m.boss_class(),
        base_exp,
        job_exp,
    }
}

#[derive(Serialize, ToSchema)]
pub struct MonsterPage {
    total: u32,
    entries: Vec<MonsterSummary>,
}

/// Monsters of the realm, best match first.
#[utoipa::path(operation_id = "list_monsters", get, path = "/realms/{realm}/monsters", tag = "database",
    params(("realm" = String, Path, description = "Realm id"), MonsterQuery),
    responses((status = OK, body = MonsterPage, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Unknown realm, no rAthena data or turned off"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)")))]
pub async fn monsters(
    State(st): State<AppState>,
    Path(realm_id): Path<String>,
    Query(qs): Query<MonsterQuery>,
) -> ApiResult<Json<MonsterPage>> {
    let q = query(qs.q.as_deref())?;
    let filter = MobFilter {
        mvp: qs.mvp.unwrap_or(false),
        race: one_of(qs.race.as_deref(), RACES, "race_invalid")?,
        element: one_of(qs.element.as_deref(), ELEMENTS, "element_invalid")?,
        size: one_of(qs.size.as_deref(), SIZES, "size_invalid")?,
    };
    let (_, d) = data(&st, &realm_id).await?;
    let hits = d.search_mobs(q, &filter);
    Ok(Json(MonsterPage {
        total: hits.len() as u32,
        entries: window(hits, qs.offset, qs.limit)
            .map(|m| monster_summary(&d, m))
            .collect(),
    }))
}

#[derive(Serialize, ToSchema)]
pub struct MonsterDrop {
    item_id: u32,
    name: String,
    #[serde(rename = "type")]
    kind: String,
    slots: u8,
    /// 1/10000 at the server's rates, before player bonuses.
    rate: u32,
    steal_protected: bool,
}

#[derive(Serialize, ToSchema)]
pub struct MonsterDetail {
    #[serde(flatten)]
    monster: MonsterSummary,
    /// `renewal` or `pre-renewal`: in pre-renewal `attack`/`attack2` are minimum and maximum ATK, in renewal ATK
    /// and MATK.
    mode: &'static str,
    mvp_exp: u64,
    sp: u32,
    attack: u32,
    attack2: u32,
    defense: u32,
    magic_defense: u32,
    /// STR, AGI, VIT, INT, DEX, LUK.
    stats: [u32; 6],
    attack_range: u32,
    skill_range: u32,
    chase_range: u32,
    /// Milliseconds per cell (lower is faster).
    walk_speed: u32,
    attack_delay: u32,
    attack_motion: u32,
    damage_motion: u32,
    class: String,
    /// `Modes` that are on, e.g. `Aggressive`, `CastSensorIdle`.
    modes: Vec<String>,
    drops: Vec<MonsterDrop>,
    /// Rewards for the MVP's killer.
    mvp_drops: Vec<MonsterDrop>,
    /// Permanent spawns from the NPC scripts, most first.
    spawns: Vec<MonsterSpawn>,
}

#[derive(Serialize, ToSchema)]
pub struct MonsterSpawn {
    map: String,
    amount: u32,
    /// Respawn after death in ms, plus up to `variance_ms` at random.
    delay_ms: u32,
    variance_ms: u32,
}

/// Spawn lines grouped by map and respawn time (several lines often place the same monster).
fn monster_spawns(d: &GameData, mob_id: u32) -> Vec<MonsterSpawn> {
    let mut out: Vec<MonsterSpawn> = Vec::new();
    for s in d.spawns.of_mob(mob_id) {
        match out
            .iter_mut()
            .find(|o| o.map == s.map && o.delay_ms == s.delay && o.variance_ms == s.variance)
        {
            Some(o) => o.amount += s.amount,
            None => out.push(MonsterSpawn {
                map: s.map.clone(),
                amount: s.amount,
                delay_ms: s.delay,
                variance_ms: s.variance,
            }),
        }
    }
    out.sort_by(|a, b| b.amount.cmp(&a.amount).then_with(|| a.map.cmp(&b.map)));
    out
}

/// One monster with its stats and drops at the server's rates.
#[utoipa::path(operation_id = "monster_detail", get, path = "/realms/{realm}/monsters/{id}", tag = "database",
    params(("realm" = String, Path, description = "Realm id"), ("id" = u32, Path, description = "Monster id")),
    responses((status = OK, body = MonsterDetail, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found")))]
pub async fn monster(
    State(st): State<AppState>,
    Path((realm_id, id)): Path<(String, u32)>,
) -> ApiResult<Json<MonsterDetail>> {
    let (mode, d) = data(&st, &realm_id).await?;
    let m = d.mobs.get(id).ok_or_else(ApiError::not_found)?;
    // Defaults from rAthena's doc/mob_db.txt.
    let drops = d.mob_drops(id).cloned().unwrap_or_default();
    let view = |list: &[midgard_yaml::drops::DropRate]| -> Vec<MonsterDrop> {
        list.iter()
            .filter_map(|x| {
                let i = d.items.get(x.item_id)?;
                Some(MonsterDrop {
                    item_id: i.id,
                    name: i.name.clone(),
                    kind: i.kind.clone(),
                    slots: i.slots,
                    rate: shown_rate(x.rate, &d.conf),
                    steal_protected: x.steal_protected,
                })
            })
            .collect()
    };
    Ok(Json(MonsterDetail {
        monster: monster_summary(&d, m),
        mode,
        mvp_exp: d.mob_exp(m)[2],
        sp: m.sp.unwrap_or(1),
        attack: m.attack.unwrap_or(0),
        attack2: m.attack2.unwrap_or(0),
        defense: m.defense.unwrap_or(0),
        magic_defense: m.magic_defense.unwrap_or(0),
        stats: [m.str, m.agi, m.vit, m.int, m.dex, m.luk].map(|v| v.unwrap_or(1)),
        attack_range: m.attack_range.unwrap_or(0),
        skill_range: m.skill_range.unwrap_or(0),
        chase_range: m.chase_range.unwrap_or(0),
        walk_speed: m.walk_speed.unwrap_or(150),
        attack_delay: m.attack_delay.unwrap_or(0),
        attack_motion: m.attack_motion.unwrap_or(0),
        damage_motion: m.damage_motion.unwrap_or(0),
        class: text(&m.class, "Normal"),
        modes: m
            .modes
            .iter()
            .filter(|(_, on)| **on)
            .map(|(k, _)| k.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect(),
        drops: view(&drops.drops),
        mvp_drops: view(&drops.mvp_drops),
        spawns: monster_spawns(&d, id),
    }))
}

// ---------- maps ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MapQuery {
    /// Part of the map name.
    q: Option<String>,
    /// Only maps with monsters.
    monsters: Option<bool>,
    offset: Option<u32>,
    /// 1–100 (default 50).
    limit: Option<u32>,
}

#[derive(Serialize, ToSchema)]
pub struct MapSummary {
    name: String,
    /// Monsters from permanent spawns (all kinds together).
    monsters: u32,
    kinds: u32,
    mvp: bool,
}

#[derive(Serialize, ToSchema)]
pub struct MapPage {
    total: u32,
    entries: Vec<MapSummary>,
}

fn map_summary(d: &GameData, name: &str) -> MapSummary {
    let mut kinds = std::collections::HashSet::new();
    let mut monsters = 0;
    let mut mvp = false;
    for s in d.spawns.on_map(name) {
        kinds.insert(s.mob_id);
        monsters += s.amount;
        mvp |= d.mobs.get(s.mob_id).is_some_and(Mob::is_mvp);
    }
    MapSummary {
        name: name.to_string(),
        monsters,
        kinds: kinds.len() as u32,
        mvp,
    }
}

/// Maps the realm's map server loads, by name; with `monsters=true` only those with permanent spawns.
#[utoipa::path(operation_id = "list_maps", get, path = "/realms/{realm}/maps", tag = "database",
    params(("realm" = String, Path, description = "Realm id"), MapQuery),
    responses((status = OK, body = MapPage, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Unknown realm, no rAthena data or turned off"),
        (status = UNPROCESSABLE_ENTITY, body = Problem, content_type = "application/problem+json", description = "Invalid input (see `code`)")))]
pub async fn maps(
    State(st): State<AppState>,
    Path(realm_id): Path<String>,
    Query(qs): Query<MapQuery>,
) -> ApiResult<Json<MapPage>> {
    let q = query(qs.q.as_deref())?.to_ascii_lowercase();
    let (_, d) = data(&st, &realm_id).await?;
    let mut names: Vec<&String> = d
        .spawns
        .maps
        .iter()
        .filter(|m| m.contains(&q))
        .filter(|m| !qs.monsters.unwrap_or(false) || d.spawns.on_map(m).next().is_some())
        .collect();
    names.sort_by_key(|m| (!m.starts_with(&q), m.as_str()));
    Ok(Json(MapPage {
        total: names.len() as u32,
        entries: window(names, qs.offset, qs.limit)
            .map(|m| map_summary(&d, m))
            .collect(),
    }))
}

#[derive(Serialize, ToSchema)]
pub struct MapSpawn {
    mob_id: u32,
    name: String,
    level: u32,
    mvp: bool,
    /// Spawned as a boss (`boss_monster`: shown on the boss radar).
    boss_spawn: bool,
    amount: u32,
    delay_ms: u32,
    variance_ms: u32,
}

#[derive(Serialize, ToSchema)]
pub struct MapDetail {
    name: String,
    monsters: u32,
    /// MVPs first, then by amount.
    spawns: Vec<MapSpawn>,
}

/// One map with its permanent monster spawns.
#[utoipa::path(operation_id = "map_detail", get, path = "/realms/{realm}/maps/{map}", tag = "database",
    params(("realm" = String, Path, description = "Realm id"), ("map" = String, Path, description = "Map name, e.g. prt_fild08")),
    responses((status = OK, body = MapDetail, description = "Success"),
        (status = NOT_FOUND, body = Problem, content_type = "application/problem+json", description = "Not found")))]
pub async fn map(
    State(st): State<AppState>,
    Path((realm_id, name)): Path<(String, String)>,
) -> ApiResult<Json<MapDetail>> {
    if !midgard_assets::is_map_name(&name) {
        return Err(ApiError::not_found());
    }
    let (_, d) = data(&st, &realm_id).await?;
    if !d.spawns.maps.contains(&name) {
        return Err(ApiError::not_found());
    }
    let mut spawns: Vec<MapSpawn> = Vec::new();
    for s in d.spawns.on_map(&name) {
        let Some(m) = d.mobs.get(s.mob_id) else {
            continue;
        };
        match spawns.iter_mut().find(|o| {
            o.mob_id == s.mob_id
                && o.delay_ms == s.delay
                && o.variance_ms == s.variance
                && o.boss_spawn == s.boss
        }) {
            Some(o) => o.amount += s.amount,
            None => spawns.push(MapSpawn {
                mob_id: s.mob_id,
                name: m.name.clone(),
                level: s.level.unwrap_or(m.level),
                mvp: m.is_mvp(),
                boss_spawn: s.boss,
                amount: s.amount,
                delay_ms: s.delay,
                variance_ms: s.variance,
            }),
        }
    }
    spawns.sort_by(|a, b| {
        b.mvp
            .cmp(&a.mvp)
            .then(b.amount.cmp(&a.amount))
            .then(a.mob_id.cmp(&b.mob_id))
    });
    Ok(Json(MapDetail {
        monsters: spawns.iter().map(|s| s.amount).sum(),
        name,
        spawns,
    }))
}
