//! Sync engine: scan local/remote ciphertext trees, diff against baseline,
//! execute the plan and update the baseline/conflict state.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::backend::{EntryKind, RemoteBackend, RemoteEntry};
use crate::conflict::compact_timestamp;
use crate::diff::{plan_sync_with_options, PlanOptions, SyncDirection, SyncOp};
use crate::error::{SyncError, SyncResult};
use crate::exclude::ExcludeRules;
use crate::index::{self, is_remote_index_path};
use crate::scanner_local::{hash_file, scan_local, LocalEntry};
use crate::state::{BaseEntry, SyncStore};
use crate::transfer::{
    atomic_replace, is_temp_artifact_path, now_rfc3339, retry_async, temp_file_path,
};

/// Remote temp artifacts older than this are cleaned up on the next sync run.
const STALE_REMOTE_TEMP_AGE_MS: i64 = 24 * 60 * 60 * 1_000;
/// Per-directory metadata file present in every valid encrypted directory.
const DIR_META_FILE_NAME: &str = ".filebox-dir";

/// Configuration for one engine run against a target.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub vault_id: String,
    pub vault_root: PathBuf,
    pub target_id: String,
    pub target_name: String,
    pub remote_root: String,
    pub exclude: ExcludeRules,
    pub direction: SyncDirection,
    pub delete_remote_missing_local: bool,
    pub delete_local_missing_remote: bool,
    pub retries: u32,
    pub retry_base_delay: Duration,
    /// Daily upload quota in bytes for this target (0 = unlimited).
    pub daily_upload_limit_bytes: u64,
}

/// Progress payload for events/status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncProgress {
    pub done: u64,
    pub total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

/// Summary of a completed sync round.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSummary {
    pub uploaded: u64,
    pub downloaded: u64,
    pub deleted: u64,
    pub conflicts: u64,
    pub errors: u64,
    /// Upload operations postponed by the daily upload quota.
    #[serde(default)]
    pub deferred: u64,
    /// Ciphertext bytes uploaded during this round.
    #[serde(default)]
    pub uploaded_bytes: u64,
    /// Total uploaded bytes counted for the current UTC day.
    #[serde(default)]
    pub quota_used_bytes: u64,
    pub scanned_local: usize,
    pub scanned_remote: usize,
    pub started_at: String,
    pub finished_at: String,
}

/// Events emitted during a run (phases, progress, conflicts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineEvent {
    Phase {
        phase: String,
        progress: Option<SyncProgress>,
    },
    Conflict {
        rel_path: String,
        conflict_path: String,
    },
}

/// Observer for engine events (daemon publishes to EventBus).
pub trait SyncObserver: Send + Sync {
    fn on_event(&self, event: &EngineEvent);
}

