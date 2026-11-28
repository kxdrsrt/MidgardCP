//! Monster pictures: the client's `datainfo/npcidentity` (`JT_PORING = 1002`) and `datainfo/jobname`
//! (`[jobtbl.JT_PORING] = "Poring"`) say which sprite a monster id uses (several ids share one, e.g. event Porings),
//! and `scripts/extract-client-assets.sh` renders each monster sprite once to `mob/<sprite>.png`.

use std::collections::HashMap;
use std::path::Path;

use crate::{AssetError, write_webp};

/// `JT_NAME = 1002` anywhere in the file.
fn identities(src: &[u8]) -> HashMap<String, u32> {
    let mut out = HashMap::new();
    for line in src.split(|&b| b == b'\n') {
        let line = String::from_utf8_lossy(line);
        let line = line
            .split("--")
            .next()
            .unwrap_or("")
            .trim()
            .trim_end_matches(',');
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        if k.starts_with("JT_")
            && let Ok(id) = v.trim().parse::<u32>()
        {
            out.insert(k.to_string(), id);
        }
    }
    out
}

/// The bytes of a Lua 5.1 string literal starting after the opening quote (escapes resolved, unknown `\x` = `x`).
fn lua_string(b: &[u8]) -> Option<Vec<u8>> {
    let quote = *b.first()?;
    let mut out = Vec::new();
    let mut i = 1;
    while i < b.len() {
        match b[i] {
            c if c == quote => return Some(out),
            b'\\' => {
                i += 1;
                let c = *b.get(i)?;
                out.push(match c {
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'r' => b'\r',
                    other => other,
                });
            }
            c => out.push(c),
        }
        i += 1;
    }
    None
}

/// `[jobtbl.JT_NAME] = "sprite"` → (JT_NAME, sprite bytes in CP949).
fn job_names(src: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for line in src.split(|&b| b == b'\n') {
        let Some(start) = line.windows(8).position(|w| w == b"[jobtbl.") else {
            continue;
        };
        let rest = &line[start + 8..];
        let Some(end) = rest.iter().position(|&b| b == b']') else {
            continue;
        };
        let key = String::from_utf8_lossy(&rest[..end]).trim().to_string();
        let Some(q) = rest[end..].iter().position(|&b| b == b'"' || b == b'\'') else {
            continue;
        };
        if let Some(name) = lua_string(&rest[end + q..]) {
            out.push((key, name));
        }
    }
    out
}

/// Monster id → sprite name (UTF-8, ASCII lower-case, as the extracted file names).
pub fn sprites(npc_identity: &[u8], job_name: &[u8]) -> HashMap<u32, String> {
    let ids = identities(npc_identity);
    job_names(job_name)
        .into_iter()
        .filter_map(|(key, name)| {
            let id = *ids.get(&key)?;
            let name = encoding_rs::EUC_KR
                .decode(&name)
                .0
                .trim()
                .to_ascii_lowercase();
            (!name.is_empty()).then_some((id, name))
        })
        .collect()
}

#[derive(Debug, Default, Clone)]
pub struct MobReport {
    /// Ids the client maps to a sprite.
    pub mapped: usize,
    /// Of those, with a rendered picture (written to `mob/<id>.webp`).
    pub pictures: usize,
}

/// Reads `<from>/datainfo/{npcidentity,jobname}.lua` and `<from>/mob/*.png`; nothing to do without them.
pub fn import_mob_pictures(from: &Path, out: &Path) -> Result<MobReport, AssetError> {
    let read = |f: &str| std::fs::read(from.join("datainfo").join(f)).ok();
    let (Some(ids), Some(names)) = (read("npcidentity.lua"), read("jobname.lua")) else {
        return Ok(MobReport::default());
    };
    let map = sprites(&ids, &names);
    let mut pngs: HashMap<String, std::path::PathBuf> = HashMap::new();
    if let Ok(rd) = std::fs::read_dir(from.join("mob")) {
        for e in rd.filter_map(Result::ok) {
            let name = e.file_name().to_string_lossy().to_ascii_lowercase();
            if let Some(stem) = name.strip_suffix(".png") {
                pngs.insert(stem.to_string(), e.path());
            }
        }
    }
    let dir = out.join("mob");
    std::fs::create_dir_all(&dir).map_err(|e| AssetError::Io(dir.clone(), e))?;
    let mut report = MobReport {
        mapped: map.len(),
        ..MobReport::default()
    };
    for (id, sprite) in &map {
        let Some(src) = pngs.get(sprite) else {
            continue;
        };
        let img = image::open(src)
            .map_err(|e| AssetError::Image(src.clone(), e))?
            .to_rgba8();
        write_webp(&img, &dir.join(format!("{id}.webp")))?;
        report.pictures += 1;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_to_sprites_like_the_client() {
        let ids = b"jobtbl = {\n\tJT_PORING = 1002,\n\tJT_EVENT_PORING = 1847, -- event\n\tJT_HANGUL = 3000\n}\n";
        // CP949 for 포링 is \xc6\xf7\xb8\xb5; the second byte of a character may be 0x5c (`\\`), here escaped.
        let names = b"JobNameTable = {\n\t[jobtbl.JT_PORING] = \"Poring\",\n\t[jobtbl.JT_EVENT_PORING] = \"PORING\",\n\t[jobtbl.JT_HANGUL] = \"\xc6\xf7\xb8\xb5\",\n\t[jobtbl.JT_UNKNOWN] = \"x\"\n}\n";
        let m = sprites(ids, names);
        assert_eq!(m[&1002], "poring");
        assert_eq!(m[&1847], "poring", "event monsters reuse a sprite");
        assert_eq!(m[&3000], "포링");
        assert_eq!(m.len(), 3);
        assert_eq!(lua_string(b"\"a\\\\b\\\"c\" rest").unwrap(), b"a\\b\"c");
    }
}
