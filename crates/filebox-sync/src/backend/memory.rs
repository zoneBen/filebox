//! In-memory remote backend for tests and local simulations.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use sha2::{Digest, Sha256};

use super::{Capabilities, EntryKind, RemoteBackend, RemoteEntry};
use crate::error::{SyncError, SyncResult};

#[derive(Debug, Clone)]
enum MemNode {
    Dir,
    File { bytes: Vec<u8>, mtime_ms: i64 },
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn file_hash(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn parents(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = path;
    while let Some((parent, _)) = current.rsplit_once('/') {
        if parent.is_empty() {
            break;
        }
        out.push(parent.to_string());
        current = parent;
    }
    out
}

/// Mutable in-memory tree shared by the backend handle and test helpers.
pub struct MemoryBackend {
    id: String,
    name: String,
    tree: Mutex<BTreeMap<String, MemNode>>,
}

impl MemoryBackend {
    /// Create an empty memory backend.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            tree: Mutex::new(BTreeMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, MemNode>> {
        self.tree.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn entry_from_node(path: String, node: &MemNode) -> RemoteEntry {
        match node {
            MemNode::Dir => RemoteEntry {
                path,
                kind: EntryKind::Dir,
                size: 0,
                mtime_ms: None,
                etag: None,
                hash: None,
            },
            MemNode::File { bytes, mtime_ms } => {
                let hash = file_hash(bytes);
                RemoteEntry {
                    path,
                    kind: EntryKind::File,
                    size: bytes.len() as u64,
                    mtime_ms: Some(*mtime_ms),
                    etag: Some(hash.clone()),
                    hash: Some(hash),
                }
            }
        }
    }

    /// Test helper: insert/replace a file directly on the remote.
    pub fn put_file(&self, path: &str, bytes: &[u8]) {
        self.put_file_with_mtime(path, bytes, now_ms());
    }

    /// Test helper: insert/replace a file with an explicit mtime (ms epoch).
    pub fn put_file_with_mtime(&self, path: &str, bytes: &[u8], mtime_ms: i64) {
        let path = path.trim_matches('/').to_string();
        let mut tree = self.lock();
        for parent in parents(&path) {
            tree.entry(parent).or_insert(MemNode::Dir);
        }
        tree.insert(
            path,
            MemNode::File {
                bytes: bytes.to_vec(),
                mtime_ms,
            },
        );
    }

    /// Test helper: remove a file or directory tree on the remote.
    pub fn remove(&self, path: &str) {
        let path = path.trim_matches('/');
        let mut tree = self.lock();
        tree.remove(path);
        let prefix = format!("{path}/");
        tree.retain(|key, _| !key.starts_with(&prefix));
    }

    /// Test helper: whether a path exists.
    pub fn contains(&self, path: &str) -> bool {
        self.lock().contains_key(path.trim_matches('/'))
    }

    /// Test helper: fetch file bytes.
    pub fn get_file(&self, path: &str) -> Option<Vec<u8>> {
        match self.lock().get(path.trim_matches('/')) {
            Some(MemNode::File { bytes, .. }) => Some(bytes.clone()),
            _ => None,
        }
    }

    /// Test helper: all files (path -> bytes).
    pub fn files(&self) -> BTreeMap<String, Vec<u8>> {
        let tree = self.lock();
        tree.iter()
            .filter_map(|(path, node)| match node {
                MemNode::File { bytes, .. } => Some((path.clone(), bytes.clone())),
                MemNode::Dir => None,
            })
            .collect()
    }

    /// Test helper: all directory paths.
    pub fn dirs(&self) -> Vec<String> {
        let tree = self.lock();
        tree.iter()
            .filter_map(|(path, node)| match node {
                MemNode::Dir => Some(path.clone()),
                MemNode::File { .. } => None,
            })
            .collect()
    }
}

#[async_trait]
impl RemoteBackend for MemoryBackend {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            move_supported: true,
            etag: true,
            hash: true,
            conditional_requests: false,
        }
    }

    async fn list_all(&self, root: &str) -> SyncResult<Vec<RemoteEntry>> {
        let root = root.trim_matches('/');
        let tree = self.lock();
        let prefix = if root.is_empty() {
            String::new()
        } else {
            format!("{root}/")
        };
        let mut out = Vec::new();
        for (path, node) in tree.iter() {
            if prefix.is_empty() {
                out.push(Self::entry_from_node(path.clone(), node));
            } else if let Some(rel) = path.strip_prefix(&prefix) {
                out.push(Self::entry_from_node(rel.to_string(), node));
            }
        }
        Ok(out)
    }

