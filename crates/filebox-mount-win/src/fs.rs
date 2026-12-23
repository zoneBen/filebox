//! Dokan `FileSystemHandler` implementation forwarding to [`VfsOps`].

use std::sync::{mpsc::Sender, Arc, Mutex};

use dokan::{
    CreateFileInfo, DiskSpaceInfo, FileInfo, FileSystemHandler, FileTimeOperation, FillDataError,
    FillDataResult, FindData, OperationInfo, OperationResult, VolumeInfo,
};
use dokan_sys::win32::{
    FILE_CREATE, FILE_DELETE_ON_CLOSE, FILE_DIRECTORY_FILE, FILE_MAXIMUM_DISPOSITION,
    FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OVERWRITE, FILE_OVERWRITE_IF, FILE_SUPERSEDE,
};
use filebox_core::repo::PlainRelPath;
use filebox_mount::{FileAttr, FileKind, OpenFlags, RenameFlags, SetAttr, Target, Vfs, VfsOps};
use widestring::{U16CStr, U16CString};
use winapi::shared::ntstatus::{
    STATUS_ACCESS_DENIED, STATUS_DIRECTORY_NOT_EMPTY, STATUS_FILE_IS_A_DIRECTORY,
    STATUS_INVALID_DEVICE_REQUEST, STATUS_INVALID_PARAMETER, STATUS_MEDIA_WRITE_PROTECTED,
    STATUS_NOT_A_DIRECTORY,
};
use winapi::um::winnt;

use crate::path::{parse_win_path, resolve_attr, resolve_parent};
use crate::winerr::ntstatus_from_vfs;

/// Per-open-file context handed to Dokan callbacks.
pub(crate) struct FileContext {
    pub(crate) ino: u64,
    pub(crate) path: Mutex<PlainRelPath>,
    pub(crate) is_dir: bool,
    pub(crate) fh: Mutex<Option<u64>>,
    pub(crate) delete_on_close: bool,
}

/// Dokan file system handler backed by [`Vfs`].
pub(crate) struct MountHandler {
    pub(crate) vfs: Arc<Vfs>,
    pub(crate) read_only: bool,
    pub(crate) volume_name: String,
    pub(crate) serial_number: u32,
    pub(crate) setup_tx: Mutex<Option<Sender<Result<(), String>>>>,
}

impl MountHandler {
    pub(crate) fn new(
        vfs: Arc<Vfs>,
        read_only: bool,
        volume_name: String,
        serial_number: u32,
        setup_tx: Sender<Result<(), String>>,
    ) -> Self {
        Self {
            vfs,
            read_only,
            volume_name,
            serial_number,
            setup_tx: Mutex::new(Some(setup_tx)),
        }
    }

    fn ensure_writable(&self) -> OperationResult<()> {
        if self.read_only {
            Err(STATUS_MEDIA_WRITE_PROTECTED)
        } else {
            Ok(())
        }
    }

    fn fh_of(context: &FileContext) -> OperationResult<u64> {
        context
            .fh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ok_or(STATUS_INVALID_DEVICE_REQUEST)
    }

    fn file_info(&self, context: &FileContext) -> OperationResult<FileInfo> {
        let attr = self.vfs.getattr(context.ino).map_err(ntstatus_from_vfs)?;
        Ok(FileInfo {
            attributes: attributes_of(&attr, self.read_only),
            creation_time: attr.crtime,
            last_access_time: attr.atime,
            last_write_time: attr.mtime,
            file_size: attr.size,
            number_of_links: attr.nlink,
            file_index: attr.ino,
        })
    }

    fn truncate_context(&self, context: &FileContext, new_size: u64) -> OperationResult<()> {
        self.ensure_writable()?;
        let target = match context
            .fh
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            Some(fh) => Target::Handle(*fh),
            None => Target::Inode(context.ino),
        };
        self.vfs
            .truncate(target, new_size)
            .map_err(ntstatus_from_vfs)
    }

    fn remove_context_path(&self, context: &FileContext) -> OperationResult<()> {
        let path = context
            .path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (parent_ino, name) = resolve_parent(&self.vfs, &path)?;
        if context.is_dir {
            self.vfs.rmdir(parent_ino, &name)
        } else {
            self.vfs.unlink(parent_ino, &name)
        }
        .map_err(ntstatus_from_vfs)
    }
}

fn attributes_of(attr: &FileAttr, read_only_mount: bool) -> u32 {
    let mut attributes = match attr.kind {
        FileKind::Directory => winnt::FILE_ATTRIBUTE_DIRECTORY,
        FileKind::File => winnt::FILE_ATTRIBUTE_NORMAL,
    };
    if read_only_mount || attr.perm & 0o222 == 0 {
        attributes |= winnt::FILE_ATTRIBUTE_READONLY;
    }
    attributes
}

