//! Platform-independent VFS operations backed by `filebox-core::repo`.

use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use filebox_core::constants::RESERVED_NAMES;
use filebox_core::format::name::validate_plaintext_name;
use filebox_core::repo::{EntryKind, OpenOptions as RepoOpenOptions, PlainRelPath, VaultRepo};

use crate::attrs::{attr_from_info, FileAttr, FileKind};
use crate::cache::AttrCache;
use crate::config::VfsConfig;
use crate::error::{Result, VfsError};
use crate::events::{PathChangeKind, PathChanged};
use crate::handle::{HandleTable, OpenFlags, Target};
use crate::id::{IdMap, ROOT_INO};
use crate::locking::VfsLocks;
use crate::statfs::{statfs_for_path, StatFs};

/// Directory entry returned by [`VfsOps::readdir`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub ino: u64,
    pub name: String,
    pub kind: FileKind,
}

/// Rename behavior flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RenameFlags {
    /// Fail with [`VfsError::AlreadyExists`] if the destination exists.
    pub noreplace: bool,
    /// Atomically exchange source and destination (unsupported in v1).
    pub exchange: bool,
}

/// Requested attribute changes for [`VfsOps::setattr`].
#[derive(Debug, Clone, Default)]
pub struct SetAttr {
    pub size: Option<u64>,
    pub atime: Option<SystemTime>,
    pub mtime: Option<SystemTime>,
    pub mode: Option<u16>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}

impl SetAttr {
    fn is_empty(&self) -> bool {
        self.size.is_none()
            && self.atime.is_none()
            && self.mtime.is_none()
            && self.mode.is_none()
            && self.uid.is_none()
            && self.gid.is_none()
    }
}

/// Platform-independent VFS operation interface.
///
/// Implemented by [`Vfs`]; FUSE/Dokan adapters translate their callbacks into
/// these methods.
pub trait VfsOps: Send + Sync {
    fn lookup(&self, parent: u64, name: &str) -> Result<FileAttr>;
    fn getattr(&self, ino: u64) -> Result<FileAttr>;
    fn readdir(&self, ino: u64) -> Result<Vec<DirEntry>>;
    fn open(&self, ino: u64, flags: OpenFlags) -> Result<u64>;
    fn read(&self, fh: u64, offset: i64, size: u32) -> Result<Vec<u8>>;
    fn write(&self, fh: u64, offset: i64, data: &[u8]) -> Result<u32>;
    fn flush(&self, fh: u64) -> Result<()>;
    fn fsync(&self, fh: u64) -> Result<()>;
    fn release(&self, fh: u64) -> Result<()>;
    fn create(
        &self,
        parent: u64,
        name: &str,
        flags: OpenFlags,
        mode: u16,
    ) -> Result<(FileAttr, u64)>;
    fn mkdir(&self, parent: u64, name: &str, mode: u16) -> Result<FileAttr>;
    fn unlink(&self, parent: u64, name: &str) -> Result<()>;
    fn rmdir(&self, parent: u64, name: &str) -> Result<()>;
    fn rename(
        &self,
        parent: u64,
        name: &str,
        new_parent: u64,
        new_name: &str,
        flags: RenameFlags,
    ) -> Result<()>;
    fn truncate(&self, target: Target, size: u64) -> Result<()>;
    fn setattr(&self, ino: u64, changes: SetAttr) -> Result<FileAttr>;
    fn statfs(&self) -> StatFs;
    fn invalidate_all(&self);
}

/// VFS implementation over a [`VaultRepo`].
pub struct Vfs {
    repo: VaultRepo,
    config: VfsConfig,
    id_map: Mutex<IdMap>,
    attrs: AttrCache,
    handles: Mutex<HandleTable>,
    locks: VfsLocks,
}

