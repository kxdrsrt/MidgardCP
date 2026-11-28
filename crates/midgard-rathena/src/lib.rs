//! rAthena databases. The contract is `docs/02-rathena-integration.md`: reads with named columns only,
//! a fixed list of write operations, never DDL on rAthena tables.

pub mod accounts;
pub mod admin;
pub mod characters;
pub mod delivery;
pub mod fluxcp;
pub mod ipban;
pub mod jobs;
pub mod logs;
pub mod market;
pub mod odinguard;
pub mod password;
pub mod pool;
pub mod probe;
pub mod public;

pub use pool::{RealmError, RealmPools};
pub use probe::{Capabilities, ProbeReport, Problem, Severity, TableInfo};
