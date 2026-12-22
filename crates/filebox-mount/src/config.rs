//! Configuration for a VFS instance.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::events::VfsEventSink;

/// Default attribute cache TTL.
pub const DEFAULT_ATTR_TTL: Duration = Duration::from_secs(1);
/// Default file permission bits reported to callers.
pub const DEFAULT_FILE_MODE: u16 = 0o644;
/// Default directory permission bits reported to callers.
pub const DEFAULT_DIR_MODE: u16 = 0o755;

/// Per-mount VFS configuration.
pub struct VfsConfig {
    /// Synthetic owner uid exposed in file attributes.
    pub uid: u32,
    /// Synthetic owner gid exposed in file attributes.
    pub gid: u32,
    /// Reject all mutating operations with [`crate::VfsError::ReadOnly`].
    pub read_only: bool,
    /// Attribute cache TTL (zero disables caching).
    pub attr_ttl: Duration,
    /// Permission bits reported for regular files.
    pub file_mode: u16,
    /// Permission bits reported for directories.
    pub dir_mode: u16,
    /// Optional event sink receiving change notifications.
    pub event_sink: Option<Arc<dyn VfsEventSink>>,
}

impl Default for VfsConfig {
    fn default() -> Self {
        Self {
            uid: 1000,
            gid: 1000,
            read_only: false,
            attr_ttl: DEFAULT_ATTR_TTL,
            file_mode: DEFAULT_FILE_MODE,
            dir_mode: DEFAULT_DIR_MODE,
            event_sink: None,
        }
    }
}

impl fmt::Debug for VfsConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VfsConfig")
            .field("uid", &self.uid)
            .field("gid", &self.gid)
            .field("read_only", &self.read_only)
            .field("attr_ttl", &self.attr_ttl)
            .field("file_mode", &format_args!("{:#o}", self.file_mode))
            .field("dir_mode", &format_args!("{:#o}", self.dir_mode))
            .field("event_sink", &self.event_sink.as_ref().map(|_| "<sink>"))
            .finish()
    }
}
