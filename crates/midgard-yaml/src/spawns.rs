//! Permanent monster spawns from rAthena's NPC scripts (`monster` / `boss_monster` lines), read like the map server:
//! `map_config_read` (`conf/map_athena.conf` and imports: `map`, `delmap`, `npc`, `delnpc`) and then
//! `npc/{re,pre-re}/scripts_main.conf` (`map_reloadnpc`), every file once, in that order (`npc_addsrcfile`);
//! each file as `npc_parsesrcfile` does (comments and script bodies skipped, a line with fewer than three tabbed
//! fields ends the file) and each spawn as `npc_parse_mob` (defaults, `mob_count_rate`, `mob_respawn_time`,
//! `mob_spawn_variance`). Monsters that scripts summon at run time (`monster` command) are not spawns.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use midgard_core::GameMode;

use crate::conf::Conf;
use crate::mob::MobDb;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spawn {
    pub map: String,
    /// 0,0 = anywhere on the map; otherwise centre and half-size of the area (0 = that exact cell).
    pub x: u16,
    pub y: u16,
    pub xs: u16,
    pub ys: u16,
    pub mob_id: u32,
    /// After `mob_count_rate`.
    pub amount: u32,
    /// Respawn delay in ms after death, and the random extra on top (`mob_spawn_variance`).
    pub delay: u32,
    pub variance: u32,
    pub boss: bool,
    /// Name shown above the monster (from the spawn line).
    pub name: String,
    /// Level set by the spawn line (`<name>,<level>`).
    pub level: Option<u32>,
    pub file: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct Spawns {
    pub spawns: Vec<Spawn>,
    /// Maps this map server loads (`map:` lines), in order.
    pub maps: Vec<String>,
    /// NPC files read.
    pub files: Vec<PathBuf>,
    pub missing_files: Vec<PathBuf>,
    by_mob: HashMap<u32, Vec<usize>>,
    by_map: HashMap<String, Vec<usize>>,
}

/// `key: value` lines of an rAthena conf with `import:` followed in place; `//` starts a comment.
fn conf_lines(root: &Path, rel: &str, depth: u32, out: &mut Vec<(String, String)>) {
    if depth > 16 {
        return;
    }
    let Ok(bytes) = std::fs::read(root.join(rel)) else {
        return;
    };
    for line in String::from_utf8_lossy(&bytes).lines() {
        let line = line.split("//").next().unwrap_or("");
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
        if k == "import" {
            conf_lines(root, &v, depth + 1, out);
        } else if !k.is_empty() {
            out.push((k, v));
        }
    }
}

/// `mapindex_init`: `db/map_index.txt` then `db/import/map_index.txt`; `name<TAB>index` or `name` (previous index
/// + 1); a later entry for the same index replaces the name. Names are at most 11 characters (`%11s`).
fn map_index(root: &Path) -> std::collections::HashSet<String> {
    let mut by_index: std::collections::BTreeMap<i64, String> = std::collections::BTreeMap::new();
    let mut last = -1;
    for rel in ["db/map_index.txt", "db/import/map_index.txt"] {
        let Ok(bytes) = std::fs::read(root.join(rel)) else {
            continue;
        };
        for line in String::from_utf8_lossy(&bytes).lines() {
            if line.starts_with("//") {
                continue;
            }
            let mut parts = line.split_whitespace();
            let Some(name) = parts.next() else { continue };
            let name: String = name.chars().take(11).collect();
            let name = name.strip_suffix(".gat").unwrap_or(&name).to_string();
            let index = parts.next().and_then(scan_int).unwrap_or(last + 1);
            by_index.insert(index, name);
            last = index;
        }
    }
    by_index.into_values().collect()
}

/// C `strtol(s, &end, 0)` on the whole string: decimal, `0x` hex or leading-0 octal, nothing left over.
fn c_int(s: &str) -> Option<i64> {
    let (neg, t) = match s.strip_prefix('-') {
        Some(t) => (true, t),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()?
    } else if t.len() > 1 && t.starts_with('0') {
        i64::from_str_radix(&t[1..], 8).ok()?
    } else {
        t.parse().ok()?
    };
    Some(if neg { -v } else { v })
}

/// `sscanf("%d")`-style: leading spaces, sign, digits; `None` if there are no digits.
fn scan_int(s: &str) -> Option<i64> {
    let t = s.trim_start();
    let end = t
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && (c == '-' || c == '+'))))
        .map_or(t.len(), |(i, _)| i);
    t[..end].parse().ok()
}

