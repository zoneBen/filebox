//! Directory tree operations: stat, readdir, mkdir, rmdir, unlink, rename.

use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use super::dir_io::{create_dir_meta, dir_meta_path};
use super::{PlainRelPath, VaultRepo};
use crate::constants::{DIR_META_FILE, VAULT_DIR};
use crate::error::{Error, Result};
use crate::format::dir_meta::DirMeta;
use crate::format::header::parse_header;
use crate::format::name::{decrypt_name, encrypt_name};
use crate::format::plaintext_size_from_ciphertext_len;

/// Entry kind within the encrypted tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
}

/// Metadata returned by [`VaultRepo::stat`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryInfo {
    pub path: PlainRelPath,
    pub kind: EntryKind,
    /// Plaintext size in bytes (0 for directories).
    pub size: u64,
    /// On-disk ciphertext size in bytes (0 for directories).
    pub ciphertext_size: u64,
    /// Underlying ciphertext file/directory access time.
    pub accessed: Option<SystemTime>,
    /// Underlying ciphertext file/directory modification time.
    pub modified: Option<SystemTime>,
}

/// Directory entry returned by [`VaultRepo::read_dir`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub kind: EntryKind,
}

pub(crate) struct ResolvedDir {
    pub(crate) cipher_abs: PathBuf,
    pub(crate) meta: DirMeta,
}

pub(crate) struct ResolvedEntry {
    pub(crate) cipher_abs: PathBuf,
}

fn map_io(err: std::io::Error) -> Error {
    match err.kind() {
        std::io::ErrorKind::NotFound => Error::NotFound,
        std::io::ErrorKind::AlreadyExists => Error::AlreadyExists,
        std::io::ErrorKind::PermissionDenied => {
            Error::PermissionDenied("filesystem permission denied")
        }
        _ => Error::Io(err),
    }
}

fn is_not_found(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::NotFound
}

impl VaultRepo {
    /// Resolve a plaintext directory path to its ciphertext directory and
    /// validated `DirMeta`. Must be called with the tree lock held.
    pub(crate) fn resolve_dir_locked(&self, dir: &PlainRelPath) -> Result<ResolvedDir> {
        let mac_key = self.inner.session.subkeys().mac_key();
        let name_key = self.inner.session.subkeys().name_key();
        let mut current = self.root().to_path_buf();
        let mut meta = self.inner.dir_cache.get_or_load(mac_key, &current)?;
        for component in dir.components() {
            let encoded = encrypt_name(name_key, meta.dir_id(), component)?;
            let next = current.join(&encoded);
            let md = fs::symlink_metadata(&next).map_err(map_io)?;
            if md.file_type().is_symlink() {
                return Err(Error::Unsupported("symbolic links are not supported"));
            }
            if !md.is_dir() {
                return Err(Error::NotADirectory);
            }
            meta = self.inner.dir_cache.get_or_load(mac_key, &next)?;
            current = next;
        }
        Ok(ResolvedDir {
            cipher_abs: current,
            meta,
        })
    }

    /// Resolve the parent directory and encrypted leaf name for `path`.
    /// Must be called with the tree lock held.
    pub(crate) fn resolve_entry_locked(&self, path: &PlainRelPath) -> Result<ResolvedEntry> {
        if path.is_root() {
            return Err(Error::IsADirectory);
        }
        let parent_path = path.parent().unwrap_or_else(PlainRelPath::root);
        let parent = self.resolve_dir_locked(&parent_path)?;
        let name = path
            .file_name()
            .ok_or(Error::InvalidPath("missing leaf name"))?;
        let name_key = self.inner.session.subkeys().name_key();
        let leaf = encrypt_name(name_key, parent.meta.dir_id(), name)?;
        Ok(ResolvedEntry {
            cipher_abs: parent.cipher_abs.join(leaf),
        })
    }

    /// Stat a file or directory by plaintext relative path.
    pub fn stat(&self, path: &PlainRelPath) -> Result<EntryInfo> {
        let _guard = self.inner.tree_read();
        self.stat_locked(path)
    }

