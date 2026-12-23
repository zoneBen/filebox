#![allow(dead_code)]

use std::path::{Path, PathBuf};

use filebox_core::crypto::kdf::KdfParams;
use filebox_core::repo::{PlainRelPath, VaultRepo};
use filebox_core::vault::{CreateOptions, VaultManager};
use tempfile::TempDir;

/// Cheap KDF parameters for tests (never use these in production).
pub fn fast_options() -> CreateOptions {
    CreateOptions {
        kdf: Some(KdfParams::from_salt(64, 1, 1, [0xABu8; 16])),
        chunk_size: 4096,
    }
}

/// Parse a plaintext relative path shorthand.
pub fn p(path: &str) -> PlainRelPath {
    PlainRelPath::parse(path).expect("valid test path")
}

/// A temporary vault with a cheap KDF and an unlocked repository handle.
pub struct TestVault {
    _tmp: TempDir,
    pub root: PathBuf,
    pub repo: VaultRepo,
}

impl TestVault {
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("vault");
        let session = VaultManager::create(&root, "test-password", fast_options())
            .expect("create test vault");
        Self {
            _tmp: tmp,
            repo: VaultRepo::new(session),
            root,
        }
    }

    pub fn path(&self, path: &str) -> PlainRelPath {
        p(path)
    }
}

/// Recursively collect raw on-disk entries beneath `dir`, skipping the vault
/// bookkeeping directory `.filebox`.
pub fn raw_entries(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect_raw(dir, &mut out, true);
    out
}

fn collect_raw(dir: &Path, out: &mut Vec<PathBuf>, is_root: bool) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let name = entry.file_name();
        if is_root && name == ".filebox" {
            continue;
        }
        let path = entry.path();
        out.push(path.clone());
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            collect_raw(&path, out, false);
        }
    }
}

/// Find the single ciphertext file (magic `FBX1`) under the vault root.
pub fn find_cipher_file(root: &Path) -> PathBuf {
    let mut found = Vec::new();
    for path in raw_entries(root) {
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_file() && meta.len() >= 4 {
            let bytes = std::fs::read(&path).unwrap_or_default();
            if bytes.starts_with(b"FBX1") || bytes.starts_with(b"FBX2") {
                found.push(path);
            }
        }
    }
    assert_eq!(found.len(), 1, "expected exactly one ciphertext file");
    found.remove(0)
}

/// Find all ciphertext files (magic `FBX1`) under the vault root.
pub fn find_cipher_files(root: &Path) -> Vec<PathBuf> {
    raw_entries(root)
        .into_iter()
        .filter(|path| {
            std::fs::metadata(path)
                .map(|m| m.is_file() && m.len() >= 4)
                .unwrap_or(false)
                && std::fs::read(path)
                    .map(|b| b.starts_with(b"FBX1") || b.starts_with(b"FBX2"))
                    .unwrap_or(false)
        })
        .collect()
}