impl Vfs {
    /// Create a VFS instance for an unlocked repository.
    pub fn new(repo: VaultRepo, config: VfsConfig) -> Self {
        let attrs = AttrCache::new(config.attr_ttl);
        Self {
            repo,
            config,
            id_map: Mutex::new(IdMap::new()),
            attrs,
            handles: Mutex::new(HandleTable::new()),
            locks: VfsLocks::new(),
        }
    }

    /// Underlying repository.
    pub fn repo(&self) -> &VaultRepo {
        &self.repo
    }

    /// Configuration for this mount instance.
    pub fn config(&self) -> &VfsConfig {
        &self.config
    }

    /// Root inode number (always [`ROOT_INO`]).
    pub fn root_ino(&self) -> u64 {
        ROOT_INO
    }

    /// Number of currently open file handles.
    pub fn active_handle_count(&self) -> usize {
        self.handles_guard().len()
    }

    /// Inode of a directory's parent (root's parent is root).
    pub fn parent_ino(&self, ino: u64) -> Result<u64> {
        let _guard = self.locks.read();
        self.parent_ino_locked(ino)
    }

    fn id_map_guard(&self) -> MutexGuard<'_, IdMap> {
        self.id_map.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn handles_guard(&self) -> MutexGuard<'_, HandleTable> {
        self.handles.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn ensure_writable(&self) -> Result<()> {
        if self.config.read_only {
            Err(VfsError::ReadOnly)
        } else {
            Ok(())
        }
    }

    fn path_for_ino(&self, ino: u64) -> Result<PlainRelPath> {
        self.id_map_guard()
            .path_for_ino(ino)
            .ok_or(VfsError::NotFound)
    }

    fn ino_of_path(&self, path: &PlainRelPath) -> Option<u64> {
        self.id_map_guard().ino_of(path)
    }

    fn ino_for_path(&self, path: &PlainRelPath) -> u64 {
        self.id_map_guard().ino_for_path(path)
    }

    fn emit(&self, event: PathChanged) {
        if let Some(sink) = &self.config.event_sink {
            sink.on_path_changed(&event);
        }
    }

    fn get_handle(&self, fh: u64) -> Result<std::sync::Arc<crate::handle::OpenHandle>> {
        self.handles_guard().get(fh)
    }

    fn parent_ino_locked(&self, ino: u64) -> Result<u64> {
        let path = self.path_for_ino(ino)?;
        let parent = path.parent().unwrap_or_else(PlainRelPath::root);
        Ok(self.ino_for_path(&parent))
    }

    fn attr_for_path_locked(&self, path: &PlainRelPath) -> Result<FileAttr> {
        if let Some(ino) = self.ino_of_path(path) {
            if let Some(attr) = self.attrs.get(ino) {
                return Ok(attr);
            }
        }
        let info = self.repo.stat(path).map_err(VfsError::from)?;
        let ino = self.ino_for_path(path);
        let attr = attr_from_info(ino, &info, &self.config);
        self.attrs.insert(attr.clone());
        Ok(attr)
    }

    fn getattr_locked(&self, ino: u64) -> Result<FileAttr> {
        if let Some(attr) = self.attrs.get(ino) {
            return Ok(attr);
        }
        let path = self.path_for_ino(ino)?;
        let info = self.repo.stat(&path).map_err(VfsError::from)?;
        let attr = attr_from_info(ino, &info, &self.config);
        self.attrs.insert(attr.clone());
        Ok(attr)
    }

    fn cleanup_ino_after_release(&self, ino: u64) {
        if ino == ROOT_INO {
            return;
        }
        if self.handles_guard().has_open_ino(ino) {
            return;
        }
        if let Ok(path) = self.path_for_ino(ino) {
            if self.repo.stat(&path).is_err() {
                self.attrs.invalidate(ino);
                self.id_map_guard().remove_ino(ino);
            }
        }
    }

