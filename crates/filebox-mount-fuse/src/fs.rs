//! `fuser::Filesystem` implementation forwarding to [`VfsOps`].

use std::ffi::OsStr;
use std::time::{Duration, SystemTime};

use filebox_mount::{
    FileAttr, FileKind, OpenFlags, RenameFlags as VfsRenameFlags, SetAttr as VfsSetAttr, Target,
    Vfs, VfsOps,
};
use fuser::{
    AccessFlags, Errno, FileHandle, FileType, Filesystem, FopenFlags, Generation, INodeNo,
    OpenAccMode, OpenFlags as FuseOpenFlags, RenameFlags as FuseRenameFlags, ReplyAttr,
    ReplyCreate, ReplyData, ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs,
    ReplyWrite, Request, SetAttr as FuseSetAttr, TimeOrNow,
};

pub use crate::errno::errno;

/// TTL used for kernel attribute/entry caching.
const TTL: Duration = Duration::from_secs(1);

/// FUSE filesystem backed by the FileBox VFS layer.
pub struct FuseFilesystem {
    vfs: std::sync::Arc<Vfs>,
    read_only: bool,
}

impl FuseFilesystem {
    /// Wrap a VFS instance for FUSE. `read_only` enforces read-only access checks.
    pub fn new(vfs: std::sync::Arc<Vfs>, read_only: bool) -> Self {
        Self { vfs, read_only }
    }

    /// Access the wrapped VFS.
    pub fn vfs(&self) -> &Vfs {
        &self.vfs
    }
}

fn name_str(name: &OsStr) -> Result<&str, Errno> {
    name.to_str().ok_or(Errno::EINVAL)
}

fn file_type(kind: FileKind) -> FileType {
    match kind {
        FileKind::File => FileType::RegularFile,
        FileKind::Directory => FileType::Directory,
    }
}

/// Convert VFS attributes into `fuser::FileAttr`.
pub fn to_fuse_attr(attr: &FileAttr) -> fuser::FileAttr {
    fuser::FileAttr {
        ino: INodeNo(attr.ino),
        size: attr.size,
        blocks: attr.blocks,
        atime: attr.atime,
        mtime: attr.mtime,
        ctime: attr.ctime,
        crtime: attr.crtime,
        kind: file_type(attr.kind),
        perm: attr.perm,
        nlink: attr.nlink,
        uid: attr.uid,
        gid: attr.gid,
        rdev: 0,
        blksize: 4096,
        flags: 0,
    }
}

/// Convert `fuser` open flags to VFS open flags.
pub fn convert_open_flags(flags: FuseOpenFlags) -> OpenFlags {
    let raw = flags.0;
    let (read, write) = match flags.acc_mode() {
        OpenAccMode::O_RDONLY => (true, false),
        OpenAccMode::O_WRONLY => (false, true),
        OpenAccMode::O_RDWR => (true, true),
    };
    let create = raw & libc::O_CREAT != 0;
    OpenFlags {
        read,
        write,
        append: raw & libc::O_APPEND != 0,
        truncate: raw & libc::O_TRUNC != 0,
        create,
        create_new: create && (raw & libc::O_EXCL != 0),
    }
}

