//! FileBox daemon library: configuration, vault sessions, mount management,
//! event broadcasting and local IPC server.

pub mod auto_start;
pub mod config;
pub mod daemon;
pub mod error;
pub mod events;
pub mod handlers;
pub mod mount_manager;
pub mod state;
pub mod sync_manager;
pub mod vault_registry;
mod vault_secret;
pub mod web_backend;

pub use daemon::Daemon;
pub use error::DaemonError;
pub use state::AppState;
pub use sync_manager::SyncManager;
pub use web_backend::DaemonWebBackend;
