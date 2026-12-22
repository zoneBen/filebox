//! Per-directory `.filebox-dir` metadata I/O and caching.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use crate::constants::{DIR_META_FILE, KEY_LEN};
use crate::error::{Error, Result};
use crate::format::dir_meta::{generate_dir_meta, parse_dir_meta, DirMeta};

/// Path of the metadata file inside a ciphertext directory.
pub fn dir_meta_path(cipher_dir: &Path) -> PathBuf {
    cipher_dir.join(DIR_META_FILE)
}

/// Read and authenticate `.filebox-dir` directly from disk.
pub fn read_dir_meta(mac_key: &[u8; KEY_LEN], cipher_dir: &Path) -> Result<DirMeta> {
    let path = dir_meta_path(cipher_dir);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::CorruptFile("missing directory metadata"));
        }
        Err(err) => return Err(Error::Io(err)),
    };
    parse_dir_meta(mac_key, &bytes)
}

/// Create a fresh random `.filebox-dir` inside `cipher_dir`.
///
/// Fails with `AlreadyExists` if the metadata file already exists.
pub fn create_dir_meta(mac_key: &[u8; KEY_LEN], cipher_dir: &Path) -> Result<DirMeta> {
    let (bytes, meta) = generate_dir_meta(mac_key);
    let path = dir_meta_path(cipher_dir);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = match options.open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(Error::AlreadyExists)
        }
        Err(err) => return Err(Error::Io(err)),
    };
    file.write_all(&bytes)?;
    file.sync_all()?;
    Ok(meta)
}

/// Thread-safe in-memory cache of parsed directory metadata keyed by
/// ciphertext directory path.
#[derive(Debug, Default)]
pub struct DirMetaCache {
    entries: RwLock<HashMap<PathBuf, DirMeta>>,
}

impl DirMetaCache {
    /// Create an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Return cached metadata or load and validate it from disk.
    pub fn get_or_load(&self, mac_key: &[u8; KEY_LEN], cipher_dir: &Path) -> Result<DirMeta> {
        if let Some(meta) = self
            .entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(cipher_dir)
            .copied()
        {
            return Ok(meta);
        }
        let meta = read_dir_meta(mac_key, cipher_dir)?;
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cipher_dir.to_path_buf(), meta);
        Ok(meta)
    }

    /// Insert known metadata (e.g. right after creating a directory).
    pub fn insert(&self, cipher_dir: &Path, meta: DirMeta) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(cipher_dir.to_path_buf(), meta);
    }

    /// Remove a single directory entry from the cache.
    pub fn remove(&self, cipher_dir: &Path) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(cipher_dir);
    }

    /// Drop all cached entries.
    pub fn clear(&self) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::dir_meta::encode_dir_meta;

    const MAC_KEY: [u8; 32] = [0x5Au8; 32];

    #[test]
    fn create_read_and_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let meta = create_dir_meta(&MAC_KEY, tmp.path()).unwrap();
        // Second creation must fail.
        assert!(matches!(
            create_dir_meta(&MAC_KEY, tmp.path()),
            Err(Error::AlreadyExists)
        ));

        let loaded = read_dir_meta(&MAC_KEY, tmp.path()).unwrap();
        assert_eq!(loaded, meta);
        assert_eq!(fs::read(dir_meta_path(tmp.path())).unwrap().len(), 40);

        let cache = DirMetaCache::new();
        assert_eq!(cache.get_or_load(&MAC_KEY, tmp.path()).unwrap(), meta);
        // Tamper after cache insert: cached value is still returned.
        let path = dir_meta_path(tmp.path());
        fs::write(&path, [0u8; 40]).unwrap();
        assert_eq!(cache.get_or_load(&MAC_KEY, tmp.path()).unwrap(), meta);
        cache.clear();
        assert!(cache.get_or_load(&MAC_KEY, tmp.path()).is_err());

        // Wrong key fails.
        let other = tempfile::tempdir().unwrap();
        let meta2 = write_meta(&other, &MAC_KEY);
        assert!(read_dir_meta(&[0u8; 32], other.path()).is_err());
        let cache2 = DirMetaCache::new();
        assert_eq!(cache2.get_or_load(&MAC_KEY, other.path()).unwrap(), meta2);
        cache2.remove(other.path());
        assert!(cache2.get_or_load(&[0u8; 32], other.path()).is_err());
    }

    fn write_meta(dir: &tempfile::TempDir, key: &[u8; 32]) -> DirMeta {
        let dir_id = [0x11u8; 16];
        fs::write(dir_meta_path(dir.path()), encode_dir_meta(key, &dir_id)).unwrap();
        parse_dir_meta(key, &fs::read(dir_meta_path(dir.path())).unwrap()).unwrap()
    }

    #[test]
    fn missing_and_corrupt_metadata_errors() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            read_dir_meta(&MAC_KEY, tmp.path()),
            Err(Error::CorruptFile(_))
        ));
        fs::write(dir_meta_path(tmp.path()), b"short").unwrap();
        assert!(matches!(
            read_dir_meta(&MAC_KEY, tmp.path()),
            Err(Error::CorruptFile(_))
        ));
    }
}
