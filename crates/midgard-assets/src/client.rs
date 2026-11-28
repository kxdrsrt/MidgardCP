//! Reading a Ragnarok client folder directly (with RustyGRF): `DATA.INI`, its archives and loose files, resolved the
//! way the client does it (measured by RustyGRF on the 2018-06-20 client: the lowest `DATA.INI` index wins, archives
//! win over loose files in `data/`).
//!
//! [`export`] writes what the import reads (`data/texture/유저인터페이스/{item,collection,map}/*.bmp`,
//! `mob/<sprite>.png`, `datainfo/*.lua`, `iteminfo/NN-*.lua`) into a folder; it replaces
//! `scripts/extract-client-assets.sh` and needs neither the `rgrf` program nor an extracted client.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rgrf_core::{Archive, GrfPath, NameMode};
use rgrf_formats::render::{Part, bounds_of_parts, render_parts};

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("{0}: no DATA.INI (is this a client folder?)")]
    NoDataIni(PathBuf),
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("{0}: {1}")]
    Archive(String, rgrf_core::Error),
    #[error(
        "{0} is encrypted (GRF Editor key): point MidgardCP at the unencrypted master client, not at the published one"
    )]
    Encrypted(String),
    #[error("{0}")]
    ItemInfo(String),
}

#[derive(Debug, Clone)]
enum Source {
    Archive(usize, usize),
    Loose(PathBuf),
}

/// An opened client: every file path the client would see, with where it comes from.
pub struct ClientFs {
    dir: PathBuf,
    archives: Vec<(String, Archive)>,
    /// Listed in `DATA.INI` but not in the folder (the client skips them too).
    missing: Vec<String>,
    /// Entries encrypted with GRF Editor's scheme: skipped (without the key they cannot be read).
    encrypted: usize,
    /// [`GrfPath::key`] → the winning file and its name as stored.
    files: HashMap<Vec<u8>, (Source, GrfPath)>,
}

/// `name` in `dir`, ignoring ASCII case (Windows clients copied to Linux keep their mixed case).
pub fn find_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.exists() {
        return Some(exact);
    }
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .find_map(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
                .then(|| e.path())
        })
}

/// Archive names in `DATA.INI`, the one the client prefers (lowest index) first.
pub fn data_ini_archives(ini: &[u8]) -> Vec<String> {
    let mut items = rgrf_core::dataini::DataIni::parse(ini).items();
    items.sort_by_key(|i| i.index);
    items.into_iter().map(|i| i.name).collect()
}

/// A path as typed (`/` or `\`, Korean as UTF-8) → the client's bytes.
fn grf_path(path: &str) -> Option<GrfPath> {
    GrfPath::from_display(&path.replace('/', "\\"), NameMode::Cp949)
}

fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.filter_map(Result::ok) {
        let p = e.path();
        if p.is_dir() {
            walk(&p, base, out);
        } else if let Ok(rel) = p.strip_prefix(base) {
            // macOS tools may store Korean names decomposed; CP949 only has the composed syllables.
            let rel: String =
                unicode_normalization::UnicodeNormalization::nfc(rel.to_string_lossy().as_ref())
                    .collect();
            out.push((rel.replace('/', "\\"), p));
        }
    }
}

