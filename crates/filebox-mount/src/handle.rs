//! Open flags, handle table and file handle wrappers.

use std::collections::HashMap;
use std::sync::Arc;

use filebox_core::repo::FileHandle;

use crate::error::{Result, VfsError};

/// Platform-independent open flags (subset of POSIX open flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenFlags {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub truncate: bool,
    pub create: bool,
    pub create_new: bool,
}

impl OpenFlags {
    /// Read-only open.
    pub fn read_only() -> Self {
        Self {
            read: true,
            ..Self::default()
        }
    }

    /// Write-only open.
    pub fn write_only() -> Self {
        Self {
            write: true,
            ..Self::default()
        }
    }

    /// Read-write open.
    pub fn read_write() -> Self {
        Self {
            read: true,
            write: true,
            ..Self::default()
        }
    }

    /// Whether at least one of read/write is requested (required for files).
    pub fn validate(&self) -> Result<()> {
        if !self.read && !self.write {
            return Err(VfsError::InvalidArgument(
                "open requires read or write access",
            ));
        }
        if (self.append || self.truncate) && !self.write {
            return Err(VfsError::InvalidArgument(
                "append/truncate require write access",
            ));
        }
        Ok(())
    }

    /// Whether opening for an existing file should be rejected on a read-only mount.
    pub fn mutates_existing(&self) -> bool {
        self.write || self.append || self.truncate
    }
}

/// Target of a truncate operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Inode(u64),
    Handle(u64),
}

pub(crate) struct OpenHandle {
    pub(crate) ino: u64,
    pub(crate) file: FileHandle,
    pub(crate) flags: OpenFlags,
}

/// Table of open file handles (`fh` starts at 1, 0 is never allocated).
#[derive(Default)]
pub struct HandleTable {
    next_fh: u64,
    handles: HashMap<u64, Arc<OpenHandle>>,
}

impl HandleTable {
    /// Create an empty handle table.
    pub fn new() -> Self {
        Self {
            next_fh: 1,
            handles: HashMap::new(),
        }
    }

    fn allocate_fh(&mut self) -> u64 {
        loop {
            let fh = self.next_fh;
            self.next_fh = if fh == u64::MAX { 1 } else { fh + 1 };
            if fh != 0 && !self.handles.contains_key(&fh) {
                return fh;
            }
        }
    }

    /// Register a file handle and return its generated `fh`.
    pub(crate) fn insert(&mut self, ino: u64, file: FileHandle, flags: OpenFlags) -> u64 {
        let fh = self.allocate_fh();
        self.handles
            .insert(fh, Arc::new(OpenHandle { ino, file, flags }));
        fh
    }

    /// Clone out the handle for an `fh`.
    pub(crate) fn get(&self, fh: u64) -> Result<Arc<OpenHandle>> {
        self.handles
            .get(&fh)
            .cloned()
            .ok_or(VfsError::InvalidHandle)
    }

    /// Remove and return the handle for an `fh`.
    pub(crate) fn remove(&mut self, fh: u64) -> Result<Arc<OpenHandle>> {
        self.handles.remove(&fh).ok_or(VfsError::InvalidHandle)
    }

    /// Whether any open handle references `ino`.
    pub(crate) fn has_open_ino(&self, ino: u64) -> bool {
        self.handles.values().any(|handle| handle.ino == ino)
    }

    /// Number of open handles.
    pub fn len(&self) -> usize {
        self.handles.len()
    }

    /// Whether no handles are open.
    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_flags_validation() {
        assert!(OpenFlags::default().validate().is_err());
        assert!(OpenFlags::read_only().validate().is_ok());
        assert!(OpenFlags::write_only().validate().is_ok());
        assert!(OpenFlags::read_write().validate().is_ok());
        assert!(OpenFlags {
            read: true,
            write: false,
            truncate: true,
            ..OpenFlags::default()
        }
        .validate()
        .is_err());
        assert!(OpenFlags {
            read: true,
            write: false,
            append: true,
            ..OpenFlags::default()
        }
        .validate()
        .is_err());
        assert!(OpenFlags {
            read: true,
            write: false,
            create: true,
            ..OpenFlags::default()
        }
        .validate()
        .is_ok());
    }

    #[test]
    fn table_len_and_empty() {
        let table = HandleTable::new();
        assert!(table.is_empty());
        assert_eq!(table.len(), 0);
    }
}