fn emit(observer: Option<&dyn SyncObserver>, event: EngineEvent) {
    if let Some(observer) = observer {
        observer.on_event(&event);
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn current_utc_day() -> String {
    time::OffsetDateTime::now_utc().date().to_string()
}

struct QuotaMeter {
    day: String,
    limit: u64,
    used: u64,
}

impl QuotaMeter {
    fn remaining(&self) -> u64 {
        self.limit.saturating_sub(self.used)
    }

    fn allows(&self, upload_bytes: u64) -> bool {
        self.limit == 0 || self.used.saturating_add(upload_bytes) <= self.limit
    }
}

/// Ciphertext bytes an operation needs to upload.
fn op_upload_bytes(
    op: &SyncOp,
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, RemoteEntry>,
) -> u64 {
    match op {
        SyncOp::Upload { path } | SyncOp::KeepLocalUpload { path } => {
            local.get(path).map(|entry| entry.size).unwrap_or(0)
        }
        SyncOp::Conflict { path, .. } => {
            // Uploads the remote version as a conflict copy and then the
            // local version over the original.
            let local_size = local.get(path).map(|entry| entry.size).unwrap_or(0);
            let remote_size = remote.get(path).map(|entry| entry.size).unwrap_or(0);
            local_size.saturating_add(remote_size)
        }
        _ => 0,
    }
}

fn mtime_ms(metadata: &std::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn is_safe_rel(path: &str) -> bool {
    if path.is_empty() {
        return false;
    }
    for segment in path.split('/') {
        if segment.is_empty()
            || segment == "."
            || segment == ".."
            || segment.contains('\\')
            || segment.contains('\0')
        {
            return false;
        }
    }
    true
}

fn safe_join(root: &Path, rel: &str) -> SyncResult<PathBuf> {
    if !is_safe_rel(rel) {
        return Err(SyncError::InvalidPath(format!("unsafe path: {rel}")));
    }
    Ok(root.join(rel))
}

fn dir_base_entry(path: &str, synced_at: i64) -> BaseEntry {
    BaseEntry {
        rel_path: path.to_string(),
        is_dir: true,
        local_hash: None,
        local_size: None,
        local_mtime: None,
        remote_etag: None,
        remote_size: None,
        remote_mtime: None,
        synced_at,
    }
}

fn file_base_entry(local: &LocalEntry, remote: &RemoteEntry, synced_at: i64) -> BaseEntry {
    BaseEntry {
        rel_path: local.rel_path.clone(),
        is_dir: false,
        local_hash: local.hash.clone(),
        local_size: Some(local.size),
        local_mtime: Some(local.mtime_ms),
        remote_etag: remote.etag.clone(),
        remote_size: Some(remote.size),
        remote_mtime: remote.mtime_ms,
        synced_at,
    }
}

/// One sync engine bound to a target store and remote backend.
pub struct SyncEngine {
    config: EngineConfig,
    backend: Arc<dyn RemoteBackend>,
    store: Arc<SyncStore>,
}

impl SyncEngine {
    /// Construct an engine.
    pub fn new(
        config: EngineConfig,
        backend: Arc<dyn RemoteBackend>,
        store: Arc<SyncStore>,
    ) -> Self {
        Self {
            config,
            backend,
            store,
        }
    }

    /// Run one full sync round.
    pub async fn run_once(&self, observer: Option<&dyn SyncObserver>) -> SyncResult<SyncSummary> {
        let started_at = now_rfc3339();
        emit(
            observer,
            EngineEvent::Phase {
                phase: "scanning_local".to_string(),
                progress: None,
            },
        );
        let root = self.config.vault_root.clone();
        let exclude = self.config.exclude.clone();
        let local_entries = tokio::task::spawn_blocking(move || scan_local(&root, &exclude))
            .await
            .map_err(|err| {
                SyncError::Io(std::io::Error::other(format!("scan task failed: {err}")))
            })??;
        let mut local_map: BTreeMap<String, LocalEntry> = local_entries
            .into_iter()
            .filter(|entry| is_safe_rel(&entry.rel_path))
            .map(|entry| (entry.rel_path.clone(), entry))
            .collect();
        let _local_pruned = prune_orphan_empty_dirs(
            &mut local_map,
            |entry| entry.kind == EntryKind::Dir,
            "local",
        );
        let scanned_local = local_map.len();

        self.store.init_meta(
            &self.config.vault_id,
            &self.config.target_id,
            &self.config.remote_root,
        )?;

        let base = self.store.load_base()?;
        emit(
            observer,
            EngineEvent::Phase {
                phase: "scanning_remote".to_string(),
                progress: None,
            },
        );
        let use_remote_index = matches!(
            self.config.direction,
            SyncDirection::UploadOnly | SyncDirection::DownloadOnly
        );
        let indexed = if use_remote_index {
            index::load(self.backend.as_ref()).await
        } else {
            None
        };
        let used_index = indexed.is_some();
        let remote_entries = match indexed {
            Some(entries) => entries,
            None => match self.backend.list_all("").await {
                Ok(entries) => entries,
                Err(SyncError::NotFound(_)) => {
                    retry_async(self.config.retries, self.config.retry_base_delay, || {
                        self.backend.mkdir("")
                    })
                    .await?;
                    Vec::new()
                }
                Err(err) => return Err(err),
            },
        };
        self.cleanup_stale_remote_temps(&remote_entries).await;
        let mut remote_map: BTreeMap<String, RemoteEntry> = BTreeMap::new();
        for entry in remote_entries {
            if entry.path.is_empty()
                || !is_safe_rel(&entry.path)
                || is_remote_index_path(&entry.path)
            {
                continue;
            }
            let is_dir = entry.kind == EntryKind::Dir;
            if self.config.exclude.is_excluded(&entry.path, is_dir) {
                continue;
            }
            remote_map.insert(entry.path.clone(), entry);
        }
        // A cached index must never make us delete a local file that still
        // exists remotely because the index was stale/missing an entry.
        // In download-only mode with deletion enabled, confirm entries that
        // are in our baseline but absent from the index before planning.
        if used_index
            && self.config.direction == SyncDirection::DownloadOnly
            && self.config.delete_local_missing_remote
        {
            for path in base.keys() {
                if remote_map.contains_key(path) || !is_safe_rel(path) || is_remote_index_path(path)
                {
                    continue;
                }
                if let Some(entry) = self.backend.stat(path).await? {
                    let is_dir = entry.kind == EntryKind::Dir;
                    if !is_safe_rel(&entry.path)
                        || self.config.exclude.is_excluded(&entry.path, is_dir)
                    {
                        continue;
                    }
                    remote_map.insert(entry.path.clone(), entry);
                }
            }
        }
        let remote_pruned = prune_orphan_empty_dirs(
            &mut remote_map,
            |entry| entry.kind == EntryKind::Dir,
            "remote",
        );
        let scanned_remote = remote_map.len();

        emit(
            observer,
            EngineEvent::Phase {
                phase: "planning".to_string(),
                progress: None,
            },
        );
        let timestamp = compact_timestamp();
        let plan = plan_sync_with_options(
            &local_map,
            &remote_map,
            &base,
            &self.config.target_name,
            &timestamp,
            &PlanOptions {
                direction: self.config.direction,
                delete_remote_missing_local: self.config.delete_remote_missing_local,
                delete_local_missing_remote: self.config.delete_local_missing_remote,
            },
        );

        let total = plan.ops.len() as u64;
        let mut summary = SyncSummary {
            scanned_local,
            scanned_remote,
            started_at: started_at.clone(),
            ..SyncSummary::default()
        };
        let quota_day = current_utc_day();
        let quota_used = self.store.quota_used(&quota_day)?;
        let mut quota = QuotaMeter {
            day: quota_day,
            limit: self.config.daily_upload_limit_bytes,
            used: quota_used,
        };
        emit(
            observer,
            EngineEvent::Phase {
                phase: "executing".to_string(),
                progress: Some(SyncProgress {
                    done: 0,
                    total,
                    current: None,
                }),
            },
        );

        let mut abort_round = false;
        for (index, op) in plan.ops.iter().enumerate() {
            let done = index as u64 + 1;
            let aux = op_aux(op);
            let pending_id =
                self.store
                    .insert_pending(op.kind_name(), op.path(), aux.as_deref())?;
            self.store.mark_pending(pending_id, "running", None)?;
            let upload_bytes = op_upload_bytes(op, &local_map, &remote_map);
            if upload_bytes > 0 && !quota.allows(upload_bytes) {
                let message = format!(
                    "daily upload quota exceeded ({} bytes remain, {} needed)",
                    quota.remaining(),
                    upload_bytes
                );
                self.store
                    .mark_pending(pending_id, "deferred", Some(&message))?;
                summary.deferred += 1;
                tracing::info!(
                    op = op.kind_name(),
                    path = op.path(),
                    needed = upload_bytes,
                    remaining = quota.remaining(),
                    "sync upload deferred by daily quota"
                );
            } else {
                match self
                    .execute_op(
                        op,
                        &local_map,
                        &remote_map,
                        observer,
                        &mut summary,
                        &mut quota,
                    )
                    .await
                {
                    Ok(()) => {
                        self.store.mark_pending(pending_id, "done", None)?;
                    }
                    Err(err) => {
                        summary.errors += 1;
                        self.store
                            .mark_pending(pending_id, "failed", Some(&err.to_string()))?;
                        tracing::warn!(
                            op = op.kind_name(),
                            path = op.path(),
                            error = %err,
                            "sync operation failed"
                        );
                        if err.is_auth() {
                            abort_round = true;
                        }
                    }
                }
            }
            emit(
                observer,
                EngineEvent::Phase {
                    phase: "executing".to_string(),
                    progress: Some(SyncProgress {
                        done,
                        total,
                        current: Some(op.path().to_string()),
                    }),
                },
            );
            if abort_round {
                break;
            }
        }

        summary.quota_used_bytes = self.store.quota_used(&quota.day)?;
        for entry in &plan.base_refresh {
            self.store.upsert_base(entry)?;
        }
        for path in &plan.base_stale {
            self.store.remove_base(path)?;
        }
        let should_store_index = matches!(
            self.config.direction,
            SyncDirection::UploadOnly | SyncDirection::Bidirectional
        ) && summary.errors == 0
            && summary.deferred == 0
            && !abort_round
            && (plan.ops.iter().any(op_mutates_remote)
                || remote_pruned > 0
                || (self.config.direction == SyncDirection::UploadOnly && !used_index));
        if should_store_index {
            let base_now = self.store.load_base()?;
            let final_remote = apply_remote_plan(&remote_map, &plan.ops, &base_now);
            if let Err(err) =
                index::store(self.backend.as_ref(), final_remote.into_values().collect()).await
            {
                tracing::warn!(
                    target_id = %self.config.target_id,
                    error = %err,
                    "failed to update remote sync index (best effort)"
                );
            }
        }
        summary.finished_at = now_rfc3339();
        self.store.set_last_sync_at(&summary.finished_at)?;
        Ok(summary)
    }

    fn record_upload_usage(
        &self,
        bytes: u64,
        summary: &mut SyncSummary,
        quota: &mut QuotaMeter,
    ) -> SyncResult<()> {
        quota.used = self.store.add_upload_bytes(&quota.day, bytes)?;
        summary.uploaded_bytes = summary.uploaded_bytes.saturating_add(bytes);
        Ok(())
    }

    async fn execute_op(
        &self,
        op: &SyncOp,
        local: &BTreeMap<String, LocalEntry>,
        remote: &BTreeMap<String, RemoteEntry>,
        observer: Option<&dyn SyncObserver>,
        summary: &mut SyncSummary,
        quota: &mut QuotaMeter,
    ) -> SyncResult<()> {
        match op {
            SyncOp::MkDirLocal { path } => {
                let target = safe_join(&self.config.vault_root, path)?;
                tokio::fs::create_dir_all(target).await?;
                self.store.upsert_base(&dir_base_entry(path, now_unix()))?;
            }
            SyncOp::MkDirRemote { path } => {
                retry_async(self.config.retries, self.config.retry_base_delay, || {
                    self.backend.mkdir(path)
                })
                .await?;
                self.store.upsert_base(&dir_base_entry(path, now_unix()))?;
            }
            SyncOp::Upload { path } => {
                let local_entry = local.get(path).cloned().ok_or_else(|| {
                    SyncError::NotFound(format!("local entry missing during upload: {path}"))
                })?;
                let src = safe_join(&self.config.vault_root, path)?;
                let remote_entry =
                    retry_async(self.config.retries, self.config.retry_base_delay, || {
                        self.backend.upload(path, &src, local_entry.size)
                    })
                    .await?;
                self.store.upsert_base(&file_base_entry(
                    &local_entry,
                    &remote_entry,
                    now_unix(),
                ))?;
                self.record_upload_usage(local_entry.size, summary, quota)?;
                summary.uploaded += 1;
            }
            SyncOp::Download { path } => {
                let remote_entry = remote.get(path).cloned().ok_or_else(|| {
                    SyncError::NotFound(format!("remote entry missing during download: {path}"))
                })?;
                let local_entry = self.download_to_local(path, &remote_entry, path).await?;
                self.store.upsert_base(&file_base_entry(
                    &local_entry,
                    &remote_entry,
                    now_unix(),
                ))?;
                summary.downloaded += 1;
            }
            SyncOp::DeleteLocalFile { path } => {
                let target = safe_join(&self.config.vault_root, path)?;
                match tokio::fs::remove_file(&target).await {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(SyncError::Io(err)),
                }
                self.store.remove_base(path)?;
                summary.deleted += 1;
            }
            SyncOp::DeleteRemoteFile { path } => {
                retry_async(self.config.retries, self.config.retry_base_delay, || {
                    self.backend.delete(path, false)
                })
                .await?;
                self.store.remove_base(path)?;
                summary.deleted += 1;
            }
            SyncOp::DeleteLocalDir { path } => {
                let target = safe_join(&self.config.vault_root, path)?;
                match tokio::fs::remove_dir(&target).await {
                    Ok(()) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => return Err(SyncError::Io(err)),
                }
                self.store.remove_base(path)?;
                summary.deleted += 1;
            }
            SyncOp::DeleteRemoteDir { path } => {
                retry_async(self.config.retries, self.config.retry_base_delay, || {
                    self.backend.delete(path, true)
                })
                .await?;
                self.store.remove_base(path)?;
                summary.deleted += 1;
            }
            SyncOp::Conflict {
                path,
                conflict_path,
            } => {
                let local_entry = local.get(path).cloned().ok_or_else(|| {
                    SyncError::NotFound(format!("local entry missing during conflict: {path}"))
                })?;
                let remote_entry = remote.get(path).cloned().ok_or_else(|| {
                    SyncError::NotFound(format!("remote entry missing during conflict: {path}"))
                })?;
                if local_entry.kind != EntryKind::File || remote_entry.kind != EntryKind::File {
                    return Err(SyncError::Conflict(format!("type conflict at {path}")));
                }
                // 1. Download remote version as a local conflict copy.
                let conflict_local = self
                    .download_to_local(path, &remote_entry, conflict_path)
                    .await?;
                summary.downloaded += 1;
                self.store.record_conflict(path, conflict_path, true)?;
                summary.conflicts += 1;
                emit(
                    observer,
                    EngineEvent::Conflict {
                        rel_path: path.clone(),
                        conflict_path: conflict_path.clone(),
                    },
                );
                // 2. Upload conflict copy so all devices can see it.
                let conflict_src = safe_join(&self.config.vault_root, conflict_path)?;
                let conflict_remote =
                    retry_async(self.config.retries, self.config.retry_base_delay, || {
                        self.backend
                            .upload(conflict_path, &conflict_src, conflict_local.size)
                    })
                    .await?;
                self.store.upsert_base(&file_base_entry(
                    &conflict_local,
                    &conflict_remote,
                    now_unix(),
                ))?;
                self.record_upload_usage(conflict_local.size, summary, quota)?;
                summary.uploaded += 1;
                // 3. Upload local version over the remote original (local wins name).
                let local_src = safe_join(&self.config.vault_root, path)?;
                let remote_after =
                    retry_async(self.config.retries, self.config.retry_base_delay, || {
                        self.backend.upload(path, &local_src, local_entry.size)
                    })
                    .await?;
                self.store.upsert_base(&file_base_entry(
                    &local_entry,
                    &remote_after,
                    now_unix(),
                ))?;
                self.record_upload_usage(local_entry.size, summary, quota)?;
                summary.uploaded += 1;
            }
            SyncOp::KeepLocalUpload { path } => {
                let local_entry = local.get(path).cloned().ok_or_else(|| {
                    SyncError::NotFound(format!("local entry missing during keep-local: {path}"))
                })?;
                let src = safe_join(&self.config.vault_root, path)?;
                let remote_entry =
                    retry_async(self.config.retries, self.config.retry_base_delay, || {
                        self.backend.upload(path, &src, local_entry.size)
                    })
                    .await?;
                self.store.upsert_base(&file_base_entry(
                    &local_entry,
                    &remote_entry,
                    now_unix(),
                ))?;
                self.store.record_conflict(path, path, true)?;
                self.record_upload_usage(local_entry.size, summary, quota)?;
                summary.conflicts += 1;
                summary.uploaded += 1;
                emit(
                    observer,
                    EngineEvent::Conflict {
                        rel_path: path.clone(),
                        conflict_path: path.clone(),
                    },
                );
            }
            SyncOp::KeepRemoteDownload { path } => {
                let remote_entry = remote.get(path).cloned().ok_or_else(|| {
                    SyncError::NotFound(format!("remote entry missing during keep-remote: {path}"))
                })?;
                let local_entry = self.download_to_local(path, &remote_entry, path).await?;
                self.store.upsert_base(&file_base_entry(
                    &local_entry,
                    &remote_entry,
                    now_unix(),
                ))?;
                self.store.record_conflict(path, path, false)?;
                summary.conflicts += 1;
                summary.downloaded += 1;
                emit(
                    observer,
                    EngineEvent::Conflict {
                        rel_path: path.clone(),
                        conflict_path: path.clone(),
                    },
                );
            }
            SyncOp::TypeConflict { path } => {
                return Err(SyncError::Conflict(format!(
                    "local and remote entry types differ at {path}"
                )));
            }
        }
        Ok(())
    }

    /// Best-effort removal of stale remote transfer temp artifacts left by
    /// interrupted uploads or older clients. Never fails the sync round.
    async fn cleanup_stale_remote_temps(&self, entries: &[RemoteEntry]) {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as i64)
            .unwrap_or(0);
        for entry in entries {
            if entry.kind != EntryKind::File || !is_temp_artifact_path(&entry.path) {
                continue;
            }
            let Some(mtime_ms) = entry.mtime_ms else {
                continue;
            };
            if now_ms.saturating_sub(mtime_ms) < STALE_REMOTE_TEMP_AGE_MS {
                continue;
            }
            match self.backend.delete(&entry.path, false).await {
                Ok(()) => tracing::info!(
                    path = %entry.path,
                    "removed stale remote sync temp file"
                ),
                Err(err) => tracing::warn!(
                    path = %entry.path,
                    error = %err,
                    "failed to remove stale remote sync temp file"
                ),
            }
        }
    }

    async fn download_to_local(
        &self,
        remote_path: &str,
        remote_entry: &RemoteEntry,
        local_rel: &str,
    ) -> SyncResult<LocalEntry> {
        let target = safe_join(&self.config.vault_root, local_rel)?;
        let parent = target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.config.vault_root.clone());
        tokio::fs::create_dir_all(&parent).await?;
        let temp = temp_file_path(&parent, "download");
        let download_result = retry_async(
            self.config.retries,
            self.config.retry_base_delay,
            || async {
                let _ = tokio::fs::remove_file(&temp).await;
                self.backend.download(remote_path, &temp).await
            },
        )
        .await;
        if let Err(err) = download_result {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(err);
        }
        let temp_for_hash = temp.clone();
        let hash = match tokio::task::spawn_blocking(move || hash_file(&temp_for_hash)).await {
            Ok(Ok(hash)) => hash,
            Ok(Err(err)) => {
                let _ = tokio::fs::remove_file(&temp).await;
                return Err(err);
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&temp).await;
                return Err(SyncError::Io(std::io::Error::other(format!(
                    "hash task failed: {err}"
                ))));
            }
        };
        let metadata = tokio::fs::metadata(&temp).await?;
        if remote_entry.size != 0 && metadata.len() != remote_entry.size {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(SyncError::Retryable(format!(
                "downloaded size {} does not match remote size {}",
                metadata.len(),
                remote_entry.size
            )));
        }
        let temp_clone = temp.clone();
        let target_clone = target.clone();
        tokio::task::spawn_blocking(move || atomic_replace(&temp_clone, &target_clone))
            .await
            .map_err(|err| {
                SyncError::Io(std::io::Error::other(format!("replace task failed: {err}")))
            })??;
        let final_metadata = tokio::fs::metadata(&target).await?;
        Ok(LocalEntry {
            rel_path: local_rel.to_string(),
            kind: EntryKind::File,
            size: final_metadata.len(),
            mtime_ms: mtime_ms(&final_metadata),
            hash: Some(hash),
        })
    }
}