    fn invalidate_all_impl(&self) {
        let _guard = self.locks.write();
        self.repo.clear_dir_cache();
        self.attrs.clear();
        let entries: Vec<(u64, PlainRelPath)> = self.id_map_guard().entries();
        for (ino, path) in entries {
            if ino == ROOT_INO {
                continue;
            }
            if self.handles_guard().has_open_ino(ino) {
                continue;
            }
            if self.repo.stat(&path).is_err() {
                self.id_map_guard().remove_ino(ino);
            }
        }
    }
}

fn validate_source_name(name: &str) -> Result<()> {
    if name.is_empty() || name.contains('/') || name.contains('\0') || name == "." || name == ".." {
        return Err(VfsError::InvalidName);
    }
    if RESERVED_NAMES.contains(&name) {
        return Err(VfsError::NotFound);
    }
    validate_plaintext_name(name).map_err(VfsError::from)
}

fn validate_target_name(name: &str) -> Result<()> {
    if name.is_empty() || name.contains('/') || name.contains('\0') || name == "." || name == ".." {
        return Err(VfsError::InvalidName);
    }
    if RESERVED_NAMES.contains(&name) {
        return Err(VfsError::PermissionDenied);
    }
    validate_plaintext_name(name).map_err(VfsError::from)
}

fn child_path(parent_path: &PlainRelPath, name: &str) -> Result<PlainRelPath> {
    if name.is_empty() || name.contains('/') || name.contains('\0') {
        return Err(VfsError::InvalidName);
    }
    parent_path.join(name).map_err(VfsError::from)
}

impl VfsOps for Vfs {
    fn lookup(&self, parent: u64, name: &str) -> Result<FileAttr> {
        let _guard = self.locks.read();
        let parent_path = self.path_for_ino(parent)?;
        let parent_info = self.repo.stat(&parent_path).map_err(VfsError::from)?;
        if parent_info.kind != EntryKind::Directory {
            return Err(VfsError::NotADirectory);
        }
        if name == "." {
            return self.getattr_locked(parent);
        }
        if name == ".." {
            let p = self.parent_ino_locked(parent)?;
            return self.getattr_locked(p);
        }
        validate_source_name(name)?;
        let child = child_path(&parent_path, name)?;
        self.attr_for_path_locked(&child)
    }

    fn getattr(&self, ino: u64) -> Result<FileAttr> {
        let _guard = self.locks.read();
        self.getattr_locked(ino)
    }

    fn readdir(&self, ino: u64) -> Result<Vec<DirEntry>> {
        let _guard = self.locks.read();
        let path = self.path_for_ino(ino)?;
        let entries = self.repo.read_dir(&path).map_err(VfsError::from)?;
        let mut out = Vec::with_capacity(entries.len());
        for entry in entries {
            let child = match path.join(&entry.name) {
                Ok(child) => child,
                Err(err) => {
                    tracing::warn!(
                        dir = %path,
                        entry = %entry.name,
                        error = %err,
                        "skipping entry with invalid mounted path"
                    );
                    continue;
                }
            };
            // Validate that the entry's directory metadata or file header can
            // actually be read before exposing it. A single corrupt/undecryptable
            // file or directory must never make the whole mount unreadable.
            let attr = if let Some(child_ino) = self.ino_of_path(&child) {
                if let Some(attr) = self.attrs.get(child_ino) {
                    attr
                } else {
                    match self.repo.stat(&child) {
                        Ok(info) => {
                            let attr = attr_from_info(child_ino, &info, &self.config);
                            self.attrs.insert(attr.clone());
                            attr
                        }
                        Err(err) => {
                            tracing::warn!(
                                path = %child,
                                error = %err,
                                "skipping corrupt or undecryptable vault entry"
                            );
                            continue;
                        }
                    }
                }
            } else {
                match self.repo.stat(&child) {
                    Ok(info) => {
                        let child_ino = self.ino_for_path(&child);
                        let attr = attr_from_info(child_ino, &info, &self.config);
                        self.attrs.insert(attr.clone());
                        attr
                    }
                    Err(err) => {
                        tracing::warn!(
                            path = %child,
                            error = %err,
                            "skipping corrupt or undecryptable vault entry"
                        );
                        continue;
                    }
                }
            };
            let kind = attr.kind;
            out.push(DirEntry {
                ino: attr.ino,
                name: entry.name,
                kind,
            });
        }
        Ok(out)
    }

