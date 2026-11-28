use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use midgard_core::GameMode;
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("{path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{path}: YAML: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("{path}: {message}")]
    Shape { path: PathBuf, message: String },
    #[error("{path}: imports nest deeper than 16 levels")]
    TooDeep { path: PathBuf },
}

/// One file that took part in loading.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FileInfo {
    pub path: PathBuf,
    pub header_type: Option<String>,
    pub version: Option<i64>,
    /// Entries in the file's `Body`.
    pub entries: usize,
    /// Of those, entries whose key already existed (field-wise updates).
    pub updates: usize,
}

/// Where a database came from, without its entries: what parsed databases keep for diagnostics
/// (`midgardcp yaml check`), so the merged raw values can be freed after parsing.
#[derive(Debug, Clone, Default)]
pub struct DbSource {
    pub files: Vec<FileInfo>,
    pub missing_imports: Vec<PathBuf>,
    pub failed_imports: Vec<(PathBuf, String)>,
}

/// Optional fields read like rAthena's own lookups: a value of another type counts as missing instead of failing
/// the whole database.
pub(crate) mod lenient {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer};
    use serde_json::Value;

    pub fn u32<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
        Ok(Value::deserialize(d)?
            .as_u64()
            .and_then(|v| u32::try_from(v).ok()))
    }

    pub fn string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        Ok(Value::deserialize(d)?.as_str().map(str::to_string))
    }

    /// `Jobs`-style maps; entries that are not booleans are left out.
    pub fn flags<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, bool>, D::Error> {
        Ok(match Value::deserialize(d)? {
            Value::Object(m) => m
                .into_iter()
                .filter_map(|(k, v)| Some((k, v.as_bool()?)))
                .collect(),
            _ => BTreeMap::new(),
        })
    }
}

/// A loaded database: merged entries by key, in key order.
#[derive(Debug, Clone, Default)]
pub struct Db {
    pub entries: BTreeMap<u64, Value>,
    pub files: Vec<FileInfo>,
    /// Imports that were listed but do not exist (rAthena skips them too).
    pub missing_imports: Vec<PathBuf>,
    /// Imported files that could not be read or parsed. rAthena logs "Failed to load … database file" and
    /// continues without them, so MidgardCP does the same and reports them.
    pub failed_imports: Vec<(PathBuf, String)>,
}

impl Db {
    pub fn into_source(self) -> DbSource {
        DbSource {
            files: self.files,
            missing_imports: self.missing_imports,
            failed_imports: self.failed_imports,
        }
    }
}

/// rAthena's largest file (`item_db_equip.yml`) is about 6 MB with ~1 M nodes; the limits leave room for big
/// custom databases but still stop pathological input.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) fn parse_options() -> serde_saphyr::Options {
    let mut budget = serde_saphyr::budget::Budget::default();
    budget.max_nodes = 10_000_000;
    budget.max_events = 40_000_000;
    let mut options = serde_saphyr::Options::default();
    options.budget = Some(budget);
    // rAthena reads YAML with rapidyaml, whose `node[key]` returns the first child with that key. Real files
    // contain duplicates (2026: item 400276 has `Trade` twice in db/re/item_db_equip.yml), so match that.
    options.duplicate_keys = serde_saphyr::options::DuplicateKeyPolicy::FirstWins;
    options
}

/// Loads `rel` (e.g. `db/item_db.yml`) under the rAthena `root`, following imports for `mode`.
/// `key` names the field that identifies an entry (`Id` for items and monsters).
pub fn load_db(root: &Path, rel: &str, key: &str, mode: GameMode) -> Result<Db, DbError> {
    load_db_with(root, rel, key, mode, &merge)
}

/// Like [`load_db`], with a database-specific rule for combining an entry with a later definition (rAthena's
/// `parseBodyNode` differs per database, e.g. `mob_db` drops with `Index`). New entries go through the same rule,
/// merged into an empty map.
pub fn load_db_with(
    root: &Path,
    rel: &str,
    key: &str,
    mode: GameMode,
    rule: &MergeRule,
) -> Result<Db, DbError> {
    let id = |node: &Value| node.get(key).and_then(Value::as_u64);
    load_db_keyed(root, rel, key, &id, mode, rule)
}

/// Like [`load_db_with`] for databases whose entries are not keyed by a number (item groups use names): `id` maps
/// an entry to its key, `key_name` is only for error messages.
pub fn load_db_keyed(
    root: &Path,
    rel: &str,
    key_name: &str,
    id: &KeyRule<'_>,
    mode: GameMode,
    rule: &MergeRule,
) -> Result<Db, DbError> {
    let mut db = Db::default();
    let keys = Keys { name: key_name, id };
    load_file(root, &root.join(rel), &keys, mode, &mut db, 0, rule)?;
    Ok(db)
}

