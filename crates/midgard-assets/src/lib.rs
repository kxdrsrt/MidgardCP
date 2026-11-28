//! Client assets for MidgardCP (docs/06-assets-and-rendering.md).
//!
//! Item icons come from an **extracted** client folder, so any GRF tool works (RustyGRF:
//! `scripts/extract-client-assets.sh`, or GRF Editor). The folder holds
//! `data/texture/유저인터페이스/item/<resource>.bmp` (24×24 icons) and `…/collection/<resource>.bmp` (the large
//! picture), named after the item's `identifiedResourceName` in the client's `itemInfo*.lua`. MidgardCP writes
//! lossless WebP with magenta (the client's "transparent" colour) cut out, one file per item id.

pub use encoding_rs;

pub mod client;
pub mod custom;
pub mod emblem;
pub mod lua;
pub mod mob;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use image::{ImageFormat, Rgba, RgbaImage};
use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum AssetError {
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("{0}: {1}")]
    Lua(PathBuf, lua::LuaError),
    #[error("{0}: no `tbl = {{ … }}` table (a compiled .lub? decompile it first)")]
    NoTable(PathBuf),
    #[error("{0}: {1}")]
    Image(PathBuf, image::ImageError),
}

/// What the client knows about an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemInfo {
    /// Resource name (UTF-8, decoded from CP949): the icon file name without `.bmp`.
    pub resource: String,
    pub display_name: String,
    /// `identifiedDescriptionName` lines with the client's `^RRGGBB` colour codes.
    pub description: Vec<String>,
    pub slots: u8,
}

/// Decodes client text: UTF-8 when it is valid, else the client's code page (`EUC-KR` for kRO-based clients).
fn decode_text(b: &[u8], encoding: &'static encoding_rs::Encoding) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => encoding.decode(b).0.into_owned(),
    }
}

/// A resource name: CP949, or UTF-8 when a decompiler wrote it so. Short CP949 names are often valid UTF-8 too
/// (회 = C8 B8 = "ȸ"), so UTF-8 counts only when it is ASCII or contains Hangul syllables.
fn resource_name(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) if s.is_ascii() || s.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c)) => {
            s.to_string()
        }
        _ => encoding_rs::EUC_KR.decode(b).0.into_owned(),
    }
}

/// Reads `itemInfo` files; for an id the **first** file that has it wins (the client's import file comes first).
/// Resource names are CP949 (file names in the GRF), or UTF-8 when a decompiler wrote them so; names and
/// descriptions use `text_encoding` unless they are valid UTF-8.
pub fn read_item_info(
    files: &[PathBuf],
    text_encoding: &'static encoding_rs::Encoding,
) -> Result<HashMap<u32, ItemInfo>, AssetError> {
    let mut out = HashMap::new();
    for f in files {
        let bytes = std::fs::read(f).map_err(|e| AssetError::Io(f.clone(), e))?;
        let table = lua::global_table(&bytes, "tbl")
            .map_err(|e| AssetError::Lua(f.clone(), e))?
            .ok_or_else(|| AssetError::NoTable(f.clone()))?;
        let lua::Value::Table(entries) = table else {
            continue;
        };
        for (key, item) in entries {
            let lua::Key::Num(id) = key else { continue };
            if id < 1.0 || id > f64::from(u32::MAX) || out.contains_key(&(id as u32)) {
                continue;
            }
            let text = |name: &str| {
                item.get(name)
                    .and_then(lua::Value::as_bytes)
                    .map(|b| decode_text(b, text_encoding).trim().to_string())
                    .filter(|s| !s.is_empty())
            };
            let Some(resource) = item
                .get("identifiedResourceName")
                .and_then(lua::Value::as_bytes)
                .map(|b| resource_name(b).trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let mut description: Vec<String> = match item.get("identifiedDescriptionName") {
                Some(lua::Value::Table(lines)) => lines
                    .iter()
                    .filter_map(|(_, v)| v.as_bytes())
                    .map(|b| decode_text(b, text_encoding).trim_end().to_string())
                    .collect(),
                _ => Vec::new(),
            };
            // Untranslated kRO entries say `{ "..." }` (8 041 of 14 714 in one tested client).
            if description
                .iter()
                .all(|l| l.trim().is_empty() || l.trim() == "...")
            {
                description.clear();
            }
            out.insert(
                id as u32,
                ItemInfo {
                    resource,
                    display_name: text("identifiedDisplayName").unwrap_or_default(),
                    description,
                    slots: item
                        .get("slotCount")
                        .and_then(lua::Value::as_num)
                        .unwrap_or(0.0)
                        .clamp(0.0, 8.0) as u8,
                },
            );
        }
    }
    Ok(out)
}

/// `item-text.json`: what the client shows for an item (name, description lines with `^RRGGBB` codes, slots),
/// so item pages read like the game. Written next to the icons on every import.
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct ItemText {
    pub name: String,
    pub description: Vec<String>,
    pub slots: u8,
}

pub const ITEM_TEXT_FILE: &str = "item-text.json";

pub fn write_item_text(
    item_info: &HashMap<u32, ItemInfo>,
    out: &Path,
) -> Result<usize, AssetError> {
    let map: std::collections::BTreeMap<u32, ItemText> = item_info
        .iter()
        .map(|(&id, i)| {
            (
                id,
                ItemText {
                    name: i.display_name.clone(),
                    description: i.description.clone(),
                    slots: i.slots,
                },
            )
        })
        .collect();
    let path = out.join(ITEM_TEXT_FILE);
    std::fs::create_dir_all(out).map_err(|e| AssetError::Io(out.to_path_buf(), e))?;
    let json = serde_json::to_vec(&map).expect("serializable");
    let tmp = out.join(format!("{ITEM_TEXT_FILE}.tmp"));
    std::fs::write(&tmp, json).map_err(|e| AssetError::Io(tmp.clone(), e))?;
    std::fs::rename(&tmp, &path).map_err(|e| AssetError::Io(path, e))?;
    Ok(map.len())
}

pub fn read_item_text(dir: &Path) -> Option<HashMap<u32, ItemText>> {
    let bytes = std::fs::read(dir.join(ITEM_TEXT_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Files of a directory by lower-case name (GRF paths are case-insensitive).
fn index_dir(dir: &Path) -> HashMap<String, PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return HashMap::new();
    };
    rd.filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            name.strip_suffix(".bmp").map(|n| (n.to_string(), e.path()))
        })
        .collect()
}

