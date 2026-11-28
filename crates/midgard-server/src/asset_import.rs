//! Importing client assets, shared by `midgardcp assets import` and the staff upload (`/admin/assets/import`).
//!
//! The import runs into a staging folder inside `<data_dir>/assets` and then replaces each kind (`item/`,
//! `collection/`, `map/`, `mob/`, `item-text.json`) by a rename, so pages never see half an import; `site/` (the
//! landing page banner) is not touched. An import is always complete: a kind the source lacks is removed, so the
//! manifest matches the files. The manifest is written last: its new version makes browsers reload.
//!
//! An upload is a ZIP of what `scripts/extract-client-assets.sh` writes. Only the paths the import reads are
//! extracted, with limits on entries and size, and no path can leave the target folder.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use midgard_assets::encoding_rs::Encoding;
use serde::Serialize;

#[derive(Debug, Clone, Default, Serialize, utoipa::ToSchema)]
pub struct ImportSummary {
    /// Items in the client's itemInfo.
    pub items: usize,
    pub icons: usize,
    pub pictures: usize,
    pub maps: usize,
    pub mobs: usize,
    pub missing_icons: usize,
    pub unreadable: usize,
    pub seconds: f64,
}

/// Kinds an import replaces (folders or files directly under `assets/`).
const KINDS: &[&str] = &[
    "item",
    "collection",
    "map",
    "mob",
    midgard_assets::ITEM_TEXT_FILE,
];

/// `item_info` in priority order; empty = `<from>/iteminfo/*.lua` by file name (the extract script numbers them).
pub fn run(
    assets: &Path,
    from: &Path,
    item_info: &[PathBuf],
    encoding: &'static Encoding,
) -> Result<ImportSummary> {
    let started = std::time::Instant::now();
    let item_info = if item_info.is_empty() {
        let mut found: Vec<PathBuf> = std::fs::read_dir(from.join("iteminfo"))
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua")))
                    .collect()
            })
            .unwrap_or_default();
        found.sort();
        if found.is_empty() {
            bail!(
                "no itemInfo: pass --item-info, or put the files into iteminfo/ (the extract script does)"
            );
        }
        found
    } else {
        item_info.to_vec()
    };
    let info = midgard_assets::read_item_info(&item_info, encoding).context("itemInfo")?;

    std::fs::create_dir_all(assets).with_context(|| assets.display().to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stage = assets.join(format!(".staging-{stamp}"));
    let old = assets.join(format!(".old-{stamp}"));
    let result = (|| -> Result<ImportSummary> {
        let report = midgard_assets::import_item_icons(from, &info, &stage).context("icons")?;
        midgard_assets::write_item_text(&info, &stage).context("item texts")?;
        let mobs =
            midgard_assets::mob::import_mob_pictures(from, &stage).context("monster pictures")?;
        std::fs::create_dir_all(&old)?;
        for kind in KINDS {
            let live = assets.join(kind);
            if live.exists() {
                std::fs::rename(&live, old.join(kind))?;
            }
            let new = stage.join(kind);
            if new.exists() {
                std::fs::rename(&new, &live)?;
            }
        }
        crate::assets::write_manifest(assets, &report, mobs.pictures).context("manifest")?;
        Ok(ImportSummary {
            items: report.items,
            icons: report.icons,
            pictures: report.collection,
            maps: report.maps,
            mobs: mobs.pictures,
            missing_icons: report.missing_icons,
            unreadable: report.broken.len(),
            seconds: started.elapsed().as_secs_f64(),
        })
    })();
    let _ = std::fs::remove_dir_all(&stage);
    let _ = std::fs::remove_dir_all(&old);
    result
}

fn stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
pub struct ClientImport {
    /// Archives read, in `DATA.INI` order (the first wins).
    pub archives: Vec<String>,
    /// Listed in `DATA.INI` but not in the folder.
    pub missing_archives: Vec<String>,
    /// Entries encrypted with a GRF Editor key, skipped (use the unencrypted master client).
    pub encrypted_entries: usize,
    /// itemInfo files used, in priority order.
    pub item_info: Vec<String>,
    /// Monster sprites that could not be drawn (3D models have none; damaged files).
    pub monsters_not_rendered: usize,
}

