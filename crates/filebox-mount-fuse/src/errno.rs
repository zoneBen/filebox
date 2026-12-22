//! Map platform-independent [`VfsError`] values to Linux errno codes.

use filebox_mount::VfsError;
use fuser::Errno;

/// Convert a VFS error into an errno returned to the kernel.
pub fn errno(err: VfsError) -> Errno {
    match err {
        VfsError::NotFound => Errno::ENOENT,
        VfsError::AlreadyExists => Errno::EEXIST,
        VfsError::NotADirectory => Errno::ENOTDIR,
        VfsError::IsADirectory => Errno::EISDIR,
        VfsError::DirectoryNotEmpty => Errno::ENOTEMPTY,
        VfsError::PermissionDenied => Errno::EACCES,
        VfsError::NameTooLong => Errno::ENAMETOOLONG,
        VfsError::InvalidName => Errno::EINVAL,
        VfsError::InvalidArgument(_) => Errno::EINVAL,
        VfsError::InvalidHandle => Errno::EBADF,
        VfsError::NoSpace => Errno::ENOSPC,
        VfsError::ReadOnly => Errno::EROFS,
        VfsError::FileTooLarge => Errno::EFBIG,
        VfsError::Unsupported(_) => Errno::ENOSYS,
        VfsError::Corrupt => Errno::EIO,
        VfsError::InvalidPassword => Errno::EACCES,
        VfsError::Io(err) => Errno::from(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_errors() {
        assert_eq!(errno(VfsError::NotFound), Errno::ENOENT);
        assert_eq!(errno(VfsError::AlreadyExists), Errno::EEXIST);
        assert_eq!(errno(VfsError::NotADirectory), Errno::ENOTDIR);
        assert_eq!(errno(VfsError::IsADirectory), Errno::EISDIR);
        assert_eq!(errno(VfsError::DirectoryNotEmpty), Errno::ENOTEMPTY);
        assert_eq!(errno(VfsError::PermissionDenied), Errno::EACCES);
        assert_eq!(errno(VfsError::NameTooLong), Errno::ENAMETOOLONG);
        assert_eq!(errno(VfsError::InvalidName), Errno::EINVAL);
        assert_eq!(errno(VfsError::InvalidHandle), Errno::EBADF);
        assert_eq!(errno(VfsError::NoSpace), Errno::ENOSPC);
        assert_eq!(errno(VfsError::ReadOnly), Errno::EROFS);
        assert_eq!(errno(VfsError::FileTooLarge), Errno::EFBIG);
        assert_eq!(errno(VfsError::Unsupported("x")), Errno::ENOSYS);
        assert_eq!(errno(VfsError::Corrupt), Errno::EIO);
        assert_eq!(
            errno(VfsError::Io(std::io::Error::from_raw_os_error(libc::EIO))),
            Errno::EIO
        );
    }
}
