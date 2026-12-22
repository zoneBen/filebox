//! FileBox daemon library: configuration, vault sessions, mount management,
//! event broadcasting and local IPC server.

pub mod config;
pub mod daemon;
pub mod error;
pub mod events;
pub mod handlers;
pub mod mount_manager;
pub mod state;
pub mod vault_registry;

pub use daemon::Daemon;
pub use error::DaemonError;
pub use state::AppState;