    async fn stat(&self, path: &str) -> SyncResult<Option<RemoteEntry>> {
        let path = path.trim_matches('/');
        let tree = self.lock();
        if path.is_empty() {
            return Ok(Some(RemoteEntry {
                path: String::new(),
                kind: EntryKind::Dir,
                size: 0,
                mtime_ms: None,
                etag: None,
                hash: None,
            }));
        }
        Ok(tree
            .get(path)
            .map(|node| Self::entry_from_node(path.to_string(), node)))
    }

    async fn download(&self, path: &str, dest: &Path) -> SyncResult<()> {
        let bytes = match self.lock().get(path.trim_matches('/')) {
            Some(MemNode::File { bytes, .. }) => bytes.clone(),
            Some(MemNode::Dir) => {
                return Err(SyncError::Protocol(format!("{path} is a directory")))
            }
            None => return Err(SyncError::NotFound(path.to_string())),
        };
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(dest, bytes).await?;
        Ok(())
    }

    async fn upload(&self, path: &str, src: &Path, size: u64) -> SyncResult<RemoteEntry> {
        let bytes = tokio::fs::read(src).await?;
        if bytes.len() as u64 != size {
            return Err(SyncError::Retryable(format!(
                "upload size mismatch: expected {size}, read {}",
                bytes.len()
            )));
        }
        let path = path.trim_matches('/').to_string();
        if path.is_empty() {
            return Err(SyncError::InvalidPath("empty upload path".to_string()));
        }
        let mut tree = self.lock();
        for parent in parents(&path) {
            tree.entry(parent).or_insert(MemNode::Dir);
        }
        let node = MemNode::File {
            bytes,
            mtime_ms: now_ms(),
        };
        tree.insert(path.clone(), node.clone());
        Ok(Self::entry_from_node(path, &node))
    }

    async fn mkdir(&self, path: &str) -> SyncResult<()> {
        let path = path.trim_matches('/');
        if path.is_empty() {
            return Ok(());
        }
        let mut tree = self.lock();
        for parent in parents(path) {
            tree.entry(parent).or_insert(MemNode::Dir);
        }
        match tree.get(path) {
            Some(MemNode::Dir) => {}
            Some(MemNode::File { .. }) => {
                return Err(SyncError::Conflict(format!(
                    "remote file exists at directory path {path}"
                )))
            }
            None => {
                tree.insert(path.to_string(), MemNode::Dir);
            }
        }
        Ok(())
    }

    async fn delete(&self, path: &str, is_dir: bool) -> SyncResult<()> {
        let path = path.trim_matches('/');
        if path.is_empty() {
            return Err(SyncError::InvalidPath(
                "cannot delete remote root".to_string(),
            ));
        }
        let mut tree = self.lock();
        match tree.get(path) {
            None => Ok(()),
            Some(MemNode::File { .. }) if is_dir => Err(SyncError::Conflict(format!(
                "{path} is a file, not a directory"
            ))),
            Some(MemNode::File { .. }) => {
                tree.remove(path);
                Ok(())
            }
            Some(MemNode::Dir) if !is_dir => Err(SyncError::Conflict(format!(
                "{path} is a directory, not a file"
            ))),
            Some(MemNode::Dir) => {
                let prefix = format!("{path}/");
                tree.retain(|key, _| key != path && !key.starts_with(&prefix));
                Ok(())
            }
        }
    }

    async fn r#move(&self, from: &str, to: &str, overwrite: bool) -> SyncResult<()> {
        let from = from.trim_matches('/');
        let to = to.trim_matches('/');
        if from == to {
            return Ok(());
        }
        if from.is_empty() || to.is_empty() {
            return Err(SyncError::InvalidPath(
                "cannot move remote root".to_string(),
            ));
        }
        let mut tree = self.lock();
        let Some(node) = tree.get(from).cloned() else {
            return Err(SyncError::NotFound(from.to_string()));
        };
        if tree.contains_key(to) {
            if !overwrite {
                return Err(SyncError::Conflict(format!("destination exists: {to}")));
            }
            let prefix = format!("{to}/");
            tree.retain(|key, _| key != to && !key.starts_with(&prefix));
        }
        for parent in parents(to) {
            tree.entry(parent).or_insert(MemNode::Dir);
        }
        // Move subtree entries if this is a directory.
        let prefix = format!("{from}/");
        let descendants: Vec<(String, MemNode)> = tree
            .iter()
            .filter(|(key, _)| key.starts_with(&prefix))
            .map(|(key, node)| (key.clone(), node.clone()))
            .collect();
        tree.remove(from);
        tree.retain(|key, _| !key.starts_with(&prefix));
        tree.insert(to.to_string(), node);
        for (old_path, child) in descendants {
            if let Some(rel) = old_path.strip_prefix(&prefix) {
                tree.insert(format!("{to}/{rel}"), child);
            }
        }
        Ok(())
    }

    async fn ping(&self) -> SyncResult<()> {
        Ok(())
    }
}
