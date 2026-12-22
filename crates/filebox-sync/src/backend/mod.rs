//! Remote backend abstraction and implementations.

pub mod memory;
pub mod openlist;
pub mod webdav;

use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::SyncResult;

/// Entry kind in the encrypted tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Dir,
}

/// One remote entry (path relative to the sync root, `/` separated).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteEntry {
    pub path: String,
    pub kind: EntryKind,
    pub size: u64,
    #[serde(default)]
    pub mtime_ms: Option<i64>,
    #[serde(default)]
    pub etag: Option<String>,
    /// Optional content hash (`sha256:<hex>` or `md5:<hex>`).
    #[serde(default)]
    pub hash: Option<String>,
}

/// Backend feature declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Capabilities {
    pub move_supported: bool,
    pub etag: bool,
    pub hash: bool,
    pub conditional_requests: bool,
}

/// Remote backend for ciphertext files only.
#[async_trait]
pub trait RemoteBackend: Send + Sync {
    /// Stable backend identifier (usually the target id).
    fn id(&self) -> &str;
    /// Human-readable name.
    fn name(&self) -> &str;
    /// Capability flags.
    fn capabilities(&self) -> Capabilities;
    /// Recursively list all entries under `root` (relative to configured root).
    async fn list_all(&self, root: &str) -> SyncResult<Vec<RemoteEntry>>;
    /// Stat a single path; `Ok(None)` when absent.
    async fn stat(&self, path: &str) -> SyncResult<Option<RemoteEntry>>;
    /// Download `path` to local file `dest` (overwriting).
    async fn download(&self, path: &str, dest: &Path) -> SyncResult<()>;
    /// Upload local file `src` to `path`, returning the resulting remote entry.
    async fn upload(&self, path: &str, src: &Path, size: u64) -> SyncResult<RemoteEntry>;
    /// Create directory `path` (idempotent; creates parents where needed).
    async fn mkdir(&self, path: &str) -> SyncResult<()>;
    /// Delete a file or directory.
    async fn delete(&self, path: &str, is_dir: bool) -> SyncResult<()>;
    /// Move/rename `from` to `to`.
    async fn r#move(&self, from: &str, to: &str, overwrite: bool) -> SyncResult<()>;
    /// Verify connectivity and credentials.
    async fn ping(&self) -> SyncResult<()>;
}