/// Imports straight from a client folder: exports what the import reads into `tmp/client-*`, imports it, removes it.
pub fn run_client(
    assets: &Path,
    tmp: &Path,
    client_dir: &Path,
    item_info: &[String],
    encoding: &'static Encoding,
    on_import: &dyn Fn(),
) -> Result<(ClientImport, ImportSummary)> {
    let client = midgard_assets::client::ClientFs::open(client_dir)?;
    let stage = tmp.join(format!("client-{}", stamp()));
    let result = (|| {
        let export = midgard_assets::client::export(&client, item_info, &stage)?;
        if export.item_info.is_empty() {
            bail!(
                "no itemInfo in {}/System: name the files (assets.item_info, --item-info)",
                client_dir.display()
            );
        }
        on_import();
        let summary = run(assets, &stage, &[], encoding)?;
        Ok((
            ClientImport {
                archives: export.archives,
                missing_archives: export.missing_archives,
                encrypted_entries: export.encrypted_entries,
                item_info: export.item_info,
                monsters_not_rendered: export.monsters_not_rendered,
            },
            summary,
        ))
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// Writes the upload ZIP (what the staff page takes) from a client folder.
pub fn pack(
    client_dir: &Path,
    item_info: &[String],
    out: &Path,
) -> Result<midgard_assets::client::ExportReport> {
    use std::io::Write;
    let client = midgard_assets::client::ClientFs::open(client_dir)?;
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = parent.join(format!(".midgard-pack-{}", stamp()));
    let result = (|| {
        let export = midgard_assets::client::export(&client, item_info, &stage)?;
        if export.item_info.is_empty() {
            bail!(
                "no itemInfo in {}/System: name the files with --item-info",
                client_dir.display()
            );
        }
        let mut files = Vec::new();
        collect(&stage, &mut files);
        files.sort();
        let tmp = out.with_extension("zip.part");
        let mut zip = zip::ZipWriter::new(
            std::fs::File::create(&tmp).with_context(|| tmp.display().to_string())?,
        );
        for f in &files {
            let rel = f.strip_prefix(&stage)?.to_string_lossy().replace('\\', "/");
            // PNG is compressed already; BMP and Lua shrink a lot.
            let method = if rel.ends_with(".png") {
                zip::CompressionMethod::Stored
            } else {
                zip::CompressionMethod::Deflated
            };
            zip.start_file(
                rel,
                zip::write::SimpleFileOptions::default().compression_method(method),
            )?;
            zip.write_all(&std::fs::read(f)?)?;
        }
        zip.finish()?;
        std::fs::rename(&tmp, out)?;
        Ok(export)
    })();
    let _ = std::fs::remove_dir_all(&stage);
    result
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.filter_map(Result::ok) {
            let p = e.path();
            if p.is_dir() {
                collect(&p, out);
            } else {
                out.push(p);
            }
        }
    }
}

/// Removes what an interrupted import left behind (server stopped mid-import): `tmp/assets-*` uploads and
/// `assets/.staging-*` / `.old-*` folders. Only leftovers older than six hours, so a CLI import that runs right now
/// keeps its staging folder.
pub fn clean_leftovers(data_dir: &Path) {
    let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(6 * 3600);
    for (dir, prefixes) in [
        (data_dir.join("tmp"), &["assets-", "client-"][..]),
        (data_dir.join("assets"), &[".staging-", ".old-"][..]),
    ] {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.filter_map(Result::ok) {
            let name = e.file_name().to_string_lossy().into_owned();
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| t < cutoff);
            if !old || !prefixes.iter().any(|p| name.starts_with(p)) {
                continue;
            }
            let path = e.path();
            let removed = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            match removed {
                Ok(()) => tracing::info!("removed leftover {}", path.display()),
                Err(err) => tracing::warn!("cannot remove leftover {}: {err}", path.display()),
            }
        }
    }
}

/// What an upload may contain; everything else in the ZIP is skipped.
fn wanted(path: &str) -> bool {
    let lower = path.to_lowercase();
    if let Some(rest) = lower.strip_prefix("data/texture/유저인터페이스/") {
        return ["item/", "collection/", "map/"].iter().any(|d| {
            rest.strip_prefix(d)
                .is_some_and(|f| !f.contains('/') && f.ends_with(".bmp"))
        });
    }
    for (dir, e) in [
        ("mob/", ".png"),
        ("datainfo/", ".lua"),
        ("iteminfo/", ".lua"),
    ] {
        if let Some(f) = lower.strip_prefix(dir) {
            return !f.contains('/') && f.ends_with(e) && f.len() > e.len();
        }
    }
    false
}

/// A ZIP entry name as a relative path below the import root: `\` as `/`, a leading folder before `data/`,
/// `mob/`, `datainfo/` or `iteminfo/` dropped (people zip the folder itself); `None` for anything absolute, with
/// `..`, or not wanted.
fn entry_path(raw: &[u8]) -> Option<String> {
    let name = match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        // Windows tools write the code page of the machine (Korean folder names in CP949).
        Err(_) => midgard_assets::encoding_rs::EUC_KR
            .decode(raw)
            .0
            .into_owned(),
    };
    let name = name.replace('\\', "/");
    if name.starts_with('/') || name.contains(':') {
        return None;
    }
    let parts: Vec<&str> = name
        .split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .collect();
    if parts.contains(&"..") {
        return None;
    }
    let start = parts.iter().position(|p| {
        ["data", "mob", "datainfo", "iteminfo"].contains(&p.to_lowercase().as_str())
    })?;
    let rel = parts[start..].join("/");
    let path = Path::new(&rel);
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
        || !wanted(&rel)
    {
        return None;
    }
    Some(rel)
}

