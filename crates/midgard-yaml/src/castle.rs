//! `db/castle_db.yml`: War of Emperium castles (id as in `guild_castle.castle_id`, map, name).

use std::path::Path;

use midgard_core::GameMode;
use serde::{Deserialize, Serialize};

use crate::db::{DbError, load_db};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Castle {
    pub id: u32,
    pub map: String,
    pub name: String,
    /// `First_Edition`, `Second_Edition`, `Te` (training edition).
    #[serde(default)]
    pub r#type: Option<String>,
}

pub fn load_castles(root: &Path, mode: GameMode) -> Result<Vec<Castle>, DbError> {
    let raw = load_db(root, "db/castle_db.yml", "Id", mode)?;
    raw.entries
        .iter()
        .map(|(id, v)| {
            serde_json::from_value(v.clone()).map_err(|e| DbError::Shape {
                path: "db/castle_db.yml".into(),
                message: format!("castle {id}: {e}"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn castles_with_import_rename() {
        let dir = tempfile::tempdir().unwrap();
        let w = |rel: &str, text: &str| {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        w(
            "db/castle_db.yml",
            "Header:\n  Type: CASTLE_DB\n  Version: 2\nFooter:\n  Imports:\n  - Path: db/re/castle_db.yml\n    Mode: Renewal\n  - Path: db/import/castle_db.yml\n",
        );
        w(
            "db/re/castle_db.yml",
            "Header:\n  Type: CASTLE_DB\n  Version: 2\nBody:\n  - Id: 0\n    Map: aldeg_cas01\n    Name: Neuschwanstein\n    Type: First_Edition\n  - Id: 15\n    Map: schg_cas01\n    Name: Himinn\n",
        );
        w(
            "db/import/castle_db.yml",
            "Header:\n  Type: CASTLE_DB\n  Version: 2\nBody:\n  - Id: 0\n    Name: Burning Keep\n",
        );
        let c = load_castles(dir.path(), GameMode::Renewal).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(
            (c[0].name.as_str(), c[0].map.as_str()),
            ("Burning Keep", "aldeg_cas01")
        );
        assert_eq!(c[1].id, 15);
    }
}
