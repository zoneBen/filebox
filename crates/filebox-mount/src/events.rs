//! Change events emitted by the VFS layer for the daemon's sync scheduler.

use filebox_core::repo::PlainRelPath;

/// Kind of filesystem change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathChangeKind {
    Created,
    Modified,
    Deleted,
    Renamed,
    DirectoryCreated,
    DirectoryDeleted,
    AttributeChanged,
}

/// A filesystem change notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathChanged {
    /// New/current plaintext relative path.
    pub path: PlainRelPath,
    /// Previous path for renames.
    pub previous_path: Option<PlainRelPath>,
    /// What changed.
    pub kind: PathChangeKind,
}

impl PathChanged {
    /// Construct a simple single-path event.
    pub fn simple(path: PlainRelPath, kind: PathChangeKind) -> Self {
        Self {
            path,
            previous_path: None,
            kind,
        }
    }

    /// Construct a rename event.
    pub fn renamed(path: PlainRelPath, previous_path: PlainRelPath) -> Self {
        Self {
            path,
            previous_path: Some(previous_path),
            kind: PathChangeKind::Renamed,
        }
    }
}

/// Sink receiving VFS change events (implemented by daemon sync scheduler/tests).
pub trait VfsEventSink: Send + Sync {
    fn on_path_changed(&self, event: &PathChanged);
}