#[derive(Debug, Default, Clone, Serialize, utoipa::ToSchema)]
pub struct UnzipStats {
    pub extracted: usize,
    pub skipped: usize,
}

pub const MAX_ENTRIES: usize = 400_000;
pub const MAX_UNPACKED: u64 = 4 * 1024 * 1024 * 1024;

/// Extracts the wanted entries of `zip` below `dest`.
pub fn unzip(zip: &Path, dest: &Path) -> Result<UnzipStats> {
    let file = std::fs::File::open(zip)?;
    let mut archive =
        zip::ZipArchive::new(std::io::BufReader::new(file)).context("not a ZIP file")?;
    if archive.len() > MAX_ENTRIES {
        bail!("the ZIP has more than {MAX_ENTRIES} entries");
    }
    let mut stats = UnzipStats::default();
    let mut total = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let Some(rel) = entry_path(entry.name_raw()) else {
            stats.skipped += 1;
            continue;
        };
        let target = dest.join(&rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // The declared size can lie; count what is really written.
        let mut out = std::fs::File::create(&target)?;
        let left = MAX_UNPACKED.saturating_sub(total);
        let written = std::io::copy(&mut (&mut entry).take(left + 1), &mut out)?;
        total += written;
        if total > MAX_UNPACKED {
            bail!("the ZIP unpacks to more than {} GiB", MAX_UNPACKED >> 30);
        }
        stats.extracted += 1;
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn entry_names_are_checked_and_normalised() {
        let ok = |s: &str| entry_path(s.as_bytes());
        assert_eq!(
            ok("client-assets/data/texture/유저인터페이스/item/빨간포션.bmp").as_deref(),
            Some("data/texture/유저인터페이스/item/빨간포션.bmp")
        );
        assert_eq!(
            ok("mob\\poring.png").as_deref(),
            Some("mob/poring.png"),
            "Windows separators"
        );
        assert_eq!(
            ok("iteminfo/01-iteminfo_import.lua").as_deref(),
            Some("iteminfo/01-iteminfo_import.lua")
        );
        for bad in [
            "../mob/poring.png",
            "/etc/passwd",
            "mob/../../x.png",
            "C:/mob/a.png",
            "mob/sub/a.png",
            "mob/a.exe",
            "data/texture/유저인터페이스/item/../../../../x.bmp",
            "readme.txt",
        ] {
            assert_eq!(ok(bad), None, "{bad}");
        }
        // CP949 bytes of 유저인터페이스 as a Windows ZIP tool writes them.
        let (cp949, _, _) = midgard_assets::encoding_rs::EUC_KR
            .encode("data\\texture\\유저인터페이스\\map\\prontera.bmp");
        assert_eq!(
            entry_path(&cp949).as_deref(),
            Some("data/texture/유저인터페이스/map/prontera.bmp")
        );
    }

    #[test]
    fn unzip_keeps_only_wanted_files_and_limits_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        let mut w = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, body) in [
            ("x/mob/poring.png", &b"png"[..]),
            ("x/../evil.png", b"no"),
            ("x/notes.txt", b"no"),
        ] {
            w.start_file(name, opts).unwrap();
            w.write_all(body).unwrap();
        }
        w.finish().unwrap();
        let out = dir.path().join("out");
        let s = unzip(&path, &out).unwrap();
        assert_eq!((s.extracted, s.skipped), (1, 2));
        assert_eq!(std::fs::read(out.join("mob/poring.png")).unwrap(), b"png");
        assert!(!dir.path().join("evil.png").exists());
    }
}
