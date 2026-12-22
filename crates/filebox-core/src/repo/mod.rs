//! Encrypted repository operations: path mapping, directory tree management
//! and random-access encrypted file I/O.

pub mod dir_io;
pub mod file;
pub mod path;
pub mod temp;
pub mod tree;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock, Weak};

pub use file::{FileHandle, OpenOptions};
pub use path::PlainRelPath;
pub use tree::{DirEntry, EntryInfo, EntryKind};

use crate::error::{Error, Result};
use crate::vault::VaultSession;
use dir_io::DirMetaCache;
use file::FileState;

/// Shared handle to an unlocked vault repository.
///
/// Cloning is cheap (`Arc`) and safe to use from multiple threads; tree
/// mutations are serialized by an internal `RwLock`, and open files share a
/// per-path mutex-protected state (cached chunks, size and file descriptor).
#[derive(Clone)]
pub struct VaultRepo {
    pub(crate) inner: Arc<RepoInner>,
}

pub(crate) struct RepoInner {
    pub(crate) session: Arc<VaultSession>,
    pub(crate) root: PathBuf,
    pub(crate) tree_lock: RwLock<()>,
    pub(crate) dir_cache: DirMetaCache,
    pub(crate) open_files: Mutex<HashMap<String, OpenRecord>>,
    pub(crate) pending_deletes: Mutex<HashMap<String, PathBuf>>,
}

pub(crate) struct OpenRecord {
    pub(crate) state: Weak<Mutex<FileState>>,
    pub(crate) path: Arc<Mutex<PlainRelPath>>,
}

impl VaultRepo {
    /// Wrap an unlocked vault session in a repository handle.
    pub fn new(session: VaultSession) -> Self {
        Self::from_arc(Arc::new(session))
    }

