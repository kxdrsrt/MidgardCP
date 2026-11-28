//! Compares MidgardCP's monster spawns with a real map server (scripts/check-spawns.sh): the server's own counters
//! of spawn lines and spawned monsters, and the monsters alive per map and kind right after loading with
//! `dynamic_mobs: no` (never fewer than MidgardCP lists). Skipped without MIDGARD_SPAWN_ORACLE.

use std::collections::BTreeMap;
use std::path::PathBuf;

use midgard_core::GameMode;
use midgard_yaml::spawns::Spawns;
use midgard_yaml::{MobDb, detect_mode};

#[test]
fn spawns_match_the_map_server() {
    let (Ok(oracle), Ok(root)) = (
        std::env::var("MIDGARD_SPAWN_ORACLE"),
        std::env::var("MIDGARD_SPAWN_ROOT"),
    ) else {
        eprintln!("MIDGARD_SPAWN_ORACLE / MIDGARD_SPAWN_ROOT not set, skipped");
        return;
    };
    let root = PathBuf::from(root);
    let mut server: BTreeMap<(String, u32), u32> = BTreeMap::new();
    for line in std::fs::read_to_string(oracle).unwrap().lines() {
        let (map, id) = line.split_once(' ').unwrap();
        *server
            .entry((map.to_string(), id.parse().unwrap()))
            .or_default() += 1;
    }
    let mode = detect_mode(&root).unwrap_or(GameMode::Renewal);
    let mobs = MobDb::load(&root, mode).unwrap();
    let spawns = Spawns::load(&root, mode, &mobs);
    // The maps the server loaded must be MidgardCP's map list.
    if let Ok(maps) = std::env::var("MIDGARD_SPAWN_MAPS") {
        let want: std::collections::BTreeSet<String> = std::fs::read_to_string(maps)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        let got: std::collections::BTreeSet<String> = spawns.maps.iter().cloned().collect();
        let extra: Vec<_> = got.difference(&want).collect();
        let missing: Vec<_> = want.difference(&got).collect();
        eprintln!("maps: server {}, MidgardCP {}", want.len(), got.len());
        assert!(
            extra.is_empty() && missing.is_empty(),
            "maps differ: MidgardCP only {extra:?}, server only {missing:?}"
        );
    }
    let mut ours: BTreeMap<(String, u32), u32> = BTreeMap::new();
    for s in &spawns.spawns {
        *ours.entry((s.map.clone(), s.mob_id)).or_default() += s.amount;
    }
    let keys: std::collections::BTreeSet<_> = server.keys().chain(ours.keys()).cloned().collect();
    let (mut more, mut less) = (Vec::new(), Vec::new());
    for k in keys {
        let (s, o) = (
            server.get(&k).copied().unwrap_or(0),
            ours.get(&k).copied().unwrap_or(0),
        );
        if o > s {
            more.push(format!("{} {}: server {s}, MidgardCP {o}", k.0, k.1));
        } else if o < s {
            less.push(format!("{} {}: server {s}, MidgardCP {o}", k.0, k.1));
        }
    }
    let total_server: u32 = server.values().sum();
    let total_ours: u32 = ours.values().sum();
    eprintln!(
        "spawns: {} files, {} spawn lines; monsters: server {total_server}, MidgardCP {total_ours}; {} map/monster pairs",
        spawns.files.len(),
        spawns.spawns.len(),
        server.len()
    );
    eprintln!(
        "spawn pairs: {} where MidgardCP has more, {} where more are alive (slaves, script monsters)",
        more.len(),
        less.len()
    );
    if let (Ok(sets), Ok(mobs)) = (
        std::env::var("MIDGARD_SPAWN_SETS"),
        std::env::var("MIDGARD_SPAWN_MOBS"),
    ) {
        assert_eq!(
            spawns.spawns.len().to_string(),
            sets,
            "spawn lines (map server: Spawn sets)"
        );
        assert_eq!(
            total_ours.to_string(),
            mobs,
            "monsters from spawn lines (map server: Mobs Cached + Not Cached)"
        );
        eprintln!("spawn counters equal the map server's: {sets} spawn lines, {mobs} monsters");
    }
    eprintln!("MidgardCP has more ({}):", more.len());
    for m in more.iter().take(25) {
        eprintln!("  {m}");
    }
    eprintln!("server has more ({}):", less.len());
    for m in less.iter().take(25) {
        eprintln!("  {m}");
    }
    assert!(
        more.is_empty(),
        "MidgardCP lists spawns the server does not have"
    );
}

/// The castle order of Euphy's WoE controller (bits of `$WOE_CONTROL`) as the running script has it.
#[test]
fn woe_controller_castles_match_the_map_server() {
    let (Ok(oracle), Ok(root)) = (
        std::env::var("MIDGARD_WOE_ORACLE"),
        std::env::var("MIDGARD_SPAWN_ROOT"),
    ) else {
        eprintln!("MIDGARD_WOE_ORACLE / MIDGARD_SPAWN_ROOT not set, skipped");
        return;
    };
    let root = PathBuf::from(root);
    let server: Vec<String> = std::fs::read_to_string(oracle)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    let mode = detect_mode(&root).unwrap_or(GameMode::Renewal);
    let mobs = MobDb::load(&root, mode).unwrap();
    let spawns = Spawns::load(&root, mode, &mobs);
    let ours =
        midgard_yaml::woe::controller_castles(&root, &spawns.files, mode).unwrap_or_default();
    eprintln!(
        "woe castles: server {}, MidgardCP {}",
        server.len(),
        ours.len()
    );
    assert_eq!(ours, server);
}