impl ClientFs {
    pub fn open(dir: &Path) -> Result<Self, ClientError> {
        let ini_path =
            find_ci(dir, "DATA.INI").ok_or_else(|| ClientError::NoDataIni(dir.to_path_buf()))?;
        let ini = std::fs::read(&ini_path).map_err(|e| ClientError::Io(ini_path.clone(), e))?;
        let mut archives = Vec::new();
        let mut missing = Vec::new();
        let mut encrypted = 0;
        let mut files: HashMap<Vec<u8>, (Source, GrfPath)> = HashMap::new();
        for name in data_ini_archives(&ini) {
            let Some(path) = find_ci(dir, &name) else {
                missing.push(name);
                continue;
            };
            let arc = Archive::open(&path).map_err(|e| match e {
                rgrf_core::Error::EncryptedTable => ClientError::Encrypted(name.clone()),
                e => ClientError::Archive(name.clone(), e),
            })?;
            let n = archives.len();
            for (key, idxs) in arc.index_by_key() {
                let Some(&i) = idxs.last() else { continue };
                let entry = &arc.entries()[i];
                if arc.entry_encrypted(i) {
                    encrypted += 1;
                    continue;
                }
                if entry.is_file() {
                    files
                        .entry(key)
                        .or_insert_with(|| (Source::Archive(n, i), entry.name.clone()));
                }
            }
            archives.push((name, arc));
        }
        if let Some(data) = find_ci(dir, "data").filter(|d| d.is_dir()) {
            let mut loose = Vec::new();
            walk(&data, dir, &mut loose);
            for (rel, p) in loose {
                if let Some(name) = GrfPath::from_display(&rel, NameMode::Cp949) {
                    files.entry(name.key()).or_insert((Source::Loose(p), name));
                }
            }
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            archives,
            missing,
            encrypted,
            files,
        })
    }

    /// Archive file names in priority order (the first wins).
    pub fn archives(&self) -> Vec<String> {
        self.archives.iter().map(|(n, _)| n.clone()).collect()
    }

    fn read_source(&self, source: &Source) -> Option<Vec<u8>> {
        match source {
            Source::Archive(a, i) => self.archives[*a].1.read(*i).ok().map(|d| d.data),
            Source::Loose(p) => std::fs::read(p).ok(),
        }
    }

    /// A file by its client path (`data\sprite\몬스터\poring.spr`; `/` works too).
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        let (source, _) = self.files.get(&grf_path(path)?.key())?;
        self.read_source(source)
    }

    /// Files directly in `dir` (client path) ending in `ext` (lower case, with the dot): (file name, full path key).
    fn list(&self, dir: &str, ext: &str) -> Vec<(String, Vec<u8>)> {
        let Some(prefix) = grf_path(&format!("{}\\", dir.trim_end_matches(['/', '\\']))) else {
            return Vec::new();
        };
        let prefix = prefix.key();
        let mut out: Vec<(String, Vec<u8>)> = self
            .files
            .iter()
            .filter_map(|(key, (_, name))| {
                let rest = key.strip_prefix(prefix.as_slice())?;
                if rest.contains(&b'\\') || !rest.ends_with(ext.as_bytes()) {
                    return None;
                }
                let full = name.display(NameMode::Cp949);
                let file = full.rsplit('\\').next()?.to_string();
                Some((file, key.clone()))
            })
            .collect();
        out.sort();
        out
    }

    /// Every file under `dir` (client path, recursive): its name as text (`/` separators) and key.
    fn list_tree(&self, dir: &str) -> Vec<(String, Vec<u8>)> {
        let Some(prefix) = grf_path(&format!("{}\\", dir.trim_end_matches(['/', '\\']))) else {
            return Vec::new();
        };
        let prefix = prefix.key();
        let mut out: Vec<(String, Vec<u8>)> = self
            .files
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .map(|(key, (_, name))| {
                (
                    name.display(NameMode::Cp949).replace('\\', "/"),
                    key.clone(),
                )
            })
            .collect();
        out.sort();
        out
    }

    fn read_key(&self, key: &[u8]) -> Option<Vec<u8>> {
        self.read_source(&self.files.get(key)?.0)
    }

    /// `itemInfo` files next to the executable (`System/iteminfo*.lua` or `.lub`), by name.
    pub fn item_info_candidates(&self) -> Vec<PathBuf> {
        let Some(system) = find_ci(&self.dir, "System") else {
            return Vec::new();
        };
        let mut out: Vec<PathBuf> = std::fs::read_dir(system)
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| {
                        let n = p
                            .file_name()
                            .map(|n| n.to_string_lossy().to_lowercase())
                            .unwrap_or_default();
                        n.starts_with("iteminfo") && (n.ends_with(".lua") || n.ends_with(".lub"))
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.sort();
        out
    }
}