    fn open(&self, ino: u64, flags: OpenFlags) -> Result<u64> {
        flags.validate()?;
        let _guard = self.locks.read();
        if self.config.read_only && flags.mutates_existing() {
            return Err(VfsError::ReadOnly);
        }
        let path = self.path_for_ino(ino)?;
        let options = RepoOpenOptions {
            read: flags.read,
            write: flags.write,
            append: flags.append,
            truncate: flags.truncate,
            create: false,
            create_new: false,
        };
        let file = self
            .repo
            .open_file(&path, options)
            .map_err(VfsError::from)?;
        let fh = self.handles_guard().insert(ino, file, flags);
        if flags.truncate {
            self.attrs.invalidate(ino);
            self.emit(PathChanged::simple(path, PathChangeKind::Modified));
        }
        Ok(fh)
    }

    fn read(&self, fh: u64, offset: i64, size: u32) -> Result<Vec<u8>> {
        let handle = self.get_handle(fh)?;
        if !handle.flags.read {
            return Err(VfsError::PermissionDenied);
        }
        if offset < 0 {
            return Err(VfsError::InvalidArgument("negative offset"));
        }
        if size == 0 {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u8; size as usize];
        let n = handle
            .file
            .read_at(offset as u64, &mut buf)
            .map_err(VfsError::from)?;
        buf.truncate(n);
        Ok(buf)
    }

    fn write(&self, fh: u64, offset: i64, data: &[u8]) -> Result<u32> {
        let handle = self.get_handle(fh)?;
        if !handle.flags.write {
            return Err(VfsError::PermissionDenied);
        }
        if self.config.read_only {
            return Err(VfsError::ReadOnly);
        }
        if offset < 0 {
            return Err(VfsError::InvalidArgument("negative offset"));
        }
        let written = handle
            .file
            .write_at(offset as u64, data)
            .map_err(VfsError::from)?;
        let written = u32::try_from(written)
            .map_err(|_| VfsError::InvalidArgument("write result exceeds u32"))?;
        self.attrs.invalidate(handle.ino);
        self.emit(PathChanged::simple(
            handle.file.path(),
            PathChangeKind::Modified,
        ));
        Ok(written)
    }

    fn flush(&self, fh: u64) -> Result<()> {
        let handle = self.get_handle(fh)?;
        handle.file.flush().map_err(VfsError::from)
    }

    fn fsync(&self, fh: u64) -> Result<()> {
        let handle = self.get_handle(fh)?;
        handle.file.sync_all().map_err(VfsError::from)
    }

    fn release(&self, fh: u64) -> Result<()> {
        let handle = self.handles_guard().remove(fh)?;
        let ino = handle.ino;
        drop(handle);
        self.cleanup_ino_after_release(ino);
        Ok(())
    }

    fn create(
        &self,
        parent: u64,
        name: &str,
        flags: OpenFlags,
        _mode: u16,
    ) -> Result<(FileAttr, u64)> {
        let _guard = self.locks.write();
        self.ensure_writable()?;
        flags.validate()?;
        validate_target_name(name)?;
        let parent_path = self.path_for_ino(parent)?;
        let child = child_path(&parent_path, name)?;
        // Force write access at the core layer to create the encrypted header;
        // the VFS handle still enforces the caller's requested flags.
        let options = RepoOpenOptions {
            read: true,
            write: true,
            append: flags.append,
            truncate: flags.truncate,
            create: false,
            create_new: true,
        };
        let file = self
            .repo
            .open_file(&child, options)
            .map_err(VfsError::from)?;
        let attr = self.attr_for_path_locked(&child)?;
        self.attrs.invalidate(parent);
        let ino = attr.ino;
        let fh = self.handles_guard().insert(ino, file, flags);
        self.emit(PathChanged::simple(child, PathChangeKind::Created));
        Ok((attr, fh))
    }