/// Client BMP → RGBA with the magenta key colour (and its neighbours from lossy edits) made transparent.
pub fn decode_client_bmp(path: &Path) -> Result<RgbaImage, AssetError> {
    let bytes = std::fs::read(path).map_err(|e| AssetError::Io(path.to_path_buf(), e))?;
    let mut img = image::load_from_memory_with_format(&bytes, ImageFormat::Bmp)
        .map_err(|e| AssetError::Image(path.to_path_buf(), e))?
        .to_rgba8();
    for p in img.pixels_mut() {
        let Rgba([r, g, b, _]) = *p;
        if r >= 0xf8 && g <= 0x08 && b >= 0xf8 {
            *p = Rgba([0, 0, 0, 0]);
        }
    }
    Ok(img)
}

pub(crate) fn write_webp(img: &RgbaImage, path: &Path) -> Result<(), AssetError> {
    let mut buf = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut buf)
        .encode(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| AssetError::Image(path.to_path_buf(), e))?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, &buf).map_err(|e| AssetError::Io(tmp.clone(), e))?;
    std::fs::rename(&tmp, path).map_err(|e| AssetError::Io(path.to_path_buf(), e))
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct ImportReport {
    /// Items in the client's itemInfo.
    pub items: usize,
    pub icons: usize,
    pub collection: usize,
    /// Items whose icon file is missing (resource names shown for the first few).
    pub missing_icons: usize,
    pub missing_examples: Vec<String>,
    /// Files that could not be read as BMP.
    pub broken: Vec<String>,
    /// Map pictures (`유저인터페이스/map/<map>.bmp`, the client's minimap).
    pub maps: usize,
}

/// Imports icons from `client` (the extracted folder) into `out/item/<id>.webp` and `out/collection/<id>.webp`.
pub fn import_item_icons(
    client: &Path,
    item_info: &HashMap<u32, ItemInfo>,
    out: &Path,
) -> Result<ImportReport, AssetError> {
    let ui = client.join("data").join("texture").join("유저인터페이스");
    let icons = index_dir(&ui.join("item"));
    let pictures = index_dir(&ui.join("collection"));
    for sub in ["item", "collection"] {
        std::fs::create_dir_all(out.join(sub)).map_err(|e| AssetError::Io(out.join(sub), e))?;
    }
    let mut report = ImportReport {
        items: item_info.len(),
        ..ImportReport::default()
    };
    let mut ids: Vec<_> = item_info.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let info = &item_info[&id];
        let key = info.resource.to_lowercase();
        match icons.get(&key) {
            Some(src) => match decode_client_bmp(src) {
                Ok(img) => {
                    write_webp(&img, &out.join("item").join(format!("{id}.webp")))?;
                    report.icons += 1;
                }
                Err(_) => report.broken.push(src.display().to_string()),
            },
            None => {
                report.missing_icons += 1;
                if report.missing_examples.len() < 10 {
                    report
                        .missing_examples
                        .push(format!("{id}: {}", info.resource));
                }
            }
        }
        if let Some(src) = pictures.get(&key) {
            match decode_client_bmp(src) {
                Ok(img) => {
                    write_webp(&img, &out.join("collection").join(format!("{id}.webp")))?;
                    report.collection += 1;
                }
                Err(_) => report.broken.push(src.display().to_string()),
            }
        }
    }
    let maps = index_dir(&ui.join("map"));
    if !maps.is_empty() {
        std::fs::create_dir_all(out.join("map")).map_err(|e| AssetError::Io(out.join("map"), e))?;
    }
    for (name, src) in &maps {
        // Only plain map names become files (they end up in URLs); the client also keeps other pictures there.
        if !is_map_name(name) {
            continue;
        }
        match decode_client_bmp(src) {
            Ok(img) => {
                write_webp(&img, &out.join("map").join(format!("{name}.webp")))?;
                report.maps += 1;
            }
            Err(_) => report.broken.push(src.display().to_string()),
        }
    }
    Ok(report)
}

