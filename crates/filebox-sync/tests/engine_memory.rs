use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use filebox_sync::{
    Capabilities, EngineConfig, EngineEvent, ExcludeRules, MemoryBackend, RemoteBackend,
    RemoteEntry, SyncDirection, SyncEngine, SyncObserver, SyncResult, SyncStore, REMOTE_INDEX_PATH,
};
use tempfile::TempDir;

/// Wraps MemoryBackend while hiding content hashes, matching WebDAV/FTP/SFTP
/// backends which only expose path/size/etag/mtime.
struct NoHashBackend {
    inner: Arc<MemoryBackend>,
    uploads: AtomicUsize,
    list_calls: AtomicUsize,
}

impl NoHashBackend {
    fn new(inner: Arc<MemoryBackend>) -> Self {
        Self {
            inner,
            uploads: AtomicUsize::new(0),
            list_calls: AtomicUsize::new(0),
        }
    }

    fn uploads(&self) -> usize {
        self.uploads.load(Ordering::SeqCst)
    }

    fn list_calls(&self) -> usize {
        self.list_calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl RemoteBackend for NoHashBackend {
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
        self.list_calls.fetch_add(1, Ordering::SeqCst);
        let mut entries = self.inner.list_all(root).await?;
        for entry in &mut entries {
            entry.hash = None;
        }
        Ok(entries)
    }

    async fn stat(&self, path: &str) -> SyncResult<Option<RemoteEntry>> {
        let mut entry = self.inner.stat(path).await?;
        if let Some(entry) = entry.as_mut() {
            entry.hash = None;
        }
        Ok(entry)
    }

    async fn download(&self, path: &str, dest: &Path) -> SyncResult<()> {
        self.inner.download(path, dest).await
    }

    async fn upload(&self, path: &str, src: &Path, size: u64) -> SyncResult<RemoteEntry> {
        let mut entry = self.inner.upload(path, src, size).await?;
        if path != REMOTE_INDEX_PATH {
            self.uploads.fetch_add(1, Ordering::SeqCst);
        }
        entry.hash = None;
        Ok(entry)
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

struct RecordingObserver {
    events: Mutex<Vec<EngineEvent>>,
}

impl RecordingObserver {
    fn new() -> Self {
        Self {
            events: Mutex::new(Vec::new()),
        }
    }
    fn events(&self) -> Vec<EngineEvent> {
        self.events.lock().unwrap().clone()
    }
}

impl SyncObserver for RecordingObserver {
    fn on_event(&self, event: &EngineEvent) {
        self.events.lock().unwrap().push(event.clone());
    }
}

struct Harness {
    _tmp: TempDir,
    root: std::path::PathBuf,
    backend: Arc<MemoryBackend>,
    store: Arc<SyncStore>,
    db_path: std::path::PathBuf,
}

impl Harness {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("vault");
        std::fs::create_dir_all(&root).unwrap();
        let backend = Arc::new(MemoryBackend::new("target-1", "Test NAS"));
        let db_path = tmp.path().join("state").join("target-1.db");
        let store = Arc::new(SyncStore::open(&db_path).unwrap());
        Self {
            _tmp: tmp,
            root,
            backend,
            store,
            db_path,
        }
    }

    fn engine(&self) -> SyncEngine {
        self.engine_with_limit(0)
    }

    fn engine_with_limit(&self, daily_upload_limit_bytes: u64) -> SyncEngine {
        SyncEngine::new(
            EngineConfig {
                vault_id: "vault-1".to_string(),
                vault_root: self.root.clone(),
                target_id: "target-1".to_string(),
                target_name: "Test NAS".to_string(),
                remote_root: "/backup".to_string(),
                exclude: ExcludeRules::new(vec![]),
                direction: filebox_sync::SyncDirection::Bidirectional,
                delete_remote_missing_local: false,
                delete_local_missing_remote: false,
                retries: 2,
                retry_base_delay: Duration::from_millis(1),
                daily_upload_limit_bytes,
            },
            self.backend.clone(),
            self.store.clone(),
        )
    }

    fn write(&self, rel: &str, content: &[u8]) {
        let path = self.root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    fn read(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.root.join(rel)).unwrap()
    }

    fn exists(&self, rel: &str) -> bool {
        self.root.join(rel).exists()
    }
}

#[tokio::test]
async fn initial_sync_uploads_and_downloads_ciphertext_and_excludes_internal_files() {
    let h = Harness::new();
    h.write("a.txt", b"local a");
    h.write("dir/b.txt", b"local b");
    h.write("dir/.filebox-dir", b"dir-meta");
    h.write(".filebox/vault.json", b"{}");
    h.write("Thumbs.db", b"junk");
    h.write("dir/x.filebox-part", b"tmp");
    h.backend.put_file("remote.txt", b"remote file");
    h.backend.put_file("rdir/c.txt", b"remote c");

    let observer = RecordingObserver::new();
    let engine = h.engine();
    let summary = engine.run_once(Some(&observer)).await.unwrap();
    assert_eq!(summary.scanned_local, 4);
    assert_eq!(summary.scanned_remote, 3);
    assert_eq!(summary.uploaded, 3);
    assert_eq!(summary.downloaded, 2);
    assert_eq!(summary.errors, 0);
    assert_eq!(summary.conflicts, 0);

    assert_eq!(h.backend.get_file("a.txt").unwrap(), b"local a");
    assert_eq!(h.backend.get_file("dir/b.txt").unwrap(), b"local b");
    assert_eq!(h.backend.get_file("dir/.filebox-dir").unwrap(), b"dir-meta");
    assert!(!h.backend.contains(".filebox"));
    assert!(!h.backend.contains("Thumbs.db"));
    assert!(!h.backend.contains("dir/x.filebox-part"));
    assert_eq!(h.read("remote.txt"), b"remote file");
    assert_eq!(h.read("rdir/c.txt"), b"remote c");
    assert!(h.exists(".filebox"));
    assert!(h.root.join(".filebox/vault.json").exists());

    // Second run with no changes must be a no-op.
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.uploaded, 0);
    assert_eq!(summary.downloaded, 0);
    assert_eq!(summary.deleted, 0);
    assert_eq!(summary.conflicts, 0);
    assert_eq!(summary.errors, 0);
    assert!(h
        .store
        .load_base()
        .unwrap()
        .contains_key("dir/.filebox-dir"));
    assert!(h.store.get_meta("last_sync_at").unwrap().is_some());

    let phases: Vec<String> = observer
        .events()
        .into_iter()
        .filter_map(|event| match event {
            EngineEvent::Phase { phase, .. } => Some(phase),
            _ => None,
        })
        .collect();
    assert!(phases.first().unwrap().starts_with("scanning"));
    assert!(phases.contains(&"planning".to_string()));
    assert!(phases.contains(&"executing".to_string()));
}

#[tokio::test]
async fn modifications_and_deletions_sync_in_both_directions() {
    let h = Harness::new();
    h.write("local.txt", b"v1");
    h.backend.put_file("remote.txt", b"r1");
    let engine = h.engine();
    engine.run_once(None).await.unwrap();

    // Local edit uploads.
    h.write("local.txt", b"v2-local");
    // Remote edit downloads.
    h.backend.put_file("remote.txt", b"r2-remote");
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.uploaded, 1);
    assert_eq!(summary.downloaded, 1);
    assert_eq!(summary.errors, 0);
    assert_eq!(h.backend.get_file("local.txt").unwrap(), b"v2-local");
    assert_eq!(h.read("remote.txt"), b"r2-remote");

