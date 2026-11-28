//! rAthena YAML databases.
//!
//! rAthena loads `db/<name>.yml`, applies its `Body`, then follows `Footer.Imports` in order (entries with a `Mode`
//! only for that mode). A later entry with the same key **updates only the fields it names**; nested maps
//! (`Flags`, `Trade`, `Jobs`, …) are updated field by field too, lists and scalars are replaced
//! (`src/map/itemdb.cpp`, `ItemDatabase::parseBodyNode`). This crate reproduces that and offers typed views.

mod castle;
pub mod catalog;
pub mod conf;
mod db;
pub mod drops;
pub mod groups;
mod item;
mod mob;
mod mode;
pub mod spawns;
pub mod woe;

pub use castle::{Castle, load_castles};
pub use conf::{Conf, Rates, RealmSettings};
pub use db::{
    Db, DbError, DbSource, FileInfo, KeyRule, MergeRule, load_db, load_db_keyed, load_db_with,
    merge,
};
pub use item::{Item, ItemDb};
pub use mob::{Drop, Mob, MobDb};
pub use mode::detect_mode;