/// rAthena map names: up to 11 characters (`MAP_NAME_LENGTH` 12), lower-case letters, digits, `_`, `-`, `@`.
pub fn is_map_name(name: &str) -> bool {
    (1..=11).contains(&name.len())
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'@')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bmp(path: &Path, magenta_corner: bool) {
        let mut img = RgbaImage::from_pixel(24, 24, Rgba([10, 120, 200, 255]));
        if magenta_corner {
            img.put_pixel(0, 0, Rgba([255, 0, 255, 255]));
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::DynamicImage::ImageRgba8(img)
            .to_rgb8()
            .save_with_format(path, ImageFormat::Bmp)
            .unwrap();
    }

    #[test]
    fn resource_names_in_cp949_or_utf8() {
        assert_eq!(
            resource_name(b"\xc8\xb8"),
            "회",
            "valid UTF-8 by chance, still CP949"
        );
        assert_eq!(resource_name("빨간포션".as_bytes()), "빨간포션");
        assert_eq!(
            resource_name(b"\xbb\xa1\xb0\xa3\xc6\xf7\xbc\xc7"),
            "빨간포션"
        );
        assert_eq!(resource_name(b"Knife"), "Knife");
    }

    #[test]
    fn import_with_import_file_first_and_case_insensitive_names() {
        let dir = tempfile::tempdir().unwrap();
        let client = dir.path().join("client");
        let ui = client.join("data/texture/유저인터페이스");
        bmp(&ui.join("item/빨간포션.bmp"), true);
        bmp(&ui.join("collection/빨간포션.bmp"), false);
        bmp(&ui.join("item/Knife.bmp"), false);
        bmp(&ui.join("map/Prontera.bmp"), true);
        bmp(&ui.join("map/미니맵.bmp"), false);
        let import = dir.path().join("iteminfo_import.lua");
        let kro = dir.path().join("itemInfo_kro.lua");
        // CP949 bytes for 빨간포션.
        std::fs::write(&import, b"tbl = { [501] = { identifiedResourceName = \"\xbb\xa1\xb0\xa3\xc6\xf7\xbc\xc7\", identifiedDisplayName = \"Red Potion\" } }").unwrap();
        std::fs::write(&kro, b"tbl = { [501] = { identifiedResourceName = \"other\" }, [1201] = { identifiedResourceName = \"knife\", slotCount = 3, identifiedDescriptionName = { \"...\" }, identifiedDescriptionName = { \"A ^0000FFsharp^000000 knife\", \"Weight: 40\" } }, [999] = { identifiedResourceName = \"gone\", identifiedDescriptionName = { \"...\" } } }").unwrap();
        let info = read_item_info(&[import, kro], encoding_rs::EUC_KR).unwrap();
        assert!(
            info[&999].description.is_empty(),
            "the untranslated placeholder"
        );
        assert_eq!(info[&501].resource, "빨간포션", "the import file wins");
        assert_eq!(info[&1201].slots, 3);
        assert_eq!(
            info[&1201].description,
            ["A ^0000FFsharp^000000 knife", "Weight: 40"],
            "a repeated field counts last, like Lua"
        );

        let out = dir.path().join("out");
        let r = import_item_icons(&client, &info, &out).unwrap();
        assert_eq!(
            (r.items, r.icons, r.collection, r.missing_icons, r.maps),
            (3, 2, 1, 1, 1),
            "only plain map names become map pictures"
        );
        assert!(out.join("map/prontera.webp").exists());
        let icon = image::open(out.join("item/501.webp")).unwrap().to_rgba8();
        assert_eq!(icon.get_pixel(0, 0)[3], 0, "magenta is transparent");
        assert_eq!(icon.get_pixel(5, 5), &Rgba([10, 120, 200, 255]), "lossless");
        assert!(
            out.join("item/1201.webp").exists(),
            "Knife.bmp matches knife"
        );
        assert_eq!(write_item_text(&info, &out).unwrap(), 3);
        let text = read_item_text(&out).unwrap();
        assert_eq!(text[&501].name, "Red Potion");
        assert_eq!(text[&1201].description.len(), 2);
    }

    #[test]
    fn latin1_client_text_with_its_code_page() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("itemInfo.lua");
        std::fs::write(&f, b"tbl = { [501] = { identifiedResourceName = \"x\", identifiedDisplayName = \"Po\xe7\xe3o\" } }").unwrap();
        let info = read_item_info(&[f], encoding_rs::WINDOWS_1252).unwrap();
        assert_eq!(info[&501].display_name, "Poção");
    }
}