/// `skip_space`: whitespace, `// …` and `/* … */`.
fn skip_space(b: &[u8], mut i: usize) -> usize {
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if b.get(i) == Some(&b'/') && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b.get(i) == Some(&b'/') && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                i += 1;
            }
            i = (i + 2).min(b.len());
        } else {
            return i;
        }
    }
}

/// `npc_skip_script`: from the first `{` after `start` to after its matching `}`; `None` = unbalanced (the map
/// server stops reading the file).
fn skip_script(b: &[u8], start: usize) -> Option<usize> {
    let mut i = start + b[start..].iter().position(|&c| c == b'{')?;
    let mut depth = 1;
    while depth > 0 {
        i = skip_space(b, i + 1);
        match *b.get(i)? {
            b'}' => depth -= 1,
            b'{' => depth += 1,
            b'"' => {
                i += 1;
                while *b.get(i)? != b'"' {
                    match b[i] {
                        b'\\' if i == 0 || b[i - 1] <= 0x7e => i += 1,
                        b'\n' => return None,
                        _ => {}
                    }
                    i += 1;
                }
            }
            _ => {}
        }
    }
    Some(i + 1)
}

struct Rules {
    count_rate: i64,
    respawn_min: i64,
    variance: i64,
}

impl Spawns {
    pub fn load(root: &Path, mode: GameMode, mobs: &MobDb) -> Self {
        let battle = Conf::read(root, "conf/battle_athena.conf");
        let rules = Rules {
            count_rate: battle.switch("mob_count_rate").unwrap_or(100),
            respawn_min: battle.switch("mob_respawn_time").unwrap_or(1000),
            variance: battle.switch("mob_spawn_variance").unwrap_or(1),
        };
        let mut lines = Vec::new();
        conf_lines(root, "conf/map_athena.conf", 0, &mut lines);
        let main = match mode {
            GameMode::Renewal => "npc/re/scripts_main.conf",
            GameMode::PreRenewal => "npc/pre-re/scripts_main.conf",
        };
        let first = lines.len();
        conf_lines(root, main, 0, &mut lines);

        let index = map_index(root);
        let mut out = Self::default();
        let mut files: Vec<String> = Vec::new();
        for (i, (k, v)) in lines.iter().enumerate() {
            let npc_tree = i >= first;
            match k.as_str() {
                "map" if !npc_tree => {
                    if !out.maps.contains(v) {
                        out.maps.push(v.clone());
                    }
                }
                "delmap" if !npc_tree => {
                    if v.eq_ignore_ascii_case("all") {
                        out.maps.clear();
                    } else {
                        out.maps.retain(|m| m != v);
                    }
                }
                "npc" if v.eq_ignore_ascii_case("clear") => files.clear(),
                "npc" => {
                    if !root.join(v).is_file() {
                        out.missing_files.push(v.into());
                    } else if !files.contains(v) {
                        files.push(v.clone());
                    }
                }
                "delnpc" if v.eq_ignore_ascii_case("all") => files.clear(),
                "delnpc" => files.retain(|f| f != v),
                _ => {}
            }
        }
        // `mapindex_name2id`: a listed map without an index entry is not loaded.
        out.maps.retain(|m| index.contains(m.as_str()));
        for f in &files {
            if let Ok(bytes) = std::fs::read(root.join(f)) {
                out.parse_file(&bytes, Path::new(f), mobs, &rules);
                out.files.push(f.into());
            }
        }
        out.index();
        out
    }

    fn index(&mut self) {
        for (i, s) in self.spawns.iter().enumerate() {
            self.by_mob.entry(s.mob_id).or_default().push(i);
            self.by_map.entry(s.map.clone()).or_default().push(i);
        }
    }

