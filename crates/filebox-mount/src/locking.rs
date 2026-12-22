//! Tree-level locking for VFS metadata operations.
//!
//! File data operations are serialized per path inside `filebox-core`'s shared
//! `FileState` mutex; structural operations (lookup/create/rename/delete) are
//! serialized here so inode mappings and attribute cache stay consistent.

use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Read/write lock guarding the VFS directory tree namespace.
pub struct VfsLocks {
    tree: RwLock<()>,
}

impl Default for VfsLocks {
    fn default() -> Self {
        Self::new()
    }
}

impl VfsLocks {
    /// Create a new lock set.
    pub fn new() -> Self {
        Self {
            tree: RwLock::new(()),
        }
    }

    /// Shared guard for lookups/stats/reads of namespace state.
    pub fn read(&self) -> RwLockReadGuard<'_, ()> {
        self.tree.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Exclusive guard for mutations and truncation.
    pub fn write(&self) -> RwLockWriteGuard<'_, ()> {
        self.tree.write().unwrap_or_else(|e| e.into_inner())
    }
}
