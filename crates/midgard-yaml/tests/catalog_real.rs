//! The catalog on a real rAthena tree (RATHENA_DIR; skipped without, MIDGARD_REQUIRE_DB=1 makes that a failure).
//! M4 acceptance: a search over all items takes < 100 ms.

use std::time::{Duration, Instant};

use midgard_core::GameMode;
use midgard_yaml::catalog::{GameData, MobFilter};
use midgard_yaml::detect_mode;

#[test]
fn search_over_all_items_is_fast() {
    let Ok(root) = std::env::var("RATHENA_DIR") else {
        assert_ne!(
            std::env::var("MIDGARD_REQUIRE_DB").as_deref(),
            Ok("1"),
            "RATHENA_DIR missing"
        );
        eprintln!("RATHENA_DIR not set, skipped");
        return;
    };
    let root = std::path::PathBuf::from(root);
    let started = Instant::now();
    let d = GameData::load(&root, detect_mode(&root).unwrap_or(GameMode::Renewal)).unwrap();
    let load = started.elapsed();

    // Worst cases: a substring that matches almost nothing (every name is scanned), and an empty query (every
    // item is a hit and gets sorted).
    let mut slowest = Duration::ZERO;
    for q in ["zzzz-no-such-item", "", "card", "a", "501"] {
        let t = Instant::now();
        let hits = d.search_items(q, None).len();
        let mobs = d.search_mobs(q, &MobFilter::default()).len();
        let took = t.elapsed();
        eprintln!("{q:?}: {hits} items, {mobs} monsters in {took:?}");
        slowest = slowest.max(took);
    }
    eprintln!(
        "{} items, {} monsters loaded in {load:?}; slowest search {slowest:?}",
        d.items.items.len(),
        d.mobs.mobs.len()
    );
    assert!(
        slowest < Duration::from_millis(100),
        "search took {slowest:?}"
    );
    assert_eq!(d.search_items("501", None)[0].id, 501);
    assert!(!d.dropped_by(909).is_empty(), "Jellopy has droppers");
    // Item groups: every group command in an item script names a group that exists (rAthena would report it).
    let mut unknown = Vec::new();
    let mut boxes = 0;
    for item in &d.items.items {
        for u in item
            .script
            .as_deref()
            .map(midgard_yaml::groups::group_uses)
            .unwrap_or_default()
        {
            match d.groups.get(&u.group) {
                Some(_) => boxes += 1,
                None => unknown.push(format!("{} {}", item.id, u.group)),
            }
        }
    }
    eprintln!(
        "{} item groups, {boxes} group commands in item scripts",
        d.groups.len()
    );
    assert!(d.groups.len() > 10 && boxes > 10);
    eprintln!("group commands without a group: {unknown:?}");
}

/// The renewal tree has many more groups and all three group commands. A few may name a group that rAthena itself
/// does not define (2026: `IG_R_EP1921_BOSS`); more than that means MidgardCP misreads scripts or groups.
#[test]
fn renewal_group_commands_resolve() {
    let Ok(root) = std::env::var("RATHENA_DIR") else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    let items = midgard_yaml::ItemDb::load(&root, GameMode::Renewal).unwrap();
    let groups = midgard_yaml::groups::ItemGroups::load(&root, GameMode::Renewal, &items).unwrap();
    let (mut uses, mut unknown) = (0, Vec::new());
    for item in &items.items {
        for u in item
            .script
            .as_deref()
            .map(midgard_yaml::groups::group_uses)
            .unwrap_or_default()
        {
            uses += 1;
            if groups.get(&u.group).is_none() {
                unknown.push(format!("{} {}", item.id, u.group));
            }
        }
    }
    eprintln!(
        "renewal: {} groups, {uses} group commands, unknown: {unknown:?}",
        groups.len()
    );
    assert!(unknown.len() * 100 < uses, "{unknown:?}");
}
