//! Temporary-file naming and atomic replacement helpers.

use std::path::{Path, PathBuf};

use rand::rngs::OsRng;
use rand::RngCore;

use crate::encoding::hex_encode;
use crate::error::Result;

/// Generate a collision-resistant temporary path in `dir` with the given tag.
///
/// The file is not created; callers must use `create_new` when opening it.
pub fn unique_temp_path(dir: &Path, tag: &str) -> PathBuf {
    let mut suffix = [0u8; 8];
    OsRng.fill_bytes(&mut suffix);
    dir.join(format!(".{tag}-{}.tmp", hex_encode(&suffix)))
}

/// Atomically create/replace `path` with `bytes` (temp file + fsync + rename),
/// writing mode 0600 on Unix.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    crate::vault::fsutil::write_atomic(path, bytes, 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_paths_are_unique_and_in_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let a = unique_temp_path(tmp.path(), "filebox");
        let b = unique_temp_path(tmp.path(), "filebox");
        assert_eq!(a.parent(), Some(tmp.path()));
        assert_ne!(a, b);
        let name = a.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with(".filebox-"));
        assert!(name.ends_with(".tmp"));
    }

    #[test]
    fn atomic_write_creates_and_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("nested").join("data.bin");
        write_atomic(&target, b"first").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"first");
        write_atomic(&target, b"second").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        // No leftover temp files in the directory.
        let leftovers: Vec<_> = std::fs::read_dir(target.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }
}