    fn parse_file(&mut self, b: &[u8], file: &Path, mobs: &MobDb, rules: &Rules) {
        // UTF-8 BOM: the map server refuses the file.
        if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
            return;
        }
        let mut p = skip_space(b, 0);
        while p < b.len() {
            let end = b[p..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(b.len(), |e| p + e);
            let line = String::from_utf8_lossy(&b[p..end]);
            let line = line.trim_end_matches('\r');
            let fields: Vec<&str> = line.splitn(4, '\t').collect();
            if fields.len() < 3 {
                return; // "Unknown syntax … Stopping"
            }
            let (w1, w2) = (fields[0], fields[1]);
            let w3 = fields[2];
            let w4 = fields.get(3).copied().unwrap_or("");
            let has_script = fields.len() > 3
                && w2
                    .get(..6)
                    .is_some_and(|s| s.eq_ignore_ascii_case("script"));
            let mut next = Some(end);
            if has_script {
                next = skip_script(b, p);
            } else if fields.len() > 3
                && (w2.eq_ignore_ascii_case("monster") || w2.eq_ignore_ascii_case("boss_monster"))
            {
                self.parse_mob(w1, w2, w3, w4, file, mobs, rules);
            }
            match next {
                Some(n) => p = skip_space(b, n),
                None => return,
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn parse_mob(
        &mut self,
        w1: &str,
        w2: &str,
        w3: &str,
        w4: &str,
        file: &Path,
        mobs: &MobDb,
        rules: &Rules,
    ) {
        let at: Vec<&str> = w1.split(',').collect();
        let map: String = at[0].chars().take(15).collect();
        // The map must be one this map server loads (mapindex + map list).
        if !self.maps.contains(&map) {
            return;
        }
        let coord = |i: usize| at.get(i).and_then(|s| scan_int(s)).unwrap_or(0);
        let (x, y, xs, ys) = (coord(1), coord(2), coord(3), coord(4));
        let name_lv: Vec<&str> = w3.splitn(2, ',').collect();
        let level = name_lv.get(1).and_then(|s| scan_int(s));
        let a: Vec<&str> = w4.split(',').collect();
        let Some(num) = a.get(1).and_then(|s| scan_int(s)) else {
            return;
        };
        let sprite: String = a[0].chars().take(23).collect();
        let mob = match c_int(sprite.trim()) {
            Some(id) => mobs.get(u32::try_from(id).unwrap_or(0)),
            None => mobs.by_aegis(sprite.trim()),
        };
        let Some(mob) = mob else { return };
        if !(1..=1000).contains(&num) {
            return;
        }
        let delay_given = a.get(2).and_then(|s| scan_int(s));
        let mut delay = delay_given.unwrap_or(5000);
        if delay_given.is_some() && delay != 5000 && delay < rules.respawn_min {
            delay = 5000;
        }
        let boss = w2.eq_ignore_ascii_case("boss_monster");
        let mut variance = a.get(3).and_then(|s| scan_int(s)).unwrap_or(0);
        if (rules.variance & 1 == 0 && boss) || (rules.variance & 2 == 0 && !boss) {
            variance = 0;
        }
        if level == Some(0)
            || !(0..=0xfff_ffff).contains(&delay)
            || !(0..=0xfff_ffff).contains(&variance)
        {
            return;
        }
        let mut amount = num;
        if amount > 1 && rules.count_rate != 100 {
            amount = (amount * rules.count_rate / 100).max(1);
        }
        let clamp = |v: i64| v.clamp(0, i64::from(u16::MAX)) as u16;
        self.spawns.push(Spawn {
            map,
            x: clamp(x),
            y: clamp(y),
            xs: clamp(xs),
            ys: clamp(ys),
            mob_id: mob.id,
            amount: amount as u32,
            delay: delay as u32,
            variance: variance as u32,
            boss,
            name: name_lv[0].to_string(),
            level: level.and_then(|l| u32::try_from(l).ok()),
            file: file.to_path_buf(),
        });
    }

    pub fn of_mob(&self, mob_id: u32) -> impl Iterator<Item = &Spawn> {
        self.by_mob
            .get(&mob_id)
            .into_iter()
            .flatten()
            .map(|&i| &self.spawns[i])
    }

    pub fn on_map(&self, map: &str) -> impl Iterator<Item = &Spawn> {
        self.by_map
            .get(map)
            .into_iter()
            .flatten()
            .map(|&i| &self.spawns[i])
    }

    /// `mob_add_spawn`: monsters of one kind per map, most first.
    pub fn maps_of(&self, mob_id: u32) -> Vec<(String, u32)> {
        let mut per: Vec<(String, u32)> = Vec::new();
        for s in self.of_mob(mob_id) {
            match per.iter_mut().find(|(m, _)| *m == s.map) {
                Some((_, n)) => *n += s.amount,
                None => per.push((s.map.clone(), s.amount)),
            }
        }
        per.sort_by_key(|p| std::cmp::Reverse(p.1));
        per
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use serde_json::json;

    fn mobs() -> MobDb {
        let mut db = Db::default();
        for (id, aegis) in [(1002, "PORING"), (1039, "BAPHOMET"), (1113, "DROPS")] {
            db.entries.insert(id, json!({"Id": id, "AegisName": aegis}));
        }
        MobDb::from_db(db).unwrap()
    }

    fn parse(text: &str, rules: Rules) -> Spawns {
        let mut s = Spawns {
            maps: vec!["prt_fild08".into(), "prt_maze03".into()],
            ..Default::default()
        };
        s.parse_file(text.as_bytes(), Path::new("t.txt"), &mobs(), &rules);
        s.index();
        s
    }

    const DEFAULT: Rules = Rules {
        count_rate: 100,
        respawn_min: 1000,
        variance: 1,
    };

    #[test]
    fn spawn_lines_like_the_map_server() {
        let text = "// header\n\
            prt_fild08,0,0\tmonster\tPoring\t1002,50\n\
            /* a block\n comment */\n\
            prt_maze03,0,0,0,0\tboss_monster\tBaphomet\t1039,1,7200000,600000\n\
            prt_fild08,100,100,10,10\tmonster\tDrops,30\tDROPS,5,500,1000\n\
            unknown_map,0,0\tmonster\tPoring\t1002,10\n\
            prt_fild08,0,0\tmonster\tGhost\t9999,10\n\
            prt_fild08,150,150,4\tscript\tFake\t-1,{\n\
            \tmes \"} not the end\";\n\
            \t// }\n\
            prt_fild08,0,0\tmonster\tIn a script\t1002,1\n\
            \tif (1) { end; }\n\
            }\n\
            prt_fild08,0,0\tmonster\tAfter\t0x3EA,2\n";
        let s = parse(text, DEFAULT);
        let got: Vec<_> = s
            .spawns
            .iter()
            .map(|x| (x.mob_id, x.amount, x.delay, x.variance, x.boss))
            .collect();
        assert_eq!(
            got,
            [
                (1002, 50, 5000, 0, false),
                (1039, 1, 7_200_000, 600_000, true),
                (1113, 5, 5000, 0, false),
                (1002, 2, 5000, 0, false),
            ],
            "unknown map/monster skipped, script body skipped, delay below mob_respawn_time = 5 s, \
             variance only for bosses, hex id"
        );
        assert_eq!(
            (s.spawns[2].level, s.spawns[2].x, s.spawns[2].xs),
            (Some(30), 100, 10)
        );
        assert_eq!(s.maps_of(1002), [("prt_fild08".to_string(), 52)]);
    }

    #[test]
    fn count_rate_and_a_broken_line_ends_the_file() {
        let s = parse(
            "prt_fild08,0,0\tmonster\tPoring\t1002,50\nprt_fild08,0,0\tmonster\tPoring\t1002,1\nbroken line\nprt_fild08,0,0\tmonster\tPoring\t1002,7\n",
            Rules {
                count_rate: 50,
                respawn_min: 1000,
                variance: 3,
            },
        );
        assert_eq!(
            s.spawns.iter().map(|x| x.amount).collect::<Vec<_>>(),
            [25, 1],
            "a single monster stays 1"
        );
    }
}
