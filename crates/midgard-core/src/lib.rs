//! Core types shared by all MidgardCP crates: configuration and the realm model.

pub mod config;
pub mod ids;
pub mod net;
pub mod password;
pub mod secret;
pub mod totp;

pub use config::{Config, ConfigError, DeliveryMode, GameMode, PasswordScheme, RealmConfig};
