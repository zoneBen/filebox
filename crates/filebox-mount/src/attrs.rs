//! Platform-independent file attributes.

use std::time::SystemTime;

use filebox_core::repo::{EntryInfo, EntryKind};

use crate::config::VfsConfig;

/// Kind of VFS entry (symlinks and special files are unsupported in v1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    File,
    Directory,
}

/// Attributes reported through [`crate::VfsOps`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAttr {
    pub ino: u64,
    /// Plaintext size in bytes.
    pub size: u64,
    /// Allocated size in 512-byte blocks.
    pub blocks: u64,
    pub atime: SystemTime,
    pub mtime: SystemTime,
    pub ctime: SystemTime,
    pub crtime: SystemTime,
    pub kind: FileKind,
    pub perm: u16,
    pub nlink: u32,
    pub uid: u32,
    pub gid: u32,
}

/// Build [`FileAttr`] from core repository metadata.
pub fn attr_from_info(ino: u64, info: &EntryInfo, cfg: &VfsConfig) -> FileAttr {
    let mtime = info.modified.unwrap_or(SystemTime::UNIX_EPOCH);
    let atime = info.accessed.unwrap_or(mtime);
    let (kind, perm, nlink) = match info.kind {
        EntryKind::File => (FileKind::File, cfg.file_mode, 1),
        EntryKind::Directory => (FileKind::Directory, cfg.dir_mode, 2),
    };
    FileAttr {
        ino,
        size: info.size,
        blocks: info.size.div_ceil(512),
        atime,
        mtime,
        ctime: mtime,
        crtime: mtime,
        kind,
        perm,
        nlink,
        uid: cfg.uid,
        gid: cfg.gid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_file_and_directory_attrs() {
        let cfg = VfsConfig::default();
        let modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(100);
        let file_info = EntryInfo {
            path: filebox_core::repo::PlainRelPath::parse("a.txt").unwrap(),
            kind: EntryKind::File,
            size: 513,
            ciphertext_size: 553,
            accessed: Some(modified),
            modified: Some(modified),
        };
        let attr = attr_from_info(7, &file_info, &cfg);
        assert_eq!(attr.ino, 7);
        assert_eq!(attr.kind, FileKind::File);
        assert_eq!(attr.size, 513);
        assert_eq!(attr.blocks, 2);
        assert_eq!(attr.perm, 0o644);
        assert_eq!(attr.nlink, 1);
        assert_eq!(attr.uid, 1000);
        assert_eq!(attr.gid, 1000);
        assert_eq!(attr.mtime, modified);
        assert_eq!(attr.atime, modified);

        let dir_info = EntryInfo {
            path: filebox_core::repo::PlainRelPath::root(),
            kind: EntryKind::Directory,
            size: 0,
            ciphertext_size: 0,
            accessed: None,
            modified: None,
        };
        let attr = attr_from_info(1, &dir_info, &cfg);
        assert_eq!(attr.kind, FileKind::Directory);
        assert_eq!(attr.perm, 0o755);
        assert_eq!(attr.nlink, 2);
        assert_eq!(attr.size, 0);
        assert_eq!(attr.blocks, 0);
        assert_eq!(attr.mtime, SystemTime::UNIX_EPOCH);
    }
}
