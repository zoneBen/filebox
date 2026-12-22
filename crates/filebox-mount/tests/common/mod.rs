#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use filebox_core::crypto::kdf::KdfParams;
use filebox_core::repo::{PlainRelPath, VaultRepo};
use filebox_core::vault::{CreateOptions, VaultManager};
use filebox_mount::{PathChangeKind, PathChanged, Vfs, VfsConfig, VfsEventSink, ROOT_INO};
use tempfile::TempDir;

pub fn fast_options() -> CreateOptions {
    CreateOptions {
        kdf: Some(KdfParams::from_salt(64, 1, 1, [0xCDu8; 16])),
        chunk_size: 4096,
    }
}

pub fn p(path: &str) -> PlainRelPath {
    PlainRelPath::parse(path).expect("valid test path")
}

#[derive(Default)]
pub struct RecordingSink {
    events: Mutex<Vec<PathChanged>>,
}

impl RecordingSink {
    pub fn snapshot(&self) -> Vec<PathChanged> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn clear(&self) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub fn kinds(&self) -> Vec<PathChangeKind> {
        self.snapshot().into_iter().map(|e| e.kind).collect()
    }
}

impl VfsEventSink for RecordingSink {
    fn on_path_changed(&self, event: &PathChanged) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(event.clone());
    }
}

pub struct TestVault {
    _tmp: TempDir,
    pub root_dir: std::path::PathBuf,
    pub repo: VaultRepo,
    pub vfs: Vfs,
    pub events: Arc<RecordingSink>,
}

impl TestVault {
    pub fn new() -> Self {
        Self::with_config(VfsConfig::default())
    }

    pub fn with_config(mut config: VfsConfig) -> Self {
        let events = Arc::new(RecordingSink::default());
        config.event_sink = Some(events.clone());
        let tmp = tempfile::tempdir().expect("tempdir");
        let root_dir = tmp.path().join("vault");
        let session = VaultManager::create(&root_dir, "vfs-test-password", fast_options())
            .expect("create vault");
        let repo = VaultRepo::new(session);
        let vfs = Vfs::new(repo.clone(), config);
        Self {
            _tmp: tmp,
            root_dir,
            repo,
            vfs,
            events,
        }
    }

    pub fn root(&self) -> u64 {
        ROOT_INO
    }
}
