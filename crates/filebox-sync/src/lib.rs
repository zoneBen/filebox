//! FileBox ciphertext sync engine (WebDAV / FTP / SFTP).
//!
//! Only encrypted files and directory metadata are scanned and transferred;
//! the sync layer never touches keys or plaintext.

pub mod backend;
pub mod conflict;
pub mod diff;
pub mod engine;
pub mod error;
pub mod exclude;
pub mod index;
pub mod scanner_local;
pub mod scheduler;
pub mod state;
pub mod transfer;

pub use backend::ftp::{FtpBackend, FtpConfig};
pub use backend::memory::MemoryBackend;
pub use backend::sftp::{SftpBackend, SftpConfig};
pub use backend::webdav::{WebDavBackend, WebDavConfig};
pub use backend::{Capabilities, EntryKind, RemoteBackend, RemoteEntry};
pub use diff::{plan_sync, plan_sync_with_options, PlanOptions, SyncDirection, SyncOp, SyncPlan};
pub use engine::{EngineConfig, EngineEvent, SyncEngine, SyncObserver, SyncProgress, SyncSummary};
pub use error::{SyncError, SyncResult};
pub use exclude::ExcludeRules;
pub use index::REMOTE_INDEX_PATH;
pub use scanner_local::{scan_local, LocalEntry};
pub use scheduler::Backoff;
pub use state::{BaseEntry, ConflictRecord, SyncStore};
