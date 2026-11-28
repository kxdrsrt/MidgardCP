//! Compares MidgardCP's drop rates with a real map server (scripts/check-drop-rates.sh): every drop of every
//! monster, as `getmobdrops` reports it after the server applied its rates. Skipped without MIDGARD_DROP_ORACLE.

use std::collections::BTreeMap;
use std::path::PathBuf;

use midgard_core::GameMode;
use midgard_yaml::drops::{DropConf, ItemRatios, mob_drops, mob_exp};
use midgard_yaml::{ItemDb, MobDb, detect_mode};

#[test]
fn drop_rates_match_the_map_server() {
    let (Ok(oracle), Ok(root)) = (
        std::env::var("MIDGARD_DROP_ORACLE"),
        std::env::var("MIDGARD_DROP_ROOT"),
    ) else {
        eprintln!("MIDGARD_DROP_ORACLE / MIDGARD_DROP_ROOT not set, skipped");
        return;
    };
    let root = PathBuf::from(root);
    let mut want: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    for line in std::fs::read_to_string(oracle).unwrap().lines() {
        let n: Vec<u32> = line
            .split_whitespace()
            .map(|x| x.parse().unwrap())
            .collect();
        want.entry(n[0]).or_default().push((n[1], n[2]));
    }
    let mode = detect_mode(&root).unwrap_or(GameMode::Renewal);
    let items = ItemDb::load(&root, mode).unwrap();
    let mobs = MobDb::load(&root, mode).unwrap();
    let conf = DropConf::read(&root);
    let ratios = ItemRatios::load(&root, &items, &mobs).unwrap();

    let mut mismatches = Vec::new();
    let mut drops = 0;
    for (&id, expected) in &want {
        let mob = mobs
            .get(id)
            .unwrap_or_else(|| panic!("monster {id} unknown to MidgardCP"));
        let got: Vec<(u32, u32)> = mob_drops(mob, &items, &conf, &ratios)
            .drops
            .iter()
            .map(|d| (d.item_id, d.rate))
            .collect();
        drops += expected.len();
        if &got != expected {
            mismatches.push(format!(
                "{id} {}: server {expected:?}, MidgardCP {got:?}",
                mob.aegis_name
            ));
        }
    }
    eprintln!(
        "{} monsters, {drops} drops compared ({mode:?}, logarithmic: {}, item ratios: {})",
        want.len(),
        conf.logarithmic,
        ratios.len()
    );
    // The harness states which variant it started, so a config key MidgardCP ignores cannot pass unnoticed.
    if let Ok(expect) = std::env::var("MIDGARD_DROP_EXPECT_LOG") {
        let expect = expect == "1";
        assert_eq!(
            conf.logarithmic, expect,
            "item_logarithmic_drops not picked up"
        );
        // The realm's own run may have item ratios too; only the test run must have them.
        assert!(
            !expect || !ratios.is_empty(),
            "mob_item_ratio.yml not picked up"
        );
    }
    // Both directions: every monster the server lists, and no monster with drops the server does not list.
    let missing: Vec<u32> = mobs
        .mobs
        .iter()
        .filter(|m| (1001..4000).contains(&m.id) || (20000..22000).contains(&m.id))
        .filter(|m| !want.contains_key(&m.id))
        .filter(|m| !mob_drops(m, &items, &conf, &ratios).drops.is_empty())
        .map(|m| m.id)
        .collect();
    assert!(
        missing.is_empty(),
        "monsters with drops the server does not list: {missing:?}"
    );
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches[..mismatches.len().min(20)].join("\n")
    );
}

/// Base/job/MVP experience after `*_exp_rate` for every monster the server knows, and no monster it does not.
#[test]
fn monster_exp_matches_the_map_server() {
    let (Ok(oracle), Ok(root)) = (
        std::env::var("MIDGARD_EXP_ORACLE"),
        std::env::var("MIDGARD_DROP_ROOT"),
    ) else {
        eprintln!("MIDGARD_EXP_ORACLE / MIDGARD_DROP_ROOT not set, skipped");
        return;
    };
    let root = PathBuf::from(root);
    let want: BTreeMap<u32, [u64; 3]> = std::fs::read_to_string(oracle)
        .unwrap()
        .lines()
        .map(|line| {
            let n: Vec<u64> = line
                .split_whitespace()
                .map(|x| x.parse().unwrap())
                .collect();
            (n[0] as u32, [n[1], n[2], n[3]])
        })
        .collect();
    let mode = detect_mode(&root).unwrap_or(GameMode::Renewal);
    let mobs = MobDb::load(&root, mode).unwrap();
    let conf = DropConf::read(&root);
    let got: BTreeMap<u32, [u64; 3]> = mobs
        .mobs
        .iter()
        .filter(|m| (1001..4000).contains(&m.id) || (20000..22000).contains(&m.id))
        .map(|m| (m.id, mob_exp(m, &conf)))
        .collect();
    let diff: Vec<String> = want
        .keys()
        .chain(got.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|id| want.get(id) != got.get(id))
        .take(20)
        .map(|id| {
            format!(
                "{id}: server {:?}, MidgardCP {:?}",
                want.get(id),
                got.get(id)
            )
        })
        .collect();
    eprintln!("{} monsters, exp rates {:?}", want.len(), conf.exp_rates);
    assert!(diff.is_empty(), "experience differs:\n{}", diff.join("\n"));
}
