//! Randomized convergence, retry and malicious-path regression tests.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use filebox_sync::{
    Capabilities, EngineConfig, EntryKind, ExcludeRules, MemoryBackend, RemoteBackend, RemoteEntry,
    SyncEngine, SyncError, SyncResult, SyncStore, REMOTE_INDEX_PATH,
};
use tempfile::TempDir;

fn engine(root: &Path, backend: Arc<dyn RemoteBackend>, store: Arc<SyncStore>) -> SyncEngine {
    SyncEngine::new(
        EngineConfig {
            vault_id: "vault-stability".to_string(),
            vault_root: root.to_path_buf(),
            target_id: "target-stability".to_string(),
            target_name: "Stability NAS".to_string(),
            remote_root: "/backup".to_string(),
            exclude: ExcludeRules::new(vec![]),
            direction: filebox_sync::SyncDirection::Bidirectional,
            delete_remote_missing_local: false,
            delete_local_missing_remote: false,
            retries: 2,
            retry_base_delay: Duration::from_millis(1),
            daily_upload_limit_bytes: 0,
        },
        backend,
        store,
    )
}

fn local_files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(root) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let path = entry.path();
            if path.is_dir() {
                walk(&path, &rel, out);
            } else if !rel.contains(".filebox") && !rel.ends_with(".filebox-tmp") {
                out.insert(rel, std::fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, "", &mut out);
    out
}

fn write_local(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn randomized_non_conflicting_operations_converge() {
    let tmp: TempDir = tempfile::tempdir().unwrap();
    let root = tmp.path().join("vault");
    std::fs::create_dir_all(&root).unwrap();
    let backend = Arc::new(MemoryBackend::new("t1", "NAS"));
    let store = Arc::new(SyncStore::open_in_memory().unwrap());

    // Deterministic LCG so failures are reproducible.
    let mut seed = 0x1234_5678_9abc_def0u64;
    let mut next = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };

    for round in 0..30u32 {
        for index in 0..3 {
            let rel = format!("dir{}/file{}.bin", index, next() % 4);
            match next() % 4 {
                0 | 1 => {
                    // Local create/modify/delete.
                    if next() % 3 == 0 && root.join(&rel).exists() {
                        std::fs::remove_file(root.join(&rel)).unwrap();
                    } else {
                        let payload = format!("local-{round}-{index}-{}", next() % 1000);
                        write_local(&root, &rel, payload.as_bytes());
                    }
                }
                2 => {
                    // Remote create/modify.
                    let payload = format!("remote-{round}-{index}-{}", next() % 1000);
                    backend.put_file(&rel, payload.as_bytes());
                }
                _ => {
                    // Remote delete.
                    backend.remove(&rel);
                }
            }
        }
        // Only one side changed per path in this round because the next
        // operation picks an independent path from the previous one; force a
        // sync after each single mutation batch to avoid accidental conflicts.
        let engine = engine(&root, backend.clone(), store.clone());
        let summary = engine.run_once(None).await.unwrap();
        assert_eq!(summary.errors, 0, "round {round} had sync errors");

        let local = local_files(&root);
        let remote: BTreeMap<String, Vec<u8>> = backend
            .files()
            .into_iter()
            .filter(|(path, _)| path != REMOTE_INDEX_PATH && !path.ends_with(".filebox-tmp"))
            .collect();
        assert_eq!(local, remote, "round {round} diverged");
    }
    // Final no-op check.
    let engine = engine(&root, backend.clone(), store.clone());
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.uploaded + summary.downloaded + summary.deleted, 0);
    assert_eq!(summary.errors, 0);
}

struct FlakyBackend {
    inner: Arc<MemoryBackend>,
    uploads_until_failure: AtomicUsize,
}

#[async_trait]
impl RemoteBackend for FlakyBackend {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }
    async fn list_all(&self, root: &str) -> SyncResult<Vec<RemoteEntry>> {
        self.inner.list_all(root).await
    }
    async fn stat(&self, path: &str) -> SyncResult<Option<RemoteEntry>> {
        self.inner.stat(path).await
    }
    async fn download(&self, path: &str, dest: &Path) -> SyncResult<()> {
        self.inner.download(path, dest).await
    }
    async fn upload(&self, path: &str, src: &Path, size: u64) -> SyncResult<RemoteEntry> {
        let remaining = self.uploads_until_failure.load(Ordering::SeqCst);
        if remaining > 0 {
            self.uploads_until_failure.fetch_sub(1, Ordering::SeqCst);
            return Err(SyncError::Retryable("injected transient failure".into()));
        }
        self.inner.upload(path, src, size).await
    }
    async fn mkdir(&self, path: &str) -> SyncResult<()> {
        self.inner.mkdir(path).await
    }
    async fn delete(&self, path: &str, is_dir: bool) -> SyncResult<()> {
        self.inner.delete(path, is_dir).await
    }
    async fn r#move(&self, from: &str, to: &str, overwrite: bool) -> SyncResult<()> {
        self.inner.r#move(from, to, overwrite).await
    }
    async fn ping(&self) -> SyncResult<()> {
        self.inner.ping().await
    }
}

#[tokio::test]
async fn transient_upload_failures_are_retried_to_convergence() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("vault");
    std::fs::create_dir_all(&root).unwrap();
    write_local(&root, "a.bin", b"retry me");
    let inner = Arc::new(MemoryBackend::new("t1", "NAS"));
    let flaky = Arc::new(FlakyBackend {
        inner: inner.clone(),
        uploads_until_failure: AtomicUsize::new(1),
    });
    let store = Arc::new(SyncStore::open_in_memory().unwrap());
    let summary = engine(&root, flaky.clone(), store.clone())
        .run_once(None)
        .await
        .unwrap();
    assert_eq!(summary.uploaded, 1);
    assert_eq!(summary.errors, 0);
    assert_eq!(inner.get_file("a.bin").as_deref(), Some(&b"retry me"[..]));
}

#[tokio::test]
async fn malicious_remote_paths_are_ignored_without_touching_outside_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("vault");
    std::fs::create_dir_all(&root).unwrap();
    let backend = Arc::new(MemoryBackend::new("t1", "NAS"));
    backend.put_file("../escape.txt", b"evil");
    backend.put_file("dir/../../escape2.txt", b"evil2");
    backend.put_file("safe.txt", b"safe");
    let store = Arc::new(SyncStore::open_in_memory().unwrap());
    let summary = engine(&root, backend.clone(), store)
        .run_once(None)
        .await
        .unwrap();
    assert_eq!(summary.errors, 0);
    assert_eq!(summary.downloaded, 1);
    assert!(!tmp.path().join("escape.txt").exists());
    assert!(!tmp.path().join("escape2.txt").exists());
    assert_eq!(std::fs::read(root.join("safe.txt")).unwrap(), b"safe");
    assert!(backend.contains("../escape.txt"));
    assert!(backend.contains("dir/../../escape2.txt"));
}

#[tokio::test]
async fn entry_kind_type_conflict_is_reported_not_overwritten() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("vault");
    std::fs::create_dir_all(root.join("node")).unwrap();
    let backend = Arc::new(MemoryBackend::new("t1", "NAS"));
    backend.put_file("node", b"remote file where local dir exists");
    let store = Arc::new(SyncStore::open_in_memory().unwrap());
    let summary = engine(&root, backend.clone(), store)
        .run_once(None)
        .await
        .unwrap();
    assert_eq!(summary.errors, 1);
    assert!(root.join("node").is_dir());
    assert_eq!(
        backend.get_file("node").unwrap(),
        b"remote file where local dir exists"
    );
    let _ = EntryKind::File;
}