/// Convert `fuser` rename flags to VFS rename flags.
pub fn convert_rename_flags(flags: FuseRenameFlags) -> VfsRenameFlags {
    #[cfg(target_os = "linux")]
    {
        VfsRenameFlags {
            noreplace: flags.contains(FuseRenameFlags::RENAME_NOREPLACE),
            exchange: flags.contains(FuseRenameFlags::RENAME_EXCHANGE),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = flags;
        VfsRenameFlags::default()
    }
}

fn time_or_now(value: TimeOrNow) -> SystemTime {
    match value {
        TimeOrNow::SpecificTime(time) => time,
        TimeOrNow::Now => SystemTime::now(),
    }
}

/// Convert `fuser::SetAttr` changes to VFS `SetAttr`.
pub fn convert_setattr(changes: &FuseSetAttr) -> VfsSetAttr {
    VfsSetAttr {
        size: changes.size,
        atime: changes.atime.map(time_or_now),
        mtime: changes.mtime.map(time_or_now),
        mode: changes.mode.map(|mode| mode.bits()),
        uid: changes.uid,
        gid: changes.gid,
    }
}

fn setattr_is_empty(changes: &VfsSetAttr) -> bool {
    changes.size.is_none()
        && changes.atime.is_none()
        && changes.mtime.is_none()
        && changes.mode.is_none()
        && changes.uid.is_none()
        && changes.gid.is_none()
}

impl Filesystem for FuseFilesystem {
    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let name = match name_str(name) {
            Ok(name) => name,
            Err(err) => return reply.error(err),
        };
        match self.vfs.lookup(parent.0, name) {
            Ok(attr) => reply.entry(&TTL, &to_fuse_attr(&attr), Generation(0)),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        match self.vfs.getattr(ino.0) {
            Ok(attr) => reply.attr(&TTL, &to_fuse_attr(&attr)),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn setattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        changes: FuseSetAttr,
        fh: Option<FileHandle>,
        _kill_suid_gid: bool,
        reply: ReplyAttr,
    ) {
        let mut changes = convert_setattr(&changes);
        if let (Some(fh), Some(size)) = (fh, changes.size.take()) {
            if let Err(err) = self.vfs.truncate(Target::Handle(fh.0), size) {
                return reply.error(errno(err));
            }
        }
        let result = if setattr_is_empty(&changes) {
            self.vfs.getattr(ino.0)
        } else {
            self.vfs.setattr(ino.0, changes)
        };
        match result {
            Ok(attr) => reply.attr(&TTL, &to_fuse_attr(&attr)),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn mkdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: fuser::Mode,
        _umask: fuser::Mode,
        _owner: fuser::Owner,
        _security_contexts: &[fuser::SecurityContext<'_>],
        reply: ReplyEntry,
    ) {
        let name = match name_str(name) {
            Ok(name) => name,
            Err(err) => return reply.error(err),
        };
        match self.vfs.mkdir(parent.0, name, mode.bits()) {
            Ok(attr) => reply.entry(&TTL, &to_fuse_attr(&attr), Generation(0)),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn unlink(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let name = match name_str(name) {
            Ok(name) => name,
            Err(err) => return reply.error(err),
        };
        match self.vfs.unlink(parent.0, name) {
            Ok(()) => reply.ok(),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn rmdir(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let name = match name_str(name) {
            Ok(name) => name,
            Err(err) => return reply.error(err),
        };
        match self.vfs.rmdir(parent.0, name) {
            Ok(()) => reply.ok(),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn rename(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        newparent: INodeNo,
        newname: &OsStr,
        flags: FuseRenameFlags,
        _owner: Option<fuser::Owner>,
        reply: ReplyEmpty,
    ) {
        let name = match name_str(name) {
            Ok(name) => name,
            Err(err) => return reply.error(err),
        };
        let newname = match name_str(newname) {
            Ok(name) => name,
            Err(err) => return reply.error(err),
        };
        let flags = convert_rename_flags(flags);
        match self.vfs.rename(parent.0, name, newparent.0, newname, flags) {
            Ok(()) => reply.ok(),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn open(
        &self,
        _req: &Request,
        ino: INodeNo,
        flags: FuseOpenFlags,
        _kill_suid_gid: bool,
        reply: ReplyOpen,
    ) {
        let flags = convert_open_flags(flags);
        match self.vfs.open(ino.0, flags) {
            Ok(fh) => reply.opened(FileHandle(fh), FopenFlags::empty()),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn read(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: FuseOpenFlags,
        _lock_owner: Option<fuser::LockOwner>,
        reply: ReplyData,
    ) {
        let offset = match i64::try_from(offset) {
            Ok(offset) => offset,
            Err(_) => return reply.error(Errno::EOVERFLOW),
        };
        match self.vfs.read(fh.0, offset, size) {
            Ok(data) => reply.data(&data),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn write(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        data: &[u8],
        _write_flags: fuser::WriteFlags,
        _flags: FuseOpenFlags,
        _lock_owner: Option<fuser::LockOwner>,
        reply: ReplyWrite,
    ) {
        let offset = match i64::try_from(offset) {
            Ok(offset) => offset,
            Err(_) => return reply.error(Errno::EOVERFLOW),
        };
        match self.vfs.write(fh.0, offset, data) {
            Ok(written) => reply.written(written),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn flush(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _lock_owner: fuser::LockOwner,
        reply: ReplyEmpty,
    ) {
        match self.vfs.flush(fh.0) {
            Ok(()) => reply.ok(),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn fsync(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        datasync: bool,
        reply: ReplyEmpty,
    ) {
        let result = if datasync {
            self.vfs.flush(fh.0)
        } else {
            self.vfs.fsync(fh.0)
        };
        match result {
            Ok(()) => reply.ok(),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn release(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _flags: FuseOpenFlags,
        _lock_owner: Option<fuser::LockOwner>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        match self.vfs.release(fh.0) {
            Ok(()) => reply.ok(),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn opendir(&self, _req: &Request, ino: INodeNo, _flags: FuseOpenFlags, reply: ReplyOpen) {
        match self.vfs.getattr(ino.0) {
            Ok(attr) if attr.kind == FileKind::Directory => {
                reply.opened(FileHandle(0), FopenFlags::empty());
            }
            Ok(_) => reply.error(Errno::ENOTDIR),
            Err(err) => reply.error(errno(err)),
        }
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let parent_ino = self.vfs.parent_ino(ino.0).unwrap_or(ino.0);
        let entries = match self.vfs.readdir(ino.0) {
            Ok(entries) => entries,
            Err(err) => return reply.error(errno(err)),
        };
        let mut all = Vec::with_capacity(entries.len() + 2);
        all.push((ino.0, FileType::Directory, ".".to_string()));
        all.push((parent_ino, FileType::Directory, "..".to_string()));
        for entry in entries {
            all.push((entry.ino, file_type(entry.kind), entry.name));
        }
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        for (index, (entry_ino, kind, name)) in all.into_iter().enumerate().skip(start) {
            let next_offset = (index as u64).saturating_add(1);
            if reply.add(INodeNo(entry_ino), next_offset, kind, name.as_str()) {
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _flags: FuseOpenFlags,
        reply: ReplyEmpty,
    ) {
        reply.ok();
    }

    fn fsyncdir(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _datasync: bool,
        reply: ReplyEmpty,
    ) {
        reply.ok();
    }

    fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
        let stats = self.vfs.statfs();
        reply.statfs(
            stats.blocks,
            stats.bfree,
            stats.bavail,
            stats.files,
            stats.ffree,
            stats.bsize,
            stats.namelen,
            stats.frsize,
        );
    }

    fn access(&self, _req: &Request, ino: INodeNo, mask: AccessFlags, reply: ReplyEmpty) {
        if let Err(err) = self.vfs.getattr(ino.0) {
            return reply.error(errno(err));
        }
        if self.read_only && mask.contains(AccessFlags::W_OK) {
            return reply.error(Errno::EROFS);
        }
        reply.ok();
    }

    fn create(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        mode: fuser::Mode,
        _umask: fuser::Mode,
        flags: FuseOpenFlags,
        _kill_suid_gid: bool,
        _owner: fuser::Owner,
        _security_contexts: &[fuser::SecurityContext<'_>],
        reply: ReplyCreate,
    ) {
        let name = match name_str(name) {
            Ok(name) => name,
            Err(err) => return reply.error(err),
        };
        let flags = convert_open_flags(flags);
        match self.vfs.create(parent.0, name, flags, mode.bits()) {
            Ok((attr, fh)) => reply.created(
                &TTL,
                &to_fuse_attr(&attr),
                Generation(0),
                FileHandle(fh),
                FopenFlags::empty(),
            ),
            Err(err) => reply.error(errno(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_open_flags() {
        let ro = convert_open_flags(FuseOpenFlags(libc::O_RDONLY));
        assert!(ro.read && !ro.write && !ro.append && !ro.truncate && !ro.create);

        let wo = convert_open_flags(FuseOpenFlags(libc::O_WRONLY | libc::O_APPEND));
        assert!(!wo.read && wo.write && wo.append && !wo.truncate);

        let rw = convert_open_flags(FuseOpenFlags(libc::O_RDWR | libc::O_TRUNC));
        assert!(rw.read && rw.write && rw.truncate && !rw.append);

        let create =
            convert_open_flags(FuseOpenFlags(libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL));
        assert!(create.create && create.create_new);
        let create_only = convert_open_flags(FuseOpenFlags(libc::O_WRONLY | libc::O_CREAT));
        assert!(create_only.create && !create_only.create_new);
    }

    #[test]
    fn converts_attr_and_rename_flags() {
        let attr = FileAttr {
            ino: 7,
            size: 1025,
            blocks: 3,
            atime: SystemTime::UNIX_EPOCH,
            mtime: SystemTime::UNIX_EPOCH,
            ctime: SystemTime::UNIX_EPOCH,
            crtime: SystemTime::UNIX_EPOCH,
            kind: FileKind::File,
            perm: 0o644,
            nlink: 1,
            uid: 1000,
            gid: 1000,
        };
        let fuse_attr = to_fuse_attr(&attr);
        assert_eq!(fuse_attr.ino, INodeNo(7));
        assert_eq!(fuse_attr.kind, FileType::RegularFile);
        assert_eq!(fuse_attr.blksize, 4096);
        assert_eq!(fuse_attr.size, 1025);
        assert_eq!(fuse_attr.blocks, 3);

        #[cfg(target_os = "linux")]
        {
            let converted = convert_rename_flags(FuseRenameFlags::RENAME_NOREPLACE);
            assert!(converted.noreplace);
            assert!(!converted.exchange);
            let converted = convert_rename_flags(FuseRenameFlags::RENAME_EXCHANGE);
            assert!(converted.exchange);
        }
    }

    #[test]
    fn converts_time_or_now() {
        let specific = SystemTime::UNIX_EPOCH + Duration::from_secs(42);
        assert_eq!(time_or_now(TimeOrNow::SpecificTime(specific)), specific);
        let now = time_or_now(TimeOrNow::Now);
        assert!(now >= SystemTime::UNIX_EPOCH);
    }
}
