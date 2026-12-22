//! Atomic file helpers for vault configuration and metadata.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use rand::rngs::OsRng;
use rand::RngCore;

use crate::error::{Error, Result};

/// Create a new file (failing if it exists) with optional Unix mode.
pub(crate) fn create_new_file(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;

    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

/// Atomically write/replace `path` with `bytes`, using a temp file in the same
/// directory, fsync, then rename. On Unix, the resulting file has `mode`.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    #[cfg(not(unix))]
    let _ = mode;
    fs::create_dir_all(parent)?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(Error::InvalidArgument("invalid target file path"))?;

    // Pick an unused temp name in the destination directory.
    let mut temp_path: Option<PathBuf> = None;
    for _ in 0..16 {
        let mut suffix = [0u8; 8];
        OsRng.fill_bytes(&mut suffix);
        let candidate = parent.join(format!(
            ".{file_name}.tmp-{}",
            crate::encoding::hex_encode(&suffix)
        ));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(mode);
        }
        match opts.open(&candidate) {
            Ok(mut file) => {
                let write_result = file.write_all(bytes).and_then(|_| file.sync_all());
                drop(file);
                if let Err(err) = write_result {
                    let _ = fs::remove_file(&candidate);
                    return Err(Error::Io(err));
                }
                temp_path = Some(candidate);
                break;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(Error::Io(err)),
        }
    }
    let temp_path = temp_path.ok_or(Error::Io(std::io::Error::other(
        "failed to allocate temp file",
    )))?;

    if let Err(err) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(Error::Io(err));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// Remove a file if it exists, ignoring `NotFound`.
pub(crate) fn remove_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(Error::Io(err)),
    }
}
