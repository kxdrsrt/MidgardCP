//! War of Emperium schedule from Euphy's WoE controller (`npc/custom/woe_controller.txt`, NPC `WOE_CONTROL`), the
//! controller most servers use instead of rAthena's hard-coded `agit_controller.txt`. Its sessions live in the
//! global variable `$WOE_CONTROL` (table `mapreg`): groups of day (0 = Sunday), start hour, end hour and a bit mask
//! over the castles in the order the script's `Castle("<map>", …)` calls define them in `OnInit` (castles inside
//! `if (checkre(0)) { … }` only on renewal servers, a map defined twice once, at most 62).

use std::path::{Path, PathBuf};

use midgard_core::GameMode;

/// The castle maps behind the bits of `$WOE_CONTROL`, or `None` when no loaded NPC file defines `WOE_CONTROL`.
pub fn controller_castles(root: &Path, files: &[PathBuf], mode: GameMode) -> Option<Vec<String>> {
    for f in files {
        let Ok(bytes) = std::fs::read(root.join(f)) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let Some(start) = text.find("\tscript\tWOE_CONTROL\t") else {
            continue;
        };
        return Some(castle_order(&text[start..], mode));
    }
    None
}

fn castle_order(script: &str, mode: GameMode) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // One entry per open `{` inside OnInit: does code in this block run on this server?
    let mut active: Vec<bool> = Vec::new();
    for line in script.lines().skip(1) {
        let line = line.split("//").next().unwrap_or("").trim();
        if line.starts_with("setarray .Days$") {
            break;
        }
        let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
        let runs = active.iter().all(|&a| a);
        if runs
            && let Some(rest) = compact.strip_prefix("Castle(\"")
            && let Some(end) = rest.find('"')
        {
            let map = rest[..end].to_string();
            if !out.contains(&map) && out.len() < 62 {
                out.push(map);
            }
        }
        for c in compact.chars() {
            match c {
                '{' => active.push(if compact.starts_with("if(checkre(0))") {
                    mode == GameMode::Renewal
                } else if compact.starts_with("if(!checkre(0))") {
                    mode == GameMode::PreRenewal
                } else {
                    true
                }),
                '}' => {
                    active.pop();
                }
                _ => {}
            }
        }
    }
    out
}

/// `$WOE_CONTROL` values in groups of four; incomplete groups are left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// 0 = Sunday … 6 = Saturday (`DT_DAYOFWEEK`).
    pub day: u8,
    pub start_hour: u8,
    pub end_hour: u8,
    /// Bit i = castle i of [`controller_castles`].
    pub castles: u64,
}

pub fn sessions(values: &[i64]) -> Vec<Session> {
    values
        .as_chunks::<4>()
        .0
        .iter()
        .filter_map(|c| {
            Some(Session {
                day: u8::try_from(c[0]).ok().filter(|d| *d < 7)?,
                start_hour: u8::try_from(c[1]).ok().filter(|h| *h < 24)?,
                end_hour: u8::try_from(c[2]).ok().filter(|h| *h <= 24)?,
                castles: u64::try_from(c[3]).ok()?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "-\tscript\tWOE_CONTROL\t-1,{\nOnInit:\n\
        \tRegion(\"Prontera\");\n\
        \t\tCastle(\"prtg_cas01\", \"a\", \"b\", \"prt_gld\",134,65);\n\
        \t\t// Castle(\"commented\", …);\n\
        \t\tCastle(\"prtg_cas02\", \"a\", \"b\", \"prt_gld\",240,128);\n\
        \t\tCastle(\"prtg_cas01\", \"again\", \"b\", \"prt_gld\",1,1);\n\
        \tif (checkre(0)) {\n\
        \t\tCastle(\"te_prtcas01\", \"a\", \"b\", \"te_prt_gld\",1,1);\n\
        \t}\n\
        \tCastle(\"payg_cas01\", \"a\", \"b\", \"pay_gld\",1,1);\n\
        \tsetarray .Days$[0],\"Sunday\";\n\
        \tCastle(\"after\", \"a\", \"b\", \"x\",1,1);\n}\n";

    #[test]
    fn castle_bits_follow_the_script() {
        assert_eq!(
            castle_order(SCRIPT, GameMode::PreRenewal),
            ["prtg_cas01", "prtg_cas02", "payg_cas01"]
        );
        assert_eq!(
            castle_order(SCRIPT, GameMode::Renewal),
            ["prtg_cas01", "prtg_cas02", "te_prtcas01", "payg_cas01"]
        );
        assert_eq!(
            sessions(&[0, 19, 20, 1023, 3, 19, 20, 1023, 9, 1]),
            [
                Session {
                    day: 0,
                    start_hour: 19,
                    end_hour: 20,
                    castles: 1023
                },
                Session {
                    day: 3,
                    start_hour: 19,
                    end_hour: 20,
                    castles: 1023
                }
            ],
            "the incomplete tail is left out"
        );
    }
}