    pub(crate) fn stat_locked(&self, path: &PlainRelPath) -> Result<EntryInfo> {
        let mac_key = self.inner.session.subkeys().mac_key();
        if path.is_root() {
            let root = self.root();
            let _meta = self.inner.dir_cache.get_or_load(mac_key, root)?;
            let md = fs::symlink_metadata(root).map_err(map_io)?;
            return Ok(EntryInfo {
                path: path.clone(),
                kind: EntryKind::Directory,
                size: 0,
                ciphertext_size: 0,
                accessed: md.accessed().ok(),
                modified: md.modified().ok(),
            });
        }
        if self.inner.is_pending_delete(&path.to_string()) {
            return Err(Error::NotFound);
        }
        let entry = self.resolve_entry_locked(path)?;
        let md = fs::symlink_metadata(&entry.cipher_abs).map_err(map_io)?;
        if md.file_type().is_symlink() {
            return Err(Error::Unsupported("symbolic links are not supported"));
        }
        if md.is_dir() {
            let _meta = self
                .inner
                .dir_cache
                .get_or_load(mac_key, &entry.cipher_abs)?;
            return Ok(EntryInfo {
                path: path.clone(),
                kind: EntryKind::Directory,
                size: 0,
                ciphertext_size: 0,
                accessed: md.accessed().ok(),
                modified: md.modified().ok(),
            });
        }
        if !md.is_file() {
            return Err(Error::Unsupported("unexpected entry type"));
        }
        let ct_len = md.len();
        let mut file = Self::open_for_header_read(&entry.cipher_abs).map_err(map_io)?;
        if ct_len < crate::constants::FILE_HEADER_LEN as u64 {
            return Err(Error::CorruptFile("truncated file header"));
        }
        let mut header_bytes = [0u8; crate::constants::FILE_HEADER_LEN];
        std::io::Read::read_exact(&mut file, &mut header_bytes)
            .map_err(|e| map_header_read_error(&e))?;
        parse_header(mac_key, &header_bytes)?;
        let size = plaintext_size_from_ciphertext_len(ct_len)?;
        Ok(EntryInfo {
            path: path.clone(),
            kind: EntryKind::File,
            size,
            ciphertext_size: ct_len,
            accessed: md.accessed().ok(),
            modified: md.modified().ok(),
        })
    }