    /// Wrap a shared unlocked vault session (used when multiple mounts or
    /// operations share one daemon-side session).
    pub fn from_arc(session: Arc<VaultSession>) -> Self {
        let root = session.root().to_path_buf();
        Self {
            inner: Arc::new(RepoInner {
                session,
                root,
                tree_lock: RwLock::new(()),
                dir_cache: DirMetaCache::new(),
                open_files: Mutex::new(HashMap::new()),
                pending_deletes: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Access the underlying unlocked session.
    pub fn session(&self) -> &VaultSession {
        &self.inner.session
    }

    /// Vault storage root directory (ciphertext side).
    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    /// Drop cached directory metadata (e.g. after out-of-band changes).
    pub fn clear_dir_cache(&self) {
        self.inner.dir_cache.clear();
    }
}

impl RepoInner {
    pub(crate) fn tree_read(&self) -> std::sync::RwLockReadGuard<'_, ()> {
        self.tree_lock.read().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn tree_write(&self) -> std::sync::RwLockWriteGuard<'_, ()> {
        self.tree_lock.write().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn is_pending_delete(&self, key: &str) -> bool {
        self.pending_deletes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(key)
    }

    pub(crate) fn has_live_handles(&self, key: &str) -> bool {
        let open = self.open_files.lock().unwrap_or_else(|e| e.into_inner());
        open.get(key)
            .map(|record| record.state.strong_count() > 0)
            .unwrap_or(false)
    }

    pub(crate) fn insert_open_record(
        &self,
        key: String,
        state: &Arc<Mutex<FileState>>,
        path: Arc<Mutex<PlainRelPath>>,
    ) {
        let mut open = self.open_files.lock().unwrap_or_else(|e| e.into_inner());
        open.insert(
            key,
            OpenRecord {
                state: Arc::downgrade(state),
                path,
            },
        );
    }

    pub(crate) fn remove_dead_open_record(&self, key: &str) {
        let mut open = self.open_files.lock().unwrap_or_else(|e| e.into_inner());
        let remove = open
            .get(key)
            .map(|record| record.state.strong_count() == 0)
            .unwrap_or(false);
        if remove {
            open.remove(key);
        }
    }

    /// Called when a file handle is dropped/closed.
    ///
    /// Removes stale open-file records and, if this was the last handle for a
    /// lazily deleted file, physically removes the ciphertext file.
    pub(crate) fn on_handle_dropped(&self, path: &PlainRelPath) -> Result<()> {
        let _tree = self.tree_write();
        let key = path.to_string();

        let no_handles = {
            let mut open = self.open_files.lock().unwrap_or_else(|e| e.into_inner());
            match open.get(&key) {
                Some(record) if record.state.strong_count() > 0 => false,
                Some(_) => {
                    open.remove(&key);
                    true
                }
                None => true,
            }
        };
        if !no_handles {
            return Ok(());
        }

        let cipher_path = self
            .pending_deletes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        if let Some(cipher_path) = cipher_path {
            match fs::remove_file(&cipher_path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(Error::Io(err)),
            }
        }
        Ok(())
    }

    /// Move the shared open-file record to a new plaintext path after a file rename.
    pub(crate) fn rename_open_record(&self, old: &PlainRelPath, new: &PlainRelPath) {
        let old_key = old.to_string();
        let new_key = new.to_string();
        let mut open = self.open_files.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(record) = open.remove(&old_key) {
            {
                let mut path = record.path.lock().unwrap_or_else(|e| e.into_inner());
                *path = new.clone();
            }
            open.insert(new_key, record);
        }
    }

    /// Remap open-file records and pending deletions after a directory rename.
    pub(crate) fn remap_after_dir_rename(
        &self,
        old_dir: &PlainRelPath,
        new_dir: &PlainRelPath,
        old_cipher: &Path,
        new_cipher: &Path,
    ) {
        {
            let mut open = self.open_files.lock().unwrap_or_else(|e| e.into_inner());
            let remapped: Vec<(String, PlainRelPath)> = open
                .keys()
                .filter_map(|key| {
                    let path = PlainRelPath::parse(key).ok()?;
                    remap_path(&path, old_dir, new_dir).map(|new_path| (key.clone(), new_path))
                })
                .collect();
            for (old_key, new_path) in remapped {
                if let Some(record) = open.remove(&old_key) {
                    {
                        let mut path = record.path.lock().unwrap_or_else(|e| e.into_inner());
                        *path = new_path.clone();
                    }
                    open.insert(new_path.to_string(), record);
                }
            }
        }
        {
            let mut pending = self
                .pending_deletes
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut updated = HashMap::with_capacity(pending.len());
            for (key, cipher_path) in pending.drain() {
                let new_key = PlainRelPath::parse(&key)
                    .ok()
                    .and_then(|path| remap_path(&path, old_dir, new_dir))
                    .map(|path| path.to_string())
                    .unwrap_or_else(|| key.clone());
                let new_cipher_path = match cipher_path.strip_prefix(old_cipher) {
                    Ok(rest) => new_cipher.join(rest),
                    Err(_) => cipher_path,
                };
                updated.insert(new_key, new_cipher_path);
            }
            *pending = updated;
        }
    }
}

fn remap_path(
    path: &PlainRelPath,
    old_dir: &PlainRelPath,
    new_dir: &PlainRelPath,
) -> Option<PlainRelPath> {
    if !path.starts_with(old_dir) {
        return None;
    }
    let suffix = &path.components()[old_dir.components().len()..];
    let mut components = new_dir.components().to_vec();
    components.extend_from_slice(suffix);
    PlainRelPath::from_components(components).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remap_path_replaces_prefix_only() {
        let old = PlainRelPath::parse("a/b").unwrap();
        let new = PlainRelPath::parse("x/y").unwrap();
        let p = PlainRelPath::parse("a/b/c/d.txt").unwrap();
        assert_eq!(
            remap_path(&p, &old, &new).unwrap().to_string(),
            "x/y/c/d.txt"
        );
        let dir_itself = PlainRelPath::parse("a/b").unwrap();
        assert_eq!(remap_path(&dir_itself, &old, &new).unwrap(), new);
        let outside = PlainRelPath::parse("a/bc/d").unwrap();
        assert!(remap_path(&outside, &old, &new).is_none());
        let shallow = PlainRelPath::parse("a").unwrap();
        assert!(remap_path(&shallow, &old, &new).is_none());
    }
}