    fn mkdir(&self, parent: u64, name: &str, _mode: u16) -> Result<FileAttr> {
        let _guard = self.locks.write();
        self.ensure_writable()?;
        validate_target_name(name)?;
        let parent_path = self.path_for_ino(parent)?;
        let child = child_path(&parent_path, name)?;
        self.repo.create_dir(&child).map_err(VfsError::from)?;
        let attr = self.attr_for_path_locked(&child)?;
        self.attrs.invalidate(parent);
        self.emit(PathChanged::simple(child, PathChangeKind::DirectoryCreated));
        Ok(attr)
    }

    fn unlink(&self, parent: u64, name: &str) -> Result<()> {
        let _guard = self.locks.write();
        self.ensure_writable()?;
        validate_source_name(name)?;
        let parent_path = self.path_for_ino(parent)?;
        let child = child_path(&parent_path, name)?;
        let child_ino = self.ino_of_path(&child);
        self.repo.remove_file(&child).map_err(VfsError::from)?;
        self.attrs.invalidate(parent);
        if let Some(ino) = child_ino {
            self.attrs.invalidate(ino);
            let still_open = self.handles_guard().has_open_ino(ino);
            if !still_open {
                self.id_map_guard().remove_ino(ino);
            }
        }
        self.emit(PathChanged::simple(child, PathChangeKind::Deleted));
        Ok(())
    }

    fn rmdir(&self, parent: u64, name: &str) -> Result<()> {
        let _guard = self.locks.write();
        self.ensure_writable()?;
        validate_source_name(name)?;
        let parent_path = self.path_for_ino(parent)?;
        let child = child_path(&parent_path, name)?;
        let child_ino = self.ino_of_path(&child);
        self.repo.remove_dir(&child).map_err(VfsError::from)?;
        self.attrs.invalidate(parent);
        if let Some(ino) = child_ino {
            self.attrs.invalidate(ino);
            self.id_map_guard().remove_ino(ino);
        }
        self.emit(PathChanged::simple(child, PathChangeKind::DirectoryDeleted));
        Ok(())
    }

    fn rename(
        &self,
        parent: u64,
        name: &str,
        new_parent: u64,
        new_name: &str,
        flags: RenameFlags,
    ) -> Result<()> {
        let _guard = self.locks.write();
        self.ensure_writable()?;
        if flags.exchange {
            return Err(VfsError::Unsupported("RENAME_EXCHANGE is not supported"));
        }
        validate_source_name(name)?;
        validate_target_name(new_name)?;
        let old_parent_path = self.path_for_ino(parent)?;
        let new_parent_path = self.path_for_ino(new_parent)?;
        let old_path = child_path(&old_parent_path, name)?;
        let new_path = child_path(&new_parent_path, new_name)?;

        if old_path == new_path {
            self.repo
                .rename(&old_path, &new_path)
                .map_err(VfsError::from)?;
            return Ok(());
        }
        if flags.noreplace {
            match self.repo.stat(&new_path) {
                Ok(_) => return Err(VfsError::AlreadyExists),
                Err(filebox_core::Error::NotFound) => {}
                Err(err) => return Err(err.into()),
            }
        }
        let dest_ino = self.ino_of_path(&new_path);
        self.repo
            .rename(&old_path, &new_path)
            .map_err(VfsError::from)?;
        if let Some(dest_ino) = dest_ino {
            let still_open = self.handles_guard().has_open_ino(dest_ino);
            if !still_open {
                self.id_map_guard().remove_ino(dest_ino);
                self.attrs.invalidate(dest_ino);
            }
        }
        self.id_map_guard().rename_prefix(&old_path, &new_path);
        self.attrs.clear();
        self.emit(PathChanged::renamed(new_path, old_path));
        Ok(())
    }