pub type MergeRule = dyn Fn(&mut Value, Value);
pub type KeyRule<'a> = dyn Fn(&Value) -> Option<u64> + 'a;

struct Keys<'a> {
    name: &'a str,
    id: &'a KeyRule<'a>,
}

fn load_file(
    root: &Path,
    path: &Path,
    key: &Keys<'_>,
    mode: GameMode,
    db: &mut Db,
    depth: u32,
    rule: &MergeRule,
) -> Result<(), DbError> {
    if depth > 16 {
        return Err(DbError::TooDeep {
            path: path.to_path_buf(),
        });
    }
    let len = std::fs::metadata(path)
        .map_err(|source| DbError::Read {
            path: path.to_path_buf(),
            source,
        })?
        .len();
    if len > MAX_FILE_BYTES {
        return Err(DbError::Shape {
            path: path.to_path_buf(),
            message: format!("file is larger than {MAX_FILE_BYTES} bytes"),
        });
    }
    let text = std::fs::read_to_string(path).map_err(|source| DbError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let doc: Value = if text.trim().is_empty() {
        Value::Null
    } else {
        serde_saphyr::from_str_with_options(&text, parse_options()).map_err(|e| DbError::Parse {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?
    };
    let shape = |message: &str| DbError::Shape {
        path: path.to_path_buf(),
        message: message.to_string(),
    };

    let header = doc.get("Header");
    let mut info = FileInfo {
        path: path.strip_prefix(root).unwrap_or(path).to_path_buf(),
        header_type: header
            .and_then(|h| h.get("Type"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        version: header
            .and_then(|h| h.get("Version"))
            .and_then(Value::as_i64),
        entries: 0,
        updates: 0,
    };

    match doc.get("Body") {
        None | Some(Value::Null) => {}
        Some(Value::Array(body)) => {
            for node in body {
                let id = (key.id)(node)
                    .ok_or_else(|| shape(&format!("an entry in Body has no valid {}", key.name)))?;
                info.entries += 1;
                match db.entries.get_mut(&id) {
                    Some(existing) => {
                        info.updates += 1;
                        rule(existing, node.clone());
                    }
                    None => {
                        let mut fresh = Value::Object(serde_json::Map::new());
                        rule(&mut fresh, node.clone());
                        db.entries.insert(id, fresh);
                    }
                }
            }
        }
        Some(_) => return Err(shape("Body is not a list")),
    }
    db.files.push(info);

    let imports = doc.get("Footer").and_then(|f| f.get("Imports"));
    match imports {
        None | Some(Value::Null) => {}
        Some(Value::Array(list)) => {
            for imp in list {
                let rel = imp
                    .get("Path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| shape("an import has no Path"))?;
                let wanted = match imp.get("Mode").and_then(Value::as_str) {
                    None => true,
                    Some("Renewal") => mode == GameMode::Renewal,
                    Some("Prerenewal") => mode == GameMode::PreRenewal,
                    Some(other) => return Err(shape(&format!("unknown import Mode {other:?}"))),
                };
                if !wanted {
                    continue;
                }
                let target = root.join(rel);
                if target.exists() {
                    // Load into a scratch copy so a broken file leaves no partial entries behind.
                    let mut scratch = db.clone();
                    match load_file(root, &target, key, mode, &mut scratch, depth + 1, rule) {
                        Ok(()) => *db = scratch,
                        Err(e @ DbError::TooDeep { .. }) => return Err(e),
                        Err(e) => db.failed_imports.push((PathBuf::from(rel), e.to_string())),
                    }
                } else {
                    db.missing_imports.push(PathBuf::from(rel));
                }
            }
        }
        Some(_) => return Err(shape("Footer.Imports is not a list")),
    }
    Ok(())
}

/// rAthena's update rule: maps are merged key by key (recursively), everything else is replaced.
pub fn merge(dst: &mut Value, src: Value) {
    match (dst, src) {
        (Value::Object(d), Value::Object(s)) => {
            for (k, v) in s {
                match d.get_mut(&k) {
                    Some(existing) => merge(existing, v),
                    None => {
                        d.insert(k, v);
                    }
                }
            }
        }
        (dst, src) => *dst = src,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        write(
            r,
            "db/item_db.yml",
            "Header:\n  Type: ITEM_DB\n  Version: 3\nFooter:\n  Imports:\n  - Path: db/pre-re/item_db.yml\n    Mode: Prerenewal\n  - Path: db/re/item_db.yml\n    Mode: Renewal\n  - Path: db/import/item_db.yml\n",
        );
        write(
            r,
            "db/pre-re/item_db.yml",
            "Header:\n  Type: ITEM_DB\n  Version: 3\nBody:\n  - Id: 1\n    AegisName: Old\n",
        );
        write(
            r,
            "db/re/item_db.yml",
            "Header:\n  Type: ITEM_DB\n  Version: 3\nFooter:\n  Imports:\n  - Path: db/re/item_db_etc.yml\n",
        );
        write(
            r,
            "db/re/item_db_etc.yml",
            "Header:\n  Type: ITEM_DB\n  Version: 3\nBody:\n  - Id: 4128\n    AegisName: Golden_Bug_Card\n    Name: Golden Thief Bug Card\n    Type: Card\n    Weight: 10\n    Trade:\n      NoDrop: true\n      NoTrade: true\n    Script: |\n      bonus bNoMagicDamage,100;\n  - Id: 909\n    AegisName: Jellopy\n    Name: Jellopy\n",
        );
        write(
            r,
            "db/import/item_db.yml",
            "Header:\n  Type: ITEM_DB\n  Version: 3\nBody:\n  # override only the script and one trade flag\n  - Id: 4128\n    Trade:\n      NoTrade: false\n    Script: |\n      bonus bNoMagicDamage,50;\n",
        );
        dir
    }

    #[test]
    fn imports_follow_mode_and_overlay_is_field_wise() {
        let dir = tree();
        let db = load_db(dir.path(), "db/item_db.yml", "Id", GameMode::Renewal).unwrap();
        assert_eq!(db.entries.len(), 2, "pre-renewal file must be skipped");
        let gtb = &db.entries[&4128];
        assert_eq!(
            gtb["Name"],
            json!("Golden Thief Bug Card"),
            "fields not in the override stay"
        );
        assert_eq!(gtb["Weight"], json!(10));
        assert_eq!(gtb["Script"], json!("bonus bNoMagicDamage,50;\n"));
        assert_eq!(
            gtb["Trade"],
            json!({"NoDrop": true, "NoTrade": false}),
            "nested maps merge per field"
        );
        let import = db
            .files
            .iter()
            .find(|f| f.path.ends_with("import/item_db.yml"))
            .unwrap();
        assert_eq!((import.entries, import.updates), (1, 1));

        let pre = load_db(dir.path(), "db/item_db.yml", "Id", GameMode::PreRenewal).unwrap();
        assert_eq!(pre.entries.len(), 2);
        assert_eq!(pre.entries[&1]["AegisName"], json!("Old"));
        assert_eq!(
            pre.entries[&4128]["Script"],
            json!("bonus bNoMagicDamage,50;\n")
        );
        assert!(
            pre.entries[&4128].get("Name").is_none(),
            "pre-renewal has no base entry for 4128"
        );
    }

    #[test]
    fn missing_import_is_recorded_not_fatal() {
        let dir = tree();
        std::fs::remove_file(dir.path().join("db/import/item_db.yml")).unwrap();
        let db = load_db(dir.path(), "db/item_db.yml", "Id", GameMode::Renewal).unwrap();
        assert_eq!(
            db.missing_imports,
            vec![PathBuf::from("db/import/item_db.yml")]
        );
    }

    #[test]
    fn duplicate_keys_keep_the_first_like_rapidyaml() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "db/x.yml",
            "Body:\n  - Id: 1\n    Trade:\n      NoDrop: true\n      NoTrade: true\n    Trade:\n      NoDrop: false\n",
        );
        let db = load_db(dir.path(), "db/x.yml", "Id", GameMode::Renewal).unwrap();
        assert_eq!(
            db.entries[&1]["Trade"],
            json!({"NoDrop": true, "NoTrade": true})
        );
    }

    #[test]
    fn broken_import_is_skipped_like_rathena() {
        let dir = tree();
        // Entries between Header and Body: invalid YAML (seen in a real import file, 2026-11).
        write(
            dir.path(),
            "db/import/item_db.yml",
            "Header:\n  Type: ITEM_DB\n  Version: 3\n  - Id: 4128\n    Script: x\n",
        );
        let db = load_db(dir.path(), "db/item_db.yml", "Id", GameMode::Renewal).unwrap();
        assert_eq!(db.failed_imports.len(), 1);
        assert_eq!(
            db.entries[&4128]["Script"],
            json!("bonus bNoMagicDamage,100;\n"),
            "base entry unchanged"
        );
    }

    #[test]
    fn entry_without_key_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "db/x.yml",
            "Header:\n  Type: X\n  Version: 1\nBody:\n  - AegisName: NoId\n",
        );
        assert!(matches!(
            load_db(dir.path(), "db/x.yml", "Id", GameMode::Renewal),
            Err(DbError::Shape { .. })
        ));
    }
}