fn prune_orphan_empty_dirs<T>(
    map: &mut BTreeMap<String, T>,
    is_dir: impl Fn(&T) -> bool,
    side: &str,
) -> usize {
    let dirs: Vec<String> = map
        .iter()
        .filter(|(_, entry)| is_dir(entry))
        .map(|(path, _)| path.clone())
        .collect();
    let mut pruned = 0usize;
    for dir in dirs {
        if dir.is_empty() {
            continue;
        }
        let meta = format!("{dir}/{DIR_META_FILE_NAME}");
        if map.contains_key(&meta) {
            continue;
        }
        let prefix = format!("{dir}/");
        let has_other_child = map
            .keys()
            .any(|key| key.starts_with(&prefix) && key != &meta);
        if !has_other_child {
            map.remove(&dir);
            pruned += 1;
            tracing::warn!(
                side,
                path = %dir,
                "skipping orphan empty directory without .filebox-dir"
            );
        }
    }
    pruned
}

fn op_mutates_remote(op: &SyncOp) -> bool {
    matches!(
        op,
        SyncOp::MkDirRemote { .. }
            | SyncOp::Upload { .. }
            | SyncOp::DeleteRemoteFile { .. }
            | SyncOp::DeleteRemoteDir { .. }
            | SyncOp::Conflict { .. }
            | SyncOp::KeepLocalUpload { .. }
    )
}