    /// Open a ciphertext file for internal header validation without bumping
    /// atime on Linux when permitted (falls back to a normal open).
    fn open_for_header_read(path: &std::path::Path) -> std::io::Result<fs::File> {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            const O_NOATIME: i32 = 0o1000000;
            match fs::OpenOptions::new()
                .read(true)
                .custom_flags(O_NOATIME)
                .open(path)
            {
                Ok(file) => return Ok(file),
                Err(err) if err.raw_os_error() == Some(1) => {}
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {}
                Err(err) => return Err(err),
            }
        }
        fs::File::open(path)
    }

    /// Set the underlying ciphertext file/directory access and modification
    /// times. `None` leaves that timestamp unchanged.
    pub fn set_times(
        &self,
        path: &PlainRelPath,
        atime: Option<SystemTime>,
        mtime: Option<SystemTime>,
    ) -> Result<()> {
        if atime.is_none() && mtime.is_none() {
            return Ok(());
        }
        let _guard = self.inner.tree_write();
        if !path.is_root() && self.inner.is_pending_delete(&path.to_string()) {
            return Err(Error::NotFound);
        }
        let target = if path.is_root() {
            self.root().to_path_buf()
        } else {
            self.resolve_entry_locked(path)?.cipher_abs
        };
        let md = fs::symlink_metadata(&target).map_err(map_io)?;
        if md.file_type().is_symlink() {
            return Err(Error::Unsupported("symbolic links are not supported"));
        }
        // Fill unspecified fields from current metadata: on some platforms
        // (notably Linux utimensat) an omitted timestamp is treated as "now"
        // instead of "keep unchanged".
        let resolved_atime = atime.or_else(|| md.accessed().ok());
        let resolved_mtime = mtime.or_else(|| md.modified().ok());
        let mut times = std::fs::FileTimes::new();
        if let Some(atime) = resolved_atime {
            times = times.set_accessed(atime);
        }
        if let Some(mtime) = resolved_mtime {
            times = times.set_modified(mtime);
        }
        std::fs::set_times(&target, times).map_err(Error::Io)?;
        Ok(())
    }

    /// List a directory, decrypting entry names and hiding internal files.
    ///
    /// Results are sorted by plaintext name. Pending-delete entries are hidden.
    pub fn read_dir(&self, dir: &PlainRelPath) -> Result<Vec<DirEntry>> {
        let _guard = self.inner.tree_read();
        let name_key = self.inner.session.subkeys().name_key();
        let resolved = self.resolve_dir_locked(dir)?;
        let is_root = dir.is_root();
        let mut entries = Vec::new();
        let rd = fs::read_dir(&resolved.cipher_abs).map_err(map_io)?;
        for entry_result in rd {
            let entry = match entry_result {
                Ok(entry) => entry,
                Err(err) => {
                    tracing::warn!(
                        dir = %dir,
                        error = %err,
                        "skipping unreadable directory entry in encrypted vault"
                    );
                    continue;
                }
            };
            let file_name = entry.file_name();
            let Some(cipher_name) = file_name.to_str() else {
                tracing::warn!(
                    dir = %dir,
                    "skipping non-UTF-8 ciphertext entry name in encrypted vault"
                );
                continue;
            };
            if cipher_name == DIR_META_FILE {
                continue;
            }
            if is_root && cipher_name == VAULT_DIR {
                continue;
            }
            let plain_name = match decrypt_name(name_key, resolved.meta.dir_id(), cipher_name) {
                Ok(name) => name,
                Err(err) => {
                    tracing::warn!(
                        dir = %dir,
                        cipher_name = %cipher_name,
                        error = %err,
                        "skipping undecryptable entry in encrypted vault (corrupt name or wrong key)"
                    );
                    continue;
                }
            };
            let plain_path = match dir.join(&plain_name) {
                Ok(path) => path,
                Err(err) => {
                    tracing::warn!(
                        dir = %dir,
                        cipher_name = %cipher_name,
                        error = %err,
                        "skipping entry with invalid decrypted name in encrypted vault"
                    );
                    continue;
                }
            };
            if self.inner.is_pending_delete(&plain_path.to_string()) {
                continue;
            }
            let md = match entry.metadata() {
                Ok(md) => md,
                Err(err) => {
                    tracing::warn!(
                        dir = %dir,
                        cipher_name = %cipher_name,
                        error = %err,
                        "skipping entry whose metadata cannot be read"
                    );
                    continue;
                }
            };
            let file_type = md.file_type();
            if file_type.is_symlink() {
                tracing::warn!(
                    dir = %dir,
                    cipher_name = %cipher_name,
                    "skipping symbolic link in encrypted vault"
                );
                continue;
            }
            let kind = if file_type.is_dir() {
                EntryKind::Directory
            } else if file_type.is_file() {
                EntryKind::File
            } else {
                tracing::warn!(
                    dir = %dir,
                    cipher_name = %cipher_name,
                    "skipping special/unsupported entry in encrypted vault"
                );
                continue;
            };
            entries.push(DirEntry {
                name: plain_name,
                kind,
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    /// Create a directory (and only its final component; parent must exist).
    pub fn create_dir(&self, path: &PlainRelPath) -> Result<()> {
        if path.is_root() {
            return Err(Error::AlreadyExists);
        }
        let _guard = self.inner.tree_write();
        if self.inner.is_pending_delete(&path.to_string()) {
            return Err(Error::AlreadyExists);
        }
        let entry = self.resolve_entry_locked(path)?;
        match fs::create_dir(&entry.cipher_abs) {
            Ok(()) => {}
            Err(err) => return Err(map_io(err)),
        }
        let mac_key = self.inner.session.subkeys().mac_key();
        match create_dir_meta(mac_key, &entry.cipher_abs) {
            Ok(meta) => {
                self.inner.dir_cache.insert(&entry.cipher_abs, meta);
                Ok(())
            }
            Err(err) => {
                let _ = fs::remove_dir(&entry.cipher_abs);
                Err(err)
            }
        }
    }

    /// Remove an empty directory.
    pub fn remove_dir(&self, path: &PlainRelPath) -> Result<()> {
        if path.is_root() {
            return Err(Error::InvalidArgument("cannot remove vault root"));
        }
        let _guard = self.inner.tree_write();
        if self.inner.is_pending_delete(&path.to_string()) {
            return Err(Error::NotFound);
        }
        let entry = self.resolve_entry_locked(path)?;
        let md = fs::symlink_metadata(&entry.cipher_abs).map_err(map_io)?;
        if md.file_type().is_symlink() {
            return Err(Error::Unsupported("symbolic links are not supported"));
        }
        if !md.is_dir() {
            return Err(Error::NotADirectory);
        }
        ensure_dir_empty_except_meta(&entry.cipher_abs)?;
        if let Err(err) = fs::remove_file(dir_meta_path(&entry.cipher_abs)) {
            if !is_not_found(&err) {
                return Err(Error::Io(err));
            }
        }
        fs::remove_dir(&entry.cipher_abs).map_err(map_io)?;
        self.inner.dir_cache.remove(&entry.cipher_abs);
        Ok(())
    }

    /// Remove a file. If open handles exist, deletion is deferred until the
    /// last handle is closed (entry is hidden immediately).
    pub fn remove_file(&self, path: &PlainRelPath) -> Result<()> {
        if path.is_root() {
            return Err(Error::IsADirectory);
        }
        let _guard = self.inner.tree_write();
        let key = path.to_string();
        if self.inner.is_pending_delete(&key) {
            return Err(Error::NotFound);
        }
        let entry = self.resolve_entry_locked(path)?;
        let md = fs::symlink_metadata(&entry.cipher_abs).map_err(map_io)?;
        if md.file_type().is_symlink() {
            return Err(Error::Unsupported("symbolic links are not supported"));
        }
        if md.is_dir() {
            return Err(Error::IsADirectory);
        }
        if !md.is_file() {
            return Err(Error::Unsupported("unexpected entry type"));
        }
        if self.inner.has_live_handles(&key) {
            self.inner
                .pending_deletes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, entry.cipher_abs);
            return Ok(());
        }
        fs::remove_file(&entry.cipher_abs).map_err(map_io)?;
        self.inner.remove_dead_open_record(&key);
        Ok(())
    }

    /// Rename/move a file or directory. Files may overwrite an existing file;
    /// directories may replace an empty directory.
    pub fn rename(&self, from: &PlainRelPath, to: &PlainRelPath) -> Result<()> {
        if from.is_root() || to.is_root() {
            return Err(Error::InvalidArgument("cannot rename vault root"));
        }
        let _guard = self.inner.tree_write();
        let from_key = from.to_string();
        let to_key = to.to_string();
        if self.inner.is_pending_delete(&from_key) {
            return Err(Error::NotFound);
        }
        let src = self.resolve_entry_locked(from)?;
        let src_md = fs::symlink_metadata(&src.cipher_abs).map_err(map_io)?;
        if src_md.file_type().is_symlink() {
            return Err(Error::Unsupported("symbolic links are not supported"));
        }
        let src_is_dir = src_md.is_dir();
        if !src_is_dir && !src_md.is_file() {
            return Err(Error::Unsupported("unexpected entry type"));
        }
        if from == to {
            return Ok(());
        }
        if src_is_dir && to.starts_with(from) {
            return Err(Error::InvalidArgument(
                "cannot move a directory into itself",
            ));
        }
        if self.inner.is_pending_delete(&to_key) {
            return Err(Error::AlreadyExists);
        }
        let dst = self.resolve_entry_locked(to)?;
        let dst_md = match fs::symlink_metadata(&dst.cipher_abs) {
            Ok(md) => Some(md),
            Err(err) if is_not_found(&err) => None,
            Err(err) => return Err(map_io(err)),
        };
        if let Some(dst_md) = dst_md {
            if dst_md.file_type().is_symlink() {
                return Err(Error::Unsupported("symbolic links are not supported"));
            }
            if src_is_dir {
                if !dst_md.is_dir() {
                    return Err(Error::NotADirectory);
                }
                ensure_dir_empty_except_meta(&dst.cipher_abs)?;
                if let Err(err) = fs::remove_file(dir_meta_path(&dst.cipher_abs)) {
                    if !is_not_found(&err) {
                        return Err(Error::Io(err));
                    }
                }
                fs::remove_dir(&dst.cipher_abs).map_err(map_io)?;
                self.inner.dir_cache.remove(&dst.cipher_abs);
            } else {
                if dst_md.is_dir() {
                    return Err(Error::IsADirectory);
                }
                if self.inner.has_live_handles(&to_key) {
                    return Err(Error::AlreadyExists);
                }
                fs::remove_file(&dst.cipher_abs).map_err(map_io)?;
                self.inner.remove_dead_open_record(&to_key);
            }
        }
        fs::rename(&src.cipher_abs, &dst.cipher_abs).map_err(map_io)?;
        if src_is_dir {
            self.inner.dir_cache.clear();
            self.inner
                .remap_after_dir_rename(from, to, &src.cipher_abs, &dst.cipher_abs);
        } else {
            self.inner.rename_open_record(from, to);
        }
        Ok(())
    }
}

fn ensure_dir_empty_except_meta(cipher_dir: &std::path::Path) -> Result<()> {
    let rd = fs::read_dir(cipher_dir).map_err(map_io)?;
    for entry in rd {
        let entry = entry.map_err(Error::Io)?;
        if entry.file_name() != OsStr::new(DIR_META_FILE) {
            return Err(Error::DirectoryNotEmpty);
        }
    }
    Ok(())
}

fn map_header_read_error(err: &std::io::Error) -> Error {
    if err.kind() == std::io::ErrorKind::UnexpectedEof {
        Error::CorruptFile("truncated file header")
    } else {
        Error::Io(std::io::Error::new(err.kind(), err.to_string()))
    }
}