/// Lua source with the client's original string bytes: compiled files (`.lub`) are decompiled, text stays as is.
/// Strings go through Latin-1 so their bytes (CP949, or Windows-1252 in translated clients) survive unchanged and
/// the import decodes them like a text file.
pub fn lua_source(bytes: &[u8]) -> Option<Vec<u8>> {
    if !bytes.starts_with(b"\x1bLua") {
        return Some(bytes.to_vec());
    }
    let chunk = rgrf_formats::luac::parse_any(bytes).ok()?;
    let text = rgrf_formats::luadec::decompile(&chunk, &|b: &[u8]| {
        b.iter().map(|&c| char::from(c)).collect()
    });
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        match u8::try_from(u32::from(c)) {
            Ok(b) => out.push(b),
            Err(_) => out.extend_from_slice(c.to_string().as_bytes()),
        }
    }
    Some(out)
}

/// The monster as the client draws it first: action 0 (standing, facing south), frame 0, on the canvas of the whole
/// action (like `rgrf act render --action 0 --frame 0`).
fn render_still(act: &[u8], spr: &[u8]) -> Option<image::RgbaImage> {
    let act = rgrf_formats::act::Act::parse(act).ok()?;
    let spr = rgrf_formats::spr::Spr::parse(spr).ok()?;
    let parts = [Part::new(&act, &spr)];
    let frames = act.actions.first()?.frames.len();
    let bounds = bounds_of_parts(&parts, 0, 0..frames).ok()??;
    let canvas = render_parts(&parts, 0, 0, bounds).ok()?;
    image::RgbaImage::from_raw(canvas.width, canvas.height, canvas.pixels)
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ExportReport {
    pub archives: Vec<String>,
    pub missing_archives: Vec<String>,
    /// Encrypted entries that were skipped.
    pub encrypted_entries: usize,
    pub pictures: usize,
    pub monsters: usize,
    pub monsters_not_rendered: usize,
    pub item_info: Vec<String>,
}

const UI: &str = "data\\texture\\유저인터페이스";
const MOB: &str = "data\\sprite\\몬스터";

/// Writes the files the import reads from `client` into `dest` (see the module comment). `item_info` in priority
/// order: files on disk, or client paths; empty = the only `System/iteminfo*` file (an error if there are several,
/// because only the client executable knows which it loads).
pub fn export(
    client: &ClientFs,
    item_info: &[String],
    dest: &Path,
) -> Result<ExportReport, ClientError> {
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e| ClientError::Io(p, e)
    };
    let mut report = ExportReport {
        archives: client.archives(),
        missing_archives: client.missing.clone(),
        encrypted_entries: client.encrypted,
        ..ExportReport::default()
    };

    let infos: Vec<(String, Vec<u8>)> = if item_info.is_empty() {
        let found = client.item_info_candidates();
        match found.as_slice() {
            [one] => vec![(
                one.display().to_string(),
                std::fs::read(one).map_err(io(one))?,
            )],
            [] => Vec::new(),
            many => {
                return Err(ClientError::ItemInfo(format!(
                    "several itemInfo files; name them in priority order: {}",
                    many.iter()
                        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
    } else {
        let mut v = Vec::new();
        for name in item_info {
            let on_disk = [PathBuf::from(name), client.dir.join(name)]
                .into_iter()
                .find(|p| p.is_file());
            let bytes = match on_disk {
                Some(p) => std::fs::read(&p).map_err(io(&p))?,
                None => client.read(name).ok_or_else(|| {
                    ClientError::ItemInfo(format!("{name}: not found in the client"))
                })?,
            };
            v.push((name.clone(), bytes));
        }
        v
    };
    let dir = dest.join("iteminfo");
    std::fs::create_dir_all(&dir).map_err(io(&dir))?;
    for (n, (name, bytes)) in infos.iter().enumerate() {
        let src = lua_source(bytes).ok_or_else(|| {
            ClientError::ItemInfo(format!("{name}: compiled Lua that cannot be read"))
        })?;
        let stem = Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let out = dir.join(format!("{:02}-{stem}.lua", n + 1));
        std::fs::write(&out, src).map_err(io(&out))?;
        report.item_info.push(name.clone());
    }

    for kind in ["item", "collection", "map"] {
        let src = format!("{UI}\\{kind}");
        let out = dest.join("data/texture/유저인터페이스").join(kind);
        std::fs::create_dir_all(&out).map_err(io(&out))?;
        for (file, key) in client.list(&src, ".bmp") {
            if file.contains(['/', '\\']) || file.starts_with('.') {
                continue;
            }
            if let Some(bytes) = client.read_key(&key) {
                let p = out.join(&file);
                std::fs::write(&p, bytes).map_err(io(&p))?;
                report.pictures += 1;
            }
        }
    }

    let datainfo = dest.join("datainfo");
    std::fs::create_dir_all(&datainfo).map_err(io(&datainfo))?;
    for f in ["npcidentity", "jobname"] {
        let found = [
            "data\\luafiles514\\lua files\\datainfo",
            "data\\lua files\\datainfo",
        ]
        .iter()
        .flat_map(|d| [format!("{d}\\{f}.lub"), format!("{d}\\{f}.lua")])
        .find_map(|p| client.read(&p));
        if let Some(src) = found.as_deref().and_then(lua_source) {
            let p = datainfo.join(format!("{f}.lua"));
            std::fs::write(&p, src).map_err(io(&p))?;
        }
    }

    let mob = dest.join("mob");
    std::fs::create_dir_all(&mob).map_err(io(&mob))?;
    let acts = client.list(MOB, ".act");
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(16);
    let chunk = acts.len().div_ceil(threads).max(1);
    let results: Vec<(usize, usize)> = std::thread::scope(|s| {
        let handles: Vec<_> = acts
            .chunks(chunk)
            .map(|part| {
                let mob = &mob;
                s.spawn(move || {
                    let (mut ok, mut failed) = (0, 0);
                    for (file, key) in part {
                        let stem = file[..file.len() - 4].to_lowercase();
                        let spr = client.read(&format!("{MOB}\\{stem}.spr"));
                        let still = client
                            .read_key(key)
                            .zip(spr)
                            .and_then(|(act, spr)| render_still(&act, &spr));
                        match still.map(|img| {
                            img.save_with_format(
                                mob.join(format!("{stem}.png")),
                                image::ImageFormat::Png,
                            )
                        }) {
                            Some(Ok(())) => ok += 1,
                            _ => failed += 1,
                        }
                    }
                    (ok, failed)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or((0, 0)))
            .collect()
    });
    for (ok, failed) in results {
        report.monsters += ok;
        report.monsters_not_rendered += failed;
    }
    Ok(report)
}

/// Folders zrenderer reads (its RESOURCES.md): body, head, headgear, garment, shield, weapon sprites and palettes.
const RENDER_DIRS: &[&str] = &[
    "data\\sprite\\인간족",
    "data\\sprite\\도람족",
    "data\\sprite\\방패",
    "data\\sprite\\로브",
    "data\\sprite\\악세사리",
    "data\\palette",
    "data\\imf",
];
/// Lua tables zrenderer resolves ids with (`.lub` or `.lua`), under `data\luafiles514\lua files\`.
const RENDER_LUA: &[&str] = &[
    "datainfo\\accessoryid",
    "datainfo\\accname",
    "datainfo\\accname_f",
    "datainfo\\spriterobeid",
    "datainfo\\spriterobename",
    "datainfo\\spriterobename_f",
    "datainfo\\weapontable",
    "datainfo\\weapontable_f",
    "datainfo\\jobidentity",
    "datainfo\\npcidentity",
    "datainfo\\jobname",
    "datainfo\\jobname_f",
    "datainfo\\shadowtable",
    "datainfo\\shadowtable_f",
    "skillinfoz\\jobinheritlist",
    "spreditinfo\\2dlayerdir_f",
    "spreditinfo\\biglayerdir_female",
    "spreditinfo\\biglayerdir_male",
    "spreditinfo\\_new_2dlayerdir_f",
    "spreditinfo\\_new_biglayerdir_female",
    "spreditinfo\\_new_biglayerdir_male",
    "spreditinfo\\_new_smalllayerdir_female",
    "spreditinfo\\_new_smalllayerdir_male",
    "spreditinfo\\smalllayerdir_female",
    "spreditinfo\\smalllayerdir_male",
    "offsetitempos\\offsetitempos_f",
    "offsetitempos\\offsetitempos",
];

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct RenderReport {
    pub files: usize,
    pub bytes: u64,
    /// Lua tables zrenderer needs that the client lacks (old clients have fewer).
    pub missing_lua: Vec<String>,
}

/// Writes the files zrenderer reads into `dest` (paths as UTF-8, `/` separators, the archive's case), replacing
/// what was there. The Lua tables are copied as they are (zrenderer runs compiled Lua itself).
pub fn export_render_resources(
    client: &ClientFs,
    dest: &Path,
) -> Result<RenderReport, ClientError> {
    let io = |p: &Path| {
        let p = p.to_path_buf();
        move |e| ClientError::Io(p, e)
    };
    let mut report = RenderReport::default();
    let mut files: Vec<(String, Vec<u8>)> = RENDER_DIRS
        .iter()
        .flat_map(|d| client.list_tree(d))
        .collect();
    files.extend(
        client
            .list_tree("data\\sprite")
            .into_iter()
            .filter(|(n, _)| {
                let lower = n.to_lowercase();
                lower == "data/sprite/shadow.spr" || lower == "data/sprite/shadow.act"
            }),
    );
    for lua in RENDER_LUA {
        let base = format!("data\\luafiles514\\lua files\\{lua}");
        let found = [".lub", ".lua"].iter().find_map(|ext| {
            let p = format!("{base}{ext}");
            grf_path(&p).and_then(|g| {
                client
                    .files
                    .get(&g.key())
                    .map(|_| (p.replace('\\', "/"), g.key()))
            })
        });
        match found {
            Some(f) => files.push(f),
            None => report.missing_lua.push(format!("{lua}.lub")),
        }
    }
    for (name, key) in files {
        // Archive names are relative client paths; refuse anything that is not.
        if name.split('/').any(|p| p.is_empty() || p == "..") || name.contains(':') {
            continue;
        }
        let Some(bytes) = client.read_key(&key) else {
            continue;
        };
        let path = dest.join(&name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(io(parent))?;
        }
        std::fs::write(&path, &bytes).map_err(io(&path))?;
        report.files += 1;
        report.bytes += bytes.len() as u64;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_lua_stays_and_names_map_to_client_bytes() {
        assert_eq!(lua_source(b"tbl = {}").as_deref(), Some(&b"tbl = {}"[..]));
        assert_eq!(
            grf_path("data/texture/유저인터페이스/item")
                .unwrap()
                .as_bytes(),
            b"data\\texture\\\xc0\xaf\xc0\xfa\xc0\xce\xc5\xcd\xc6\xe4\xc0\xcc\xbd\xba\\item"
        );
    }

    #[test]
    fn compiled_lua_keeps_the_string_bytes() {
        let src = b"tbl = { [501] = { identifiedResourceName = \"\xbb\xa1\xb0\xa3\xc6\xf7\xbc\xc7\", identifiedDisplayName = \"Po\xe7\xe3o\" } }";
        let lub = rgrf_formats::luac::dump(
            &rgrf_formats::luacomp::compile(src, b"@itemInfo.lua").unwrap(),
        );
        assert!(lub.starts_with(b"\x1bLua"));
        let text = lua_source(&lub).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("i.lua");
        std::fs::write(&f, text).unwrap();
        let info = crate::read_item_info(&[f], encoding_rs::WINDOWS_1252).unwrap();
        assert_eq!(info[&501].resource, "빨간포션");
        assert_eq!(
            info[&501].display_name, "Poção",
            "Windows-1252 bytes survive"
        );
    }

    #[test]
    fn loose_files_are_read_when_no_archive_has_them() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("DATA.INI"), b"[Data]\r\n0=missing.grf\r\n").unwrap();
        let ui = dir.path().join("data/texture/유저인터페이스/item");
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(ui.join("빨간포션.bmp"), b"BM").unwrap();
        let c = ClientFs::open(dir.path()).unwrap();
        assert_eq!(
            c.read("DATA\\Texture\\유저인터페이스\\item\\빨간포션.BMP")
                .as_deref(),
            Some(&b"BM"[..])
        );
        assert_eq!(c.list(&format!("{UI}\\item"), ".bmp")[0].0, "빨간포션.bmp");
        assert!(ClientFs::open(&dir.path().join("nothing")).is_err());
    }
}