fn remote_entry_from_base(path: &str, entry: &BaseEntry) -> RemoteEntry {
    if entry.is_dir {
        RemoteEntry {
            path: path.to_string(),
            kind: EntryKind::Dir,
            size: 0,
            mtime_ms: entry.remote_mtime,
            etag: entry.remote_etag.clone(),
            hash: None,
        }
    } else {
        RemoteEntry {
            path: path.to_string(),
            kind: EntryKind::File,
            size: entry.remote_size.or(entry.local_size).unwrap_or(0),
            mtime_ms: entry.remote_mtime,
            etag: entry.remote_etag.clone(),
            hash: None,
        }
    }
}

/// Apply a successfully executed plan to a copy of the remote entry map so
/// the remote index reflects the new state without an extra remote listing.
fn apply_remote_plan(
    initial: &BTreeMap<String, RemoteEntry>,
    ops: &[SyncOp],
    base: &BTreeMap<String, BaseEntry>,
) -> BTreeMap<String, RemoteEntry> {
    let mut map = initial.clone();
    for op in ops {
        match op {
            SyncOp::MkDirRemote { path } => {
                map.insert(
                    path.clone(),
                    RemoteEntry {
                        path: path.clone(),
                        kind: EntryKind::Dir,
                        size: 0,
                        mtime_ms: None,
                        etag: None,
                        hash: None,
                    },
                );
            }
            SyncOp::Upload { path } | SyncOp::KeepLocalUpload { path } => {
                if let Some(entry) = base.get(path) {
                    map.insert(path.clone(), remote_entry_from_base(path, entry));
                }
            }
            SyncOp::Conflict {
                path,
                conflict_path,
            } => {
                for target in [path, conflict_path] {
                    if let Some(entry) = base.get(target) {
                        map.insert(target.clone(), remote_entry_from_base(target, entry));
                    }
                }
            }
            SyncOp::DeleteRemoteFile { path } => {
                map.remove(path);
            }
            SyncOp::DeleteRemoteDir { path } => {
                let prefix = format!("{path}/");
                map.remove(path);
                map.retain(|key, _| !key.starts_with(&prefix));
            }
            _ => {}
        }
    }
    map
}

fn op_aux(op: &SyncOp) -> Option<String> {
    match op {
        SyncOp::Conflict {
            path,
            conflict_path,
        } => Some(format!(
            "{{\"from\":\"{path}\",\"conflict_path\":\"{conflict_path}\"}}"
        )),
        _ => None,
    }
}
