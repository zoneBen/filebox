//! Platform-independent VFS error model.

use std::io;

/// Result alias for VFS operations.
pub type Result<T> = std::result::Result<T, VfsError>;

/// Errors returned by [`crate::VfsOps`] implementations.
#[derive(Debug, thiserror::Error)]
pub enum VfsError {
    #[error("not found")]
    NotFound,
    #[error("already exists")]
    AlreadyExists,
    #[error("not a directory")]
    NotADirectory,
    #[error("is a directory")]
    IsADirectory,
    #[error("directory not empty")]
    DirectoryNotEmpty,
    #[error("permission denied")]
    PermissionDenied,
    #[error("name too long")]
    NameTooLong,
    #[error("invalid name")]
    InvalidName,
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    #[error("invalid or closed file handle")]
    InvalidHandle,
    #[error("no space left on device")]
    NoSpace,
    #[error("read-only filesystem")]
    ReadOnly,
    #[error("file too large")]
    FileTooLarge,
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    #[error("corrupt encrypted data")]
    Corrupt,
    #[error("invalid password or corrupted vault")]
    InvalidPassword,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

impl VfsError {
    /// Convert an OS I/O error, recognising disk-full and permission errors.
    pub fn from_io(err: io::Error) -> Self {
        // ENOSPC on Unix (28) and ERROR_DISK_FULL / ERROR_HANDLE_DISK_FULL on Windows (112/39).
        if matches!(err.raw_os_error(), Some(28) | Some(112) | Some(39)) {
            return Self::NoSpace;
        }
        if err.kind() == io::ErrorKind::PermissionDenied {
            return Self::PermissionDenied;
        }
        Self::Io(err)
    }
}

impl From<filebox_core::Error> for VfsError {
    fn from(err: filebox_core::Error) -> Self {
        use filebox_core::Error as CoreError;
        match err {
            CoreError::NotFound | CoreError::VaultNotFound => Self::NotFound,
            CoreError::AlreadyExists | CoreError::VaultAlreadyExists => Self::AlreadyExists,
            CoreError::NotADirectory => Self::NotADirectory,
            CoreError::IsADirectory => Self::IsADirectory,
            CoreError::DirectoryNotEmpty => Self::DirectoryNotEmpty,
            CoreError::PermissionDenied(_) => Self::PermissionDenied,
            CoreError::NameTooLong { .. } => Self::NameTooLong,
            CoreError::InvalidName(_) | CoreError::InvalidPath(_) => Self::InvalidName,
            CoreError::InvalidArgument(msg) => Self::InvalidArgument(msg),
            CoreError::FileTooLarge => Self::FileTooLarge,
            CoreError::Unsupported(msg) => Self::Unsupported(msg),
            CoreError::InvalidPasswordOrCorruptConfig => Self::InvalidPassword,
            CoreError::Crypto(_)
            | CoreError::CorruptFile(_)
            | CoreError::InvalidConfig(_)
            | CoreError::InvalidKeyFile(_)
            | CoreError::KeyFileDecryptFailed
            | CoreError::KeyFileVaultMismatch
            | CoreError::Json(_) => Self::Corrupt,
            CoreError::Io(err) => Self::from_io(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_core_errors() {
        assert!(matches!(
            VfsError::from(filebox_core::Error::NotFound),
            VfsError::NotFound
        ));
        assert!(matches!(
            VfsError::from(filebox_core::Error::NameTooLong { len: 175, max: 174 }),
            VfsError::NameTooLong
        ));
        assert!(matches!(
            VfsError::from(filebox_core::Error::CorruptFile("x")),
            VfsError::Corrupt
        ));
        assert!(matches!(
            VfsError::from(filebox_core::Error::InvalidArgument("bad")),
            VfsError::InvalidArgument("bad")
        ));
        assert!(matches!(
            VfsError::from(filebox_core::Error::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "denied"
            ))),
            VfsError::PermissionDenied
        ));
    }

    #[test]
    fn maps_disk_full() {
        let err = io::Error::from_raw_os_error(28);
        assert!(matches!(VfsError::from_io(err), VfsError::NoSpace));
        let err = io::Error::from_raw_os_error(112);
        assert!(matches!(VfsError::from_io(err), VfsError::NoSpace));
        let err = io::Error::other("other");
        assert!(matches!(VfsError::from_io(err), VfsError::Io(_)));
    }
}
