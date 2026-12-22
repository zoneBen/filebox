//! Vault lifecycle: configuration, identity, sessions and management.

pub mod config;
pub(crate) mod fsutil;
pub mod id;
pub mod manager;
pub mod session;

pub use config::VaultConfig;
pub use id::VaultId;
pub use manager::{CreateOptions, ExportOutcome, VaultManager};
pub use session::VaultSession;