    // Remote deletion propagates locally for unchanged local copy.
    h.backend.remove("local.txt");
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.deleted, 1);
    assert!(!h.exists("local.txt"));
    assert!(!h.backend.contains("local.txt"));

    // Local deletion propagates remotely.
    std::fs::remove_file(h.root.join("remote.txt")).unwrap();
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.deleted, 1);
    assert!(!h.backend.contains("remote.txt"));
    assert!(!h.store.load_base().unwrap().contains_key("remote.txt"));
}

#[tokio::test]
async fn conflicts_keep_both_versions_locally_and_remotely() {
    let h = Harness::new();
    h.write("doc.txt", b"base version");
    let engine = h.engine();
    engine.run_once(None).await.unwrap();

    h.write("doc.txt", b"local version");
    h.backend.put_file("doc.txt", b"remote version");
    let observer = RecordingObserver::new();
    let summary = engine.run_once(Some(&observer)).await.unwrap();
    assert_eq!(summary.conflicts, 1);
    assert_eq!(summary.errors, 0);
    assert_eq!(h.read("doc.txt"), b"local version");

    let local_conflicts: Vec<String> = std::fs::read_dir(&h.root)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".conflict-Test_NAS-"))
        .collect();
    assert_eq!(local_conflicts.len(), 1);
    let conflict_name = &local_conflicts[0];
    assert!(conflict_name.ends_with(".txt"));
    assert_eq!(h.read(conflict_name), b"remote version");

    assert_eq!(h.backend.get_file("doc.txt").unwrap(), b"local version");
    assert_eq!(
        h.backend.get_file(conflict_name).unwrap(),
        b"remote version"
    );
    let events = observer.events();
    assert!(events.iter().any(|event| matches!(
        event,
        EngineEvent::Conflict { rel_path, conflict_path }
            if rel_path == "doc.txt" && conflict_path == conflict_name
    )));
    let conflicts = h.store.list_conflicts().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].rel_path, "doc.txt");
    assert_eq!(conflicts[0].conflict_path, *conflict_name);
    assert!(conflicts[0].local_kept);

    // Both sides are now converged; a follow-up sync is a no-op.
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.conflicts, 0);
    assert_eq!(summary.uploaded, 0);
    assert_eq!(summary.downloaded, 0);
    assert_eq!(summary.errors, 0);
    assert_eq!(h.store.list_conflicts().unwrap().len(), 1);
}

