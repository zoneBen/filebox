//! Best-effort remote sync index stored next to the ciphertext tree.
//!
//! The local SQLite state database remains per-device and is never uploaded.
//! Instead, a small JSON manifest at the remote sync root lists the remote
//! ciphertext entries created/deleted by FileBox clients. One-way sync
//! directions can read this single file to plan downloads/uploads without a
//! recursive remote listing; if it is missing, corrupt or stale the engine
//! falls back to `RemoteBackend::list_all`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::backend::{RemoteBackend, RemoteEntry};
use crate::error::{SyncError, SyncResult};
use crate::transfer::temp_file_path;

/// Reserved file name at the remote sync root (excluded from sync).
pub const REMOTE_INDEX_PATH: &str = ".filebox-index.json";

const INDEX_VERSION: u32 = 1;
const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
struct RemoteIndexFile {
    version: u32,
    #[serde(default)]
    entries: Vec<RemoteEntry>,
}

/// Whether `path` is the reserved remote index file.
pub fn is_remote_index_path(path: &str) -> bool {
    path.trim_matches('/') == REMOTE_INDEX_PATH
}

/// Download and parse the remote index. Returns `None` on any error (missing,
/// corrupt, unsupported version, oversized) so callers fall back to listing.
pub async fn load(backend: &dyn RemoteBackend) -> Option<Vec<RemoteEntry>> {
    let temp = temp_file_path(&std::env::temp_dir(), "remoteidx");
    let result = load_from(backend, &temp).await;
    let _ = tokio::fs::remove_file(&temp).await;
    match result {
        Ok(entries) => Some(entries),
        Err(err) => {
            tracing::debug!(error = %err, "remote sync index unavailable; falling back to listing");
            None
        }
    }
}

async fn load_from(backend: &dyn RemoteBackend, temp: &Path) -> SyncResult<Vec<RemoteEntry>> {
    backend.download(REMOTE_INDEX_PATH, temp).await?;
    let metadata = tokio::fs::metadata(temp).await?;
    if metadata.len() > MAX_INDEX_BYTES {
        return Err(SyncError::Config(format!(
            "remote sync index is too large ({} bytes)",
            metadata.len()
        )));
    }
    let bytes = tokio::fs::read(temp).await?;
    let index: RemoteIndexFile = serde_json::from_slice(&bytes)?;
    if index.version != INDEX_VERSION {
        return Err(SyncError::Config(format!(
            "unsupported remote sync index version {}",
            index.version
        )));
    }
    Ok(index.entries)
}

/// Upload a new remote index snapshot (atomic where the backend supports it).
pub async fn store(backend: &dyn RemoteBackend, entries: Vec<RemoteEntry>) -> SyncResult<()> {
    let mut entries: Vec<RemoteEntry> = entries
        .into_iter()
        .filter(|entry| !is_remote_index_path(&entry.path))
        .collect();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries.dedup_by(|a, b| a.path == b.path);
    let index = RemoteIndexFile {
        version: INDEX_VERSION,
        entries,
    };
    let bytes = serde_json::to_vec(&index)?;
    let temp = temp_file_path(&std::env::temp_dir(), "remoteidx");
    tokio::fs::write(&temp, &bytes).await?;
    let size = bytes.len() as u64;
    let result = backend.upload(REMOTE_INDEX_PATH, &temp, size).await;
    let _ = tokio::fs::remove_file(&temp).await;
    result.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::EntryKind;
    use crate::MemoryBackend;

    fn entry(path: &str) -> RemoteEntry {
        RemoteEntry {
            path: path.into(),
            kind: EntryKind::File,
            size: 3,
            mtime_ms: Some(100),
            etag: Some("e1".into()),
            hash: None,
        }
    }

    #[tokio::test]
    async fn remote_index_roundtrip_and_corrupt_fallback() {
        let backend = MemoryBackend::new("t1", "NAS");
        store(
            &backend,
            vec![entry("b.txt"), entry("a.txt"), entry(REMOTE_INDEX_PATH)],
        )
        .await
        .unwrap();
        let loaded = load(&backend).await.unwrap();
        assert_eq!(
            loaded.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(),
            vec!["a.txt", "b.txt"]
        );

        backend.put_file(REMOTE_INDEX_PATH, b"{not json");
        assert!(load(&backend).await.is_none());
    }
}
