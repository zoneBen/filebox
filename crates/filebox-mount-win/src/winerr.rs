//! Map platform-independent VFS errors to Windows NTSTATUS codes.

use filebox_mount::VfsError;
use winapi::shared::ntdef::NTSTATUS;
use winapi::shared::ntstatus::{
    STATUS_ACCESS_DENIED, STATUS_DIRECTORY_NOT_EMPTY, STATUS_DISK_FULL, STATUS_FILE_IS_A_DIRECTORY,
    STATUS_FILE_TOO_LARGE, STATUS_INVALID_HANDLE, STATUS_INVALID_PARAMETER, STATUS_IO_DEVICE_ERROR,
    STATUS_MEDIA_WRITE_PROTECTED, STATUS_NAME_TOO_LONG, STATUS_NOT_A_DIRECTORY,
    STATUS_NOT_SUPPORTED, STATUS_OBJECT_NAME_COLLISION, STATUS_OBJECT_NAME_INVALID,
    STATUS_OBJECT_NAME_NOT_FOUND,
};

/// Convert a VFS error into an NTSTATUS returned to Dokan.
pub fn ntstatus_from_vfs(err: VfsError) -> NTSTATUS {
    match err {
        VfsError::NotFound => STATUS_OBJECT_NAME_NOT_FOUND,
        VfsError::AlreadyExists => STATUS_OBJECT_NAME_COLLISION,
        VfsError::NotADirectory => STATUS_NOT_A_DIRECTORY,
        VfsError::IsADirectory => STATUS_FILE_IS_A_DIRECTORY,
        VfsError::DirectoryNotEmpty => STATUS_DIRECTORY_NOT_EMPTY,
        VfsError::PermissionDenied => STATUS_ACCESS_DENIED,
        VfsError::NameTooLong => STATUS_NAME_TOO_LONG,
        VfsError::InvalidName => STATUS_OBJECT_NAME_INVALID,
        VfsError::InvalidArgument(_) => STATUS_INVALID_PARAMETER,
        VfsError::InvalidHandle => STATUS_INVALID_HANDLE,
        VfsError::NoSpace => STATUS_DISK_FULL,
        VfsError::ReadOnly => STATUS_MEDIA_WRITE_PROTECTED,
        VfsError::FileTooLarge => STATUS_FILE_TOO_LARGE,
        VfsError::Unsupported(_) => STATUS_NOT_SUPPORTED,
        VfsError::Corrupt | VfsError::Io(_) => STATUS_IO_DEVICE_ERROR,
        VfsError::InvalidPassword => STATUS_ACCESS_DENIED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_errors() {
        assert_eq!(
            ntstatus_from_vfs(VfsError::NotFound),
            STATUS_OBJECT_NAME_NOT_FOUND
        );
        assert_eq!(
            ntstatus_from_vfs(VfsError::AlreadyExists),
            STATUS_OBJECT_NAME_COLLISION
        );
        assert_eq!(
            ntstatus_from_vfs(VfsError::NotADirectory),
            STATUS_NOT_A_DIRECTORY
        );
        assert_eq!(
            ntstatus_from_vfs(VfsError::IsADirectory),
            STATUS_FILE_IS_A_DIRECTORY
        );
        assert_eq!(
            ntstatus_from_vfs(VfsError::DirectoryNotEmpty),
            STATUS_DIRECTORY_NOT_EMPTY
        );
        assert_eq!(
            ntstatus_from_vfs(VfsError::PermissionDenied),
            STATUS_ACCESS_DENIED
        );
        assert_eq!(
            ntstatus_from_vfs(VfsError::NameTooLong),
            STATUS_NAME_TOO_LONG
        );
        assert_eq!(
            ntstatus_from_vfs(VfsError::InvalidName),
            STATUS_OBJECT_NAME_INVALID
        );
        assert_eq!(
            ntstatus_from_vfs(VfsError::ReadOnly),
            STATUS_MEDIA_WRITE_PROTECTED
        );
        assert_eq!(ntstatus_from_vfs(VfsError::NoSpace), STATUS_DISK_FULL);
        assert_eq!(ntstatus_from_vfs(VfsError::Corrupt), STATUS_IO_DEVICE_ERROR);
    }
}
