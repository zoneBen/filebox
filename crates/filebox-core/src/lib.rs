//! FileBox core: cryptography, custom ciphertext format, vault management
//! and application path resolution.
//!
//! The crate is synchronous and platform-light; it performs no networking
//! and no UI. Callers (daemon, CLI, tests) drive it directly.

pub mod config;
pub mod constants;
pub mod crypto;
pub mod encoding;
pub mod error;
pub mod format;
pub mod repo;
mod util;
pub mod vault;

pub use error::{Error, Result};

/// Crate version reported by `--version`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