fn access_read(desired_access: u32) -> bool {
    desired_access & (winnt::GENERIC_READ | winnt::FILE_READ_DATA | winnt::GENERIC_ALL) != 0
}

fn access_write(desired_access: u32) -> bool {
    desired_access & (winnt::GENERIC_WRITE | winnt::FILE_WRITE_DATA | winnt::GENERIC_ALL) != 0
}

fn access_append(desired_access: u32) -> bool {
    desired_access & winnt::FILE_APPEND_DATA != 0
        && desired_access & (winnt::FILE_WRITE_DATA | winnt::GENERIC_WRITE | winnt::GENERIC_ALL)
            == 0
}

impl<'c, 'h: 'c> FileSystemHandler<'c, 'h> for MountHandler {
    type Context = FileContext;

    fn create_file(
        &'h self,
        file_name: &U16CStr,
        _security_context: &dokan::IO_SECURITY_CONTEXT,
        desired_access: u32,
        file_attributes: u32,
        _share_access: u32,
        create_disposition: u32,
        create_options: u32,
        _info: &mut OperationInfo<'c, 'h, Self>,
    ) -> OperationResult<CreateFileInfo<Self::Context>> {
        let path = parse_win_path(file_name)?;
        if create_disposition > FILE_MAXIMUM_DISPOSITION {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let read_data = access_read(desired_access);
        let write_data = access_write(desired_access);
        let append = access_append(desired_access);
        let can_write = write_data || append;
        let wants_dir = create_options & FILE_DIRECTORY_FILE != 0
            || file_attributes & winnt::FILE_ATTRIBUTE_DIRECTORY != 0;
        let non_dir = create_options & FILE_NON_DIRECTORY_FILE != 0;
        let delete_on_close = create_options & FILE_DELETE_ON_CLOSE != 0;

        let existing = match resolve_attr(&self.vfs, &path) {
            Ok(attr) => Some(attr),
            Err(status) if status == winapi::shared::ntstatus::STATUS_OBJECT_NAME_NOT_FOUND => None,
            Err(status) => return Err(status),
        };

        if let Some(attr) = existing {
            if create_disposition == FILE_CREATE {
                return Err(winapi::shared::ntstatus::STATUS_OBJECT_NAME_COLLISION);
            }
            if attr.kind == FileKind::Directory {
                if non_dir {
                    return Err(STATUS_FILE_IS_A_DIRECTORY);
                }
                return Ok(CreateFileInfo {
                    context: FileContext {
                        ino: attr.ino,
                        path: Mutex::new(path),
                        is_dir: true,
                        fh: Mutex::new(None),
                        delete_on_close,
                    },
                    is_dir: true,
                    new_file_created: false,
                });
            }
            if wants_dir {
                return Err(STATUS_NOT_A_DIRECTORY);
            }
            let overwrite = matches!(
                create_disposition,
                FILE_OVERWRITE | FILE_OVERWRITE_IF | FILE_SUPERSEDE
            );
            if overwrite && !write_data {
                return Err(STATUS_ACCESS_DENIED);
            }
            let fh = if read_data || can_write {
                let flags = OpenFlags {
                    read: read_data,
                    write: can_write,
                    append: append && can_write,
                    truncate: overwrite,
                    create: false,
                    create_new: false,
                };
                Some(self.vfs.open(attr.ino, flags).map_err(ntstatus_from_vfs)?)
            } else {
                None
            };
            return Ok(CreateFileInfo {
                context: FileContext {
                    ino: attr.ino,
                    path: Mutex::new(path),
                    is_dir: false,
                    fh: Mutex::new(fh),
                    delete_on_close,
                },
                is_dir: false,
                new_file_created: false,
            });
        }

        if matches!(create_disposition, FILE_OPEN | FILE_OVERWRITE) {
            return Err(winapi::shared::ntstatus::STATUS_OBJECT_NAME_NOT_FOUND);
        }

        let (parent_ino, name) = resolve_parent(&self.vfs, &path)?;
        if wants_dir {
            if non_dir {
                return Err(STATUS_INVALID_PARAMETER);
            }
            let attr = self
                .vfs
                .mkdir(parent_ino, &name, 0o755)
                .map_err(ntstatus_from_vfs)?;
            return Ok(CreateFileInfo {
                context: FileContext {
                    ino: attr.ino,
                    path: Mutex::new(path),
                    is_dir: true,
                    fh: Mutex::new(None),
                    delete_on_close,
                },
                is_dir: true,
                new_file_created: true,
            });
        }

        let flags = OpenFlags {
            read: true,
            write: true,
            append,
            truncate: false,
            create: true,
            create_new: false,
        };
        let (attr, fh) = self
            .vfs
            .create(parent_ino, &name, flags, 0o644)
            .map_err(ntstatus_from_vfs)?;
        Ok(CreateFileInfo {
            context: FileContext {
                ino: attr.ino,
                path: Mutex::new(path),
                is_dir: false,
                fh: Mutex::new(Some(fh)),
                delete_on_close,
            },
            is_dir: false,
            new_file_created: true,
        })
    }

    fn cleanup(
        &'h self,
        _file_name: &U16CStr,
        info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) {
        if info.delete_on_close() || context.delete_on_close {
            if let Err(status) = self.remove_context_path(context) {
                log::warn!("Dokan cleanup delete failed (status={status:#x})");
            }
        }
    }

    fn close_file(
        &'h self,
        _file_name: &U16CStr,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) {
        let fh = context.fh.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(fh) = fh {
            if let Err(err) = self.vfs.release(fh) {
                log::warn!("Dokan close_file release failed: {err}");
            }
        }
    }

    fn read_file(
        &'h self,
        _file_name: &U16CStr,
        offset: i64,
        buffer: &mut [u8],
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<u32> {
        if offset < 0 || buffer.is_empty() {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let fh = Self::fh_of(context)?;
        let request = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        let data = self
            .vfs
            .read(fh, offset, request)
            .map_err(ntstatus_from_vfs)?;
        let len = data.len().min(buffer.len());
        buffer[..len].copy_from_slice(&data[..len]);
        Ok(len as u32)
    }

    fn write_file(
        &'h self,
        _file_name: &U16CStr,
        offset: i64,
        buffer: &[u8],
        info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<u32> {
        self.ensure_writable()?;
        let fh = Self::fh_of(context)?;
        let write_offset = if info.write_to_eof() {
            let attr = self.vfs.getattr(context.ino).map_err(ntstatus_from_vfs)?;
            i64::try_from(attr.size).map_err(|_| STATUS_INVALID_PARAMETER)?
        } else {
            if offset < 0 {
                return Err(STATUS_INVALID_PARAMETER);
            }
            offset
        };
        self.vfs
            .write(fh, write_offset, buffer)
            .map_err(ntstatus_from_vfs)
    }

    fn flush_file_buffers(
        &'h self,
        _file_name: &U16CStr,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<()> {
        if let Some(fh) = *context.fh.lock().unwrap_or_else(|e| e.into_inner()) {
            self.vfs.flush(fh).map_err(ntstatus_from_vfs)
        } else {
            Ok(())
        }
    }

    fn get_file_information(
        &'h self,
        _file_name: &U16CStr,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<FileInfo> {
        self.file_info(context)
    }

    fn find_files(
        &'h self,
        _file_name: &U16CStr,
        mut fill_find_data: impl FnMut(&FindData) -> FillDataResult,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<()> {
        if !context.is_dir {
            return Err(STATUS_INVALID_DEVICE_REQUEST);
        }
        let entries = self.vfs.readdir(context.ino).map_err(ntstatus_from_vfs)?;
        for entry in entries {
            let attr = match self.vfs.lookup(context.ino, &entry.name) {
                Ok(attr) => attr,
                Err(err) => {
                    tracing::warn!(
                        entry = %entry.name,
                        error = %err,
                        "Dokan skipping corrupt or undecryptable entry"
                    );
                    continue;
                }
            };
            let Ok(wide_name) = U16CString::from_str(&entry.name) else {
                continue;
            };
            let find_data = FindData {
                attributes: attributes_of(&attr, self.read_only),
                creation_time: attr.crtime,
                last_access_time: attr.atime,
                last_write_time: attr.mtime,
                file_size: attr.size,
                file_name: wide_name,
            };
            match fill_find_data(&find_data) {
                Ok(()) => {}
                Err(FillDataError::BufferFull) => break,
                Err(_) => continue,
            }
        }
        Ok(())
    }

    fn set_file_attributes(
        &'h self,
        _file_name: &U16CStr,
        _file_attributes: u32,
        _info: &OperationInfo<'c, 'h, Self>,
        _context: &'c Self::Context,
    ) -> OperationResult<()> {
        self.ensure_writable()
    }

    fn set_file_time(
        &'h self,
        _file_name: &U16CStr,
        _creation_time: FileTimeOperation,
        last_access_time: FileTimeOperation,
        last_write_time: FileTimeOperation,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<()> {
        self.ensure_writable()?;
        let atime = match last_access_time {
            FileTimeOperation::SetTime(time) => Some(time),
            _ => None,
        };
        let mtime = match last_write_time {
            FileTimeOperation::SetTime(time) => Some(time),
            _ => None,
        };
        if atime.is_none() && mtime.is_none() {
            return Ok(());
        }
        self.vfs
            .setattr(
                context.ino,
                SetAttr {
                    atime,
                    mtime,
                    ..SetAttr::default()
                },
            )
            .map_err(ntstatus_from_vfs)?;
        Ok(())
    }

    fn delete_file(
        &'h self,
        _file_name: &U16CStr,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<()> {
        self.ensure_writable()?;
        if context.is_dir {
            return Err(STATUS_FILE_IS_A_DIRECTORY);
        }
        Ok(())
    }

    fn delete_directory(
        &'h self,
        _file_name: &U16CStr,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<()> {
        self.ensure_writable()?;
        if !context.is_dir {
            return Err(STATUS_NOT_A_DIRECTORY);
        }
        if context
            .path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_root()
        {
            return Err(STATUS_ACCESS_DENIED);
        }
        let entries = self.vfs.readdir(context.ino).map_err(ntstatus_from_vfs)?;
        if !entries.is_empty() {
            return Err(STATUS_DIRECTORY_NOT_EMPTY);
        }
        Ok(())
    }

    fn move_file(
        &'h self,
        file_name: &U16CStr,
        new_file_name: &U16CStr,
        replace_if_existing: bool,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<()> {
        self.ensure_writable()?;
        let from = parse_win_path(file_name)?;
        let to = parse_win_path(new_file_name)?;
        let (from_parent, from_name) = resolve_parent(&self.vfs, &from)?;
        let (to_parent, to_name) = resolve_parent(&self.vfs, &to)?;
        self.vfs
            .rename(
                from_parent,
                &from_name,
                to_parent,
                &to_name,
                RenameFlags {
                    noreplace: !replace_if_existing,
                    exchange: false,
                },
            )
            .map_err(ntstatus_from_vfs)?;
        *context.path.lock().unwrap_or_else(|e| e.into_inner()) = to;
        Ok(())
    }

    fn set_end_of_file(
        &'h self,
        _file_name: &U16CStr,
        offset: i64,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<()> {
        if context.is_dir {
            return Err(STATUS_FILE_IS_A_DIRECTORY);
        }
        let size = u64::try_from(offset).map_err(|_| STATUS_INVALID_PARAMETER)?;
        self.truncate_context(context, size)
    }

    fn set_allocation_size(
        &'h self,
        _file_name: &U16CStr,
        alloc_size: i64,
        _info: &OperationInfo<'c, 'h, Self>,
        context: &'c Self::Context,
    ) -> OperationResult<()> {
        if context.is_dir {
            return Err(STATUS_FILE_IS_A_DIRECTORY);
        }
        let allocation = u64::try_from(alloc_size).map_err(|_| STATUS_INVALID_PARAMETER)?;
        let current = self
            .vfs
            .getattr(context.ino)
            .map_err(ntstatus_from_vfs)?
            .size;
        if allocation < current {
            self.truncate_context(context, allocation)?;
        }
        Ok(())
    }

    fn get_disk_free_space(
        &'h self,
        _info: &OperationInfo<'c, 'h, Self>,
    ) -> OperationResult<DiskSpaceInfo> {
        let stats = self.vfs.statfs();
        let unit = u64::from(stats.bsize.max(1));
        Ok(DiskSpaceInfo {
            byte_count: stats.blocks.saturating_mul(unit),
            free_byte_count: stats.bfree.saturating_mul(unit),
            available_byte_count: stats.bavail.saturating_mul(unit),
        })
    }

    fn get_volume_information(
        &'h self,
        _info: &OperationInfo<'c, 'h, Self>,
    ) -> OperationResult<VolumeInfo> {
        let name = U16CString::from_str(&self.volume_name).map_err(|_| STATUS_INVALID_PARAMETER)?;
        let fs_name = U16CString::from_str("NTFS").map_err(|_| STATUS_INVALID_PARAMETER)?;
        Ok(VolumeInfo {
            name,
            serial_number: self.serial_number,
            max_component_length: 255,
            fs_flags: winnt::FILE_UNICODE_ON_DISK
                | winnt::FILE_CASE_PRESERVED_NAMES
                | winnt::FILE_CASE_SENSITIVE_SEARCH,
            fs_name,
        })
    }

    fn mounted(
        &'h self,
        _mount_point: &U16CStr,
        _info: &OperationInfo<'c, 'h, Self>,
    ) -> OperationResult<()> {
        if let Some(tx) = self
            .setup_tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = tx.send(Ok(()));
        }
        Ok(())
    }

    fn unmounted(&'h self, _info: &OperationInfo<'c, 'h, Self>) -> OperationResult<()> {
        Ok(())
    }
}
