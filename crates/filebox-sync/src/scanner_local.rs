//! Local ciphertext tree scanner with streaming SHA-256 fingerprints.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::time::UNIX_EPOCH;

use sha2::{Digest, Sha256};

use crate::backend::EntryKind;
use crate::error::{SyncError, SyncResult};
use crate::exclude::ExcludeRules;

/// Entry found in the local ciphertext tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEntry {
    pub rel_path: String,
    pub kind: EntryKind,
    pub size: u64,
    pub mtime_ms: i64,
    /// SHA-256 hex of file content (ciphertext bytes); `None` for directories.
    pub hash: Option<String>,
}

/// Scan `root` recursively, applying exclusions and hashing files.
pub fn scan_local(root: &Path, rules: &ExcludeRules) -> SyncResult<Vec<LocalEntry>> {
    let mut entries = Vec::new();
    if !root.is_dir() {
        return Err(SyncError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("vault storage directory not found: {}", root.display()),
        )));
    }
    scan_dir(root, "", rules, &mut entries)?;
    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(entries)
}

fn scan_dir(
    root: &Path,
    prefix: &str,
    rules: &ExcludeRules,
    out: &mut Vec<LocalEntry>,
) -> SyncResult<()> {
    let dir = if prefix.is_empty() {
        root.to_path_buf()
    } else {
        root.join(prefix)
    };
    let mut children = std::fs::read_dir(&dir)?.collect::<Result<Vec<_>, _>>()?;
    children.sort_by_key(|entry| entry.file_name());
    for child in children {
        let file_name = child.file_name();
        let Some(name) = file_name.to_str() else {
            return Err(SyncError::InvalidPath(format!(
                "non-UTF8 filename under {}",
                dir.display()
            )));
        };
        let rel = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };
        let file_type = child.file_type()?;
        if file_type.is_symlink() {
            tracing::warn!(path = %rel, "skipping symlink during local sync scan");
            continue;
        }
        let metadata = child.metadata()?;
        let is_dir = metadata.is_dir();
        if rules.is_excluded(&rel, is_dir) {
            continue;
        }
        let mtime_ms = metadata_mtime_ms(&metadata);
        if is_dir {
            out.push(LocalEntry {
                rel_path: rel.clone(),
                kind: EntryKind::Dir,
                size: 0,
                mtime_ms,
                hash: None,
            });
            scan_dir(root, &rel, rules, out)?;
        } else if metadata.is_file() {
            let path = child.path();
            let hash = hash_file(&path)?;
            out.push(LocalEntry {
                rel_path: rel,
                kind: EntryKind::File,
                size: metadata.len(),
                mtime_ms,
                hash: Some(hash),
            });
        }
    }
    Ok(())
}

fn metadata_mtime_ms(metadata: &std::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// Streaming SHA-256 of a local file, lowercase hex.
pub fn hash_file(path: &Path) -> SyncResult<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_files_dirs_and_applies_excludes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("dir")).unwrap();
        std::fs::create_dir_all(root.join(".filebox")).unwrap();
        std::fs::write(root.join("dir/a.txt"), b"hello").unwrap();
        std::fs::write(root.join("dir/b.filebox-part"), b"tmp").unwrap();
        std::fs::write(root.join(".filebox/vault.json"), b"{}").unwrap();
        std::fs::write(root.join("Thumbs.db"), b"junk").unwrap();
        let entries = scan_local(root, &ExcludeRules::default()).unwrap();
        let paths: Vec<_> = entries
            .iter()
            .map(|entry| entry.rel_path.as_str())
            .collect();
        assert_eq!(paths, vec!["dir", "dir/a.txt"]);
        let file = entries
            .iter()
            .find(|entry| entry.rel_path == "dir/a.txt")
            .unwrap();
        assert_eq!(file.kind, EntryKind::File);
        assert_eq!(file.size, 5);
        assert_eq!(
            file.hash.as_deref(),
            Some("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
        );
        let dir = entries
            .iter()
            .find(|entry| entry.rel_path == "dir")
            .unwrap();
        assert_eq!(dir.kind, EntryKind::Dir);
        assert!(dir.hash.is_none());
    }

    #[test]
    fn missing_root_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(scan_local(&tmp.path().join("missing"), &ExcludeRules::default()).is_err());
    }
}