#[tokio::test]
async fn truncated_remote_file_is_healed_from_unchanged_local() {
    let h = Harness::new();
    h.write("data.bin", b"0123456789");
    let engine = h.engine();
    engine.run_once(None).await.unwrap();
    h.backend.put_file("data.bin", b"0");
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.uploaded, 1);
    assert_eq!(summary.downloaded, 0);
    assert_eq!(summary.conflicts, 0);
    assert_eq!(h.read("data.bin"), b"0123456789");
    assert_eq!(h.backend.get_file("data.bin").unwrap(), b"0123456789");
}

#[tokio::test]
async fn modified_vs_deleted_conflicts_preserve_data() {
    let h = Harness::new();
    h.write("mine.txt", b"base");
    h.write("theirs.txt", b"base");
    let engine = h.engine();
    engine.run_once(None).await.unwrap();

    // Local modified, remote deleted -> local version is re-uploaded.
    h.write("mine.txt", b"local edit");
    h.backend.remove("mine.txt");
    // Local deleted, remote modified -> remote version is restored locally.
    std::fs::remove_file(h.root.join("theirs.txt")).unwrap();
    h.backend.put_file("theirs.txt", b"remote edit");
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.conflicts, 2);
    assert_eq!(summary.errors, 0);
    assert_eq!(h.backend.get_file("mine.txt").unwrap(), b"local edit");
    assert_eq!(h.read("theirs.txt"), b"remote edit");
    let conflicts = h.store.list_conflicts().unwrap();
    assert_eq!(conflicts.len(), 2);
    assert_eq!(conflicts[0].rel_path, "mine.txt");
    assert!(conflicts[0].local_kept);
    assert_eq!(conflicts[1].rel_path, "theirs.txt");
    assert!(!conflicts[1].local_kept);
}

#[tokio::test]
async fn directory_deletion_propagates_after_child_files() {
    let h = Harness::new();
    h.write("dir/a.txt", b"a");
    h.write("dir/sub/b.txt", b"b");
    let engine = h.engine();
    engine.run_once(None).await.unwrap();
    assert!(h.backend.contains("dir"));
    assert!(h.backend.contains("dir/sub/b.txt"));

    std::fs::remove_dir_all(h.root.join("dir")).unwrap();
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.errors, 0);
    assert_eq!(summary.deleted, 4);
    assert!(!h.backend.contains("dir"));
    assert!(!h.backend.contains("dir/sub"));
    assert!(!h.backend.contains("dir/a.txt"));

    // Reverse: remove remote directory tree; local copy is removed.
    std::fs::create_dir_all(h.root.join("other")).unwrap();
    h.write("other/c.txt", b"c");
    engine.run_once(None).await.unwrap();
    assert!(h.backend.contains("other/c.txt"));
    h.backend.remove("other");
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.errors, 0);
    assert!(!h.exists("other/c.txt"));
    assert!(!h.exists("other"));
}