    fn truncate(&self, target: Target, size: u64) -> Result<()> {
        let _guard = self.locks.write();
        self.ensure_writable()?;
        match target {
            Target::Handle(fh) => {
                let handle = self.get_handle(fh)?;
                if !handle.flags.write {
                    return Err(VfsError::PermissionDenied);
                }
                handle.file.set_len(size).map_err(VfsError::from)?;
                let path = handle.file.path();
                self.attrs.invalidate(handle.ino);
                self.emit(PathChanged::simple(path, PathChangeKind::Modified));
            }
            Target::Inode(ino) => {
                let path = self.path_for_ino(ino)?;
                let file = self
                    .repo
                    .open_file(&path, RepoOpenOptions::read_write())
                    .map_err(VfsError::from)?;
                file.set_len(size).map_err(VfsError::from)?;
                drop(file);
                self.attrs.invalidate(ino);
                self.emit(PathChanged::simple(path, PathChangeKind::Modified));
            }
        }
        Ok(())
    }

    fn setattr(&self, ino: u64, changes: SetAttr) -> Result<FileAttr> {
        let _guard = self.locks.write();
        if !changes.is_empty() {
            self.ensure_writable()?;
        }
        let path = self.path_for_ino(ino)?;

        if let Some(size) = changes.size {
            let file = self
                .repo
                .open_file(&path, RepoOpenOptions::read_write())
                .map_err(VfsError::from)?;
            file.set_len(size).map_err(VfsError::from)?;
            drop(file);
            self.attrs.invalidate(ino);
            self.emit(PathChanged::simple(path.clone(), PathChangeKind::Modified));
        }

        let times_changed = changes.atime.is_some() || changes.mtime.is_some();
        if times_changed {
            self.repo
                .set_times(&path, changes.atime, changes.mtime)
                .map_err(VfsError::from)?;
            self.attrs.invalidate(ino);
        }

        let mut attr = self.getattr_locked(ino)?;
        let mut meta_changed = false;
        if let Some(mode) = changes.mode {
            attr.perm = mode & 0o7777;
            meta_changed = true;
        }
        if let Some(uid) = changes.uid {
            attr.uid = uid;
            meta_changed = true;
        }
        if let Some(gid) = changes.gid {
            attr.gid = gid;
            meta_changed = true;
        }
        if meta_changed {
            self.attrs.insert(attr.clone());
        }
        if meta_changed || times_changed {
            self.emit(PathChanged::simple(path, PathChangeKind::AttributeChanged));
        }
        Ok(attr)
    }

    fn statfs(&self) -> StatFs {
        statfs_for_path(self.repo.root())
    }

    fn invalidate_all(&self) {
        self.invalidate_all_impl();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_attr_empty_detection() {
        assert!(SetAttr::default().is_empty());
        assert!(!SetAttr {
            size: Some(0),
            ..SetAttr::default()
        }
        .is_empty());
    }

    #[test]
    fn name_validation_helpers() {
        assert!(validate_source_name("a.txt").is_ok());
        assert!(matches!(
            validate_source_name(".filebox"),
            Err(VfsError::NotFound)
        ));
        assert!(matches!(
            validate_source_name("a/b"),
            Err(VfsError::InvalidName)
        ));
        assert!(matches!(
            validate_target_name(".filebox-dir"),
            Err(VfsError::PermissionDenied)
        ));
        assert!(matches!(
            validate_target_name(".."),
            Err(VfsError::InvalidName)
        ));
        let long = "a".repeat(175);
        assert!(matches!(
            validate_target_name(&long),
            Err(VfsError::NameTooLong)
        ));
    }
}