#[tokio::test]
async fn corrupted_remote_partial_files_are_ignored_and_db_persists() {
    let h = Harness::new();
    h.write("a.txt", b"abc");
    let engine = h.engine();
    engine.run_once(None).await.unwrap();
    // Simulate a stray partial upload on the remote; it is excluded and untouched.
    h.backend.put_file(".fb-deadbeef.filebox-part", b"partial");
    let store2 = Arc::new(SyncStore::open(&h.db_path).unwrap());
    let engine2 = SyncEngine::new(
        EngineConfig {
            vault_id: "vault-1".to_string(),
            vault_root: h.root.clone(),
            target_id: "target-1".to_string(),
            target_name: "Test NAS".to_string(),
            remote_root: "/backup".to_string(),
            exclude: ExcludeRules::new(vec![]),
            direction: filebox_sync::SyncDirection::Bidirectional,
            delete_remote_missing_local: false,
            delete_local_missing_remote: false,
            retries: 1,
            retry_base_delay: Duration::from_millis(1),
            daily_upload_limit_bytes: 0,
        },
        h.backend.clone(),
        store2,
    );
    let summary = engine2.run_once(None).await.unwrap();
    assert_eq!(summary.scanned_remote, 1);
    assert_eq!(summary.uploaded, 0);
    assert_eq!(summary.errors, 0);
    assert!(!Path::new(&h.root.join(".fb-deadbeef.filebox-part")).exists());
    assert_eq!(
        h.store.get_meta("vault_id").unwrap().as_deref(),
        Some("vault-1")
    );
}

#[tokio::test]
async fn stale_remote_temp_files_are_cleaned_but_recent_ones_are_kept() {
    let h = Harness::new();
    h.write("a.txt", b"abc");
    h.engine().run_once(None).await.unwrap();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let old_ms = now_ms - 48 * 60 * 60 * 1000;
    h.backend
        .put_file_with_mtime(".fb-old.filebox-part", b"stale", old_ms);
    h.backend
        .put_file_with_mtime(".fb-old-tmp.filebox-tmp", b"stale", old_ms);
    h.backend.put_file(".fb-fresh.filebox-part", b"fresh");

    let summary = h.engine().run_once(None).await.unwrap();
    assert_eq!(summary.errors, 0);
    assert_eq!(summary.scanned_remote, 1);
    assert!(!h.backend.contains(".fb-old.filebox-part"));
    assert!(!h.backend.contains(".fb-old-tmp.filebox-tmp"));
    assert!(h.backend.contains(".fb-fresh.filebox-part"));
    assert_eq!(h.backend.get_file("a.txt").unwrap(), b"abc");
}

#[tokio::test]
async fn daily_upload_quota_defers_uploads_and_resumes_next_day() {
    let h = Harness::new();
    h.write("a.bin", b"0123456789");
    h.write("b.bin", b"abcdefghij");
    let engine = h.engine_with_limit(15);

    let first = engine.run_once(None).await.unwrap();
    assert_eq!(first.errors, 0);
    assert_eq!(first.uploaded, 1);
    assert_eq!(first.deferred, 1);
    assert_eq!(first.uploaded_bytes, 10);
    assert_eq!(first.quota_used_bytes, 10);
    assert!(h.backend.contains("a.bin"));
    assert!(!h.backend.contains("b.bin"));
    assert!(!h.store.load_base().unwrap().contains_key("b.bin"));

    // Same day: the remaining quota (5 bytes) is too small for b.bin.
    let second = engine.run_once(None).await.unwrap();
    assert_eq!(second.uploaded, 0);
    assert_eq!(second.deferred, 1);
    assert_eq!(second.errors, 0);
    assert_eq!(second.quota_used_bytes, 10);
    assert!(!h.backend.contains("b.bin"));

    // New UTC day resets the counter; deferred work is picked up again.
    h.store.set_meta("quota_day", "2000-01-01").unwrap();
    h.store.set_meta("quota_used_bytes", "15").unwrap();
    let third = engine.run_once(None).await.unwrap();
    assert_eq!(third.errors, 0);
    assert_eq!(third.uploaded, 1);
    assert_eq!(third.deferred, 0);
    assert_eq!(third.uploaded_bytes, 10);
    assert_eq!(third.quota_used_bytes, 10);
    assert_eq!(h.backend.get_file("b.bin").unwrap(), b"abcdefghij");
    assert!(h.store.load_base().unwrap().contains_key("b.bin"));
}

#[tokio::test]
async fn upload_only_does_not_reupload_unchanged_files_with_sqlite_baseline() {
    let h = Harness::new();
    h.write("a.bin", b"0123456789");
    let backend = Arc::new(NoHashBackend::new(h.backend.clone()));
    let make_config = || EngineConfig {
        vault_id: "vault-1".to_string(),
        vault_root: h.root.clone(),
        target_id: "target-1".to_string(),
        target_name: "Test NAS".to_string(),
        remote_root: "/backup".to_string(),
        exclude: ExcludeRules::new(vec![]),
        direction: SyncDirection::UploadOnly,
        delete_remote_missing_local: false,
        delete_local_missing_remote: false,
        retries: 2,
        retry_base_delay: Duration::from_millis(1),
        daily_upload_limit_bytes: 0,
    };

    let store = Arc::new(SyncStore::open(&h.db_path).unwrap());
    let engine = SyncEngine::new(make_config(), backend.clone(), store);
    let first = engine.run_once(None).await.unwrap();
    assert_eq!(first.errors, 0);
    assert_eq!(first.uploaded, 1);
    assert_eq!(first.uploaded_bytes, 10);
    assert_eq!(first.quota_used_bytes, 10);
    assert_eq!(backend.uploads(), 1);
    assert_eq!(backend.list_calls(), 1);
    assert!(h.backend.contains(REMOTE_INDEX_PATH));

    // Re-open the SQLite state DB as a fresh engine (also covers daemon
    // restart): the persisted baseline must prevent a duplicate upload.
    drop(engine);
    let store = Arc::new(SyncStore::open(&h.db_path).unwrap());
    let engine = SyncEngine::new(make_config(), backend.clone(), store);
    let second = engine.run_once(None).await.unwrap();
    assert_eq!(second.errors, 0);
    assert_eq!(second.uploaded, 0);
    assert_eq!(second.uploaded_bytes, 0);
    assert_eq!(second.quota_used_bytes, 10);
    assert_eq!(backend.uploads(), 1);
    assert_eq!(
        backend.list_calls(),
        1,
        "remote index should avoid full listing"
    );
    assert!(h.store.load_base().unwrap().contains_key("a.bin"));

    // A local change is uploaded once, updates the index without a full
    // remote listing, and the following round is a no-op again.
    h.write("a.bin", b"changed-content");
    let store = Arc::new(SyncStore::open(&h.db_path).unwrap());
    let engine = SyncEngine::new(make_config(), backend.clone(), store);
    let third = engine.run_once(None).await.unwrap();
    assert_eq!(third.uploaded, 1);
    assert_eq!(third.uploaded_bytes, 15);
    assert_eq!(backend.uploads(), 2);
    assert_eq!(backend.list_calls(), 1);
    let fourth = engine.run_once(None).await.unwrap();
    assert_eq!(fourth.uploaded, 0);
    assert_eq!(fourth.uploaded_bytes, 0);
    assert_eq!(backend.uploads(), 2);
    assert_eq!(backend.list_calls(), 1);
    assert_eq!(h.backend.get_file("a.bin").unwrap(), b"changed-content");
}

#[tokio::test]
async fn download_only_uses_remote_index_without_listing_remote() {
    let h = Harness::new();
    let backend = Arc::new(NoHashBackend::new(h.backend.clone()));
    h.backend.put_file("a.bin", b"aaa");
    h.backend.put_file("b.bin", b"bbb");
    let entries = vec![
        RemoteEntry {
            path: "a.bin".into(),
            kind: filebox_sync::EntryKind::File,
            size: 3,
            mtime_ms: Some(100),
            etag: Some("e-a".into()),
            hash: None,
        },
        RemoteEntry {
            path: "b.bin".into(),
            kind: filebox_sync::EntryKind::File,
            size: 3,
            mtime_ms: Some(100),
            etag: Some("e-b".into()),
            hash: None,
        },
    ];
    filebox_sync::index::store(backend.as_ref(), entries)
        .await
        .unwrap();
    let make_config = || EngineConfig {
        vault_id: "vault-1".to_string(),
        vault_root: h.root.clone(),
        target_id: "target-1".to_string(),
        target_name: "Test NAS".to_string(),
        remote_root: "/backup".to_string(),
        exclude: ExcludeRules::new(vec![]),
        direction: SyncDirection::DownloadOnly,
        delete_remote_missing_local: false,
        delete_local_missing_remote: false,
        retries: 2,
        retry_base_delay: Duration::from_millis(1),
        daily_upload_limit_bytes: 0,
    };

    let store = Arc::new(SyncStore::open(&h.db_path).unwrap());
    let engine = SyncEngine::new(make_config(), backend.clone(), store);
    let first = engine.run_once(None).await.unwrap();
    assert_eq!(first.errors, 0);
    assert_eq!(first.downloaded, 2);
    assert_eq!(backend.list_calls(), 0);
    assert_eq!(h.read("a.bin"), b"aaa");
    assert_eq!(h.read("b.bin"), b"bbb");

    let second = engine.run_once(None).await.unwrap();
    assert_eq!(second.downloaded, 0);
    assert_eq!(second.uploaded, 0);
    assert_eq!(backend.list_calls(), 0);
}

#[tokio::test]
async fn orphan_empty_directory_is_skipped_for_sync_and_index() {
    let h = Harness::new();
    let backend = Arc::new(NoHashBackend::new(h.backend.clone()));
    // Remote has an orphan empty ciphertext directory with no .filebox-dir
    // metadata (the kind of stale entry that used to break mounted vaults).
    backend.mkdir("ghost-dir").await.unwrap();
    filebox_sync::index::store(
        backend.as_ref(),
        vec![RemoteEntry {
            path: "ghost-dir".into(),
            kind: filebox_sync::EntryKind::Dir,
            size: 0,
            mtime_ms: Some(100),
            etag: None,
            hash: None,
        }],
    )
    .await
    .unwrap();
    let make_config = |direction| EngineConfig {
        vault_id: "vault-1".to_string(),
        vault_root: h.root.clone(),
        target_id: "target-1".to_string(),
        target_name: "Test NAS".to_string(),
        remote_root: "/backup".to_string(),
        exclude: ExcludeRules::new(vec![]),
        direction,
        delete_remote_missing_local: false,
        delete_local_missing_remote: false,
        retries: 2,
        retry_base_delay: Duration::from_millis(1),
        daily_upload_limit_bytes: 0,
    };

    // Download-only must not materialize the orphan directory locally.
    let store = Arc::new(SyncStore::open(&h.db_path).unwrap());
    let engine = SyncEngine::new(
        make_config(SyncDirection::DownloadOnly),
        backend.clone(),
        store,
    );
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.errors, 0);
    assert_eq!(summary.downloaded, 0);
    assert!(!h.root.join("ghost-dir").exists());

    // Upload-only rewrites the stale index without the orphan entry.
    h.write("real.bin", b"abc");
    let store = Arc::new(SyncStore::open(&h.db_path).unwrap());
    let engine = SyncEngine::new(
        make_config(SyncDirection::UploadOnly),
        backend.clone(),
        store,
    );
    let summary = engine.run_once(None).await.unwrap();
    assert_eq!(summary.errors, 0);
    assert_eq!(summary.uploaded, 1);
    let loaded = filebox_sync::index::load(backend.as_ref()).await.unwrap();
    assert!(loaded.iter().all(|entry| entry.path != "ghost-dir"));
    assert!(loaded.iter().any(|entry| entry.path == "real.bin"));

    // A local orphan empty directory without .filebox-dir is neither uploaded
    // nor added to the remote index.
    let h2 = Harness::new();
    std::fs::create_dir(h2.root.join("local-ghost")).unwrap();
    let backend2 = Arc::new(NoHashBackend::new(h2.backend.clone()));
    let store2 = Arc::new(SyncStore::open(&h2.db_path).unwrap());
    let engine2 = SyncEngine::new(
        EngineConfig {
            vault_id: "vault-1".to_string(),
            vault_root: h2.root.clone(),
            target_id: "target-1".to_string(),
            target_name: "Test NAS".to_string(),
            remote_root: "/backup".to_string(),
            exclude: ExcludeRules::new(vec![]),
            direction: SyncDirection::UploadOnly,
            delete_remote_missing_local: false,
            delete_local_missing_remote: false,
            retries: 2,
            retry_base_delay: Duration::from_millis(1),
            daily_upload_limit_bytes: 0,
        },
        backend2.clone(),
        store2,
    );
    let summary = engine2.run_once(None).await.unwrap();
    assert_eq!(summary.errors, 0);
    assert_eq!(summary.uploaded, 0);
    assert!(!h2.backend.contains("local-ghost"));
    let loaded = filebox_sync::index::load(backend2.as_ref()).await.unwrap();
    assert!(loaded.iter().all(|entry| entry.path != "local-ghost"));
}
