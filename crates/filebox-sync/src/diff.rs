//! Three-way (local / remote / base) comparison and sync plan generation.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::backend::{EntryKind, RemoteEntry};
use crate::conflict::conflict_path;
use crate::scanner_local::LocalEntry;
use crate::state::BaseEntry;

/// Planned single sync operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOp {
    MkDirLocal { path: String },
    MkDirRemote { path: String },
    Upload { path: String },
    Download { path: String },
    DeleteLocalFile { path: String },
    DeleteRemoteFile { path: String },
    DeleteLocalDir { path: String },
    DeleteRemoteDir { path: String },
    Conflict { path: String, conflict_path: String },
    KeepLocalUpload { path: String },
    KeepRemoteDownload { path: String },
    TypeConflict { path: String },
}

impl SyncOp {
    /// Relative path affected by this operation.
    pub fn path(&self) -> &str {
        match self {
            SyncOp::MkDirLocal { path }
            | SyncOp::MkDirRemote { path }
            | SyncOp::Upload { path }
            | SyncOp::Download { path }
            | SyncOp::DeleteLocalFile { path }
            | SyncOp::DeleteRemoteFile { path }
            | SyncOp::DeleteLocalDir { path }
            | SyncOp::DeleteRemoteDir { path }
            | SyncOp::Conflict { path, .. }
            | SyncOp::KeepLocalUpload { path }
            | SyncOp::KeepRemoteDownload { path }
            | SyncOp::TypeConflict { path } => path,
        }
    }

    /// Short operation name for pending-op records.
    pub fn kind_name(&self) -> &'static str {
        match self {
            SyncOp::MkDirLocal { .. } => "mkdir_local",
            SyncOp::MkDirRemote { .. } => "mkdir_remote",
            SyncOp::Upload { .. } => "upload",
            SyncOp::Download { .. } => "download",
            SyncOp::DeleteLocalFile { .. } => "delete_local",
            SyncOp::DeleteRemoteFile { .. } => "delete_remote",
            SyncOp::DeleteLocalDir { .. } => "delete_local_dir",
            SyncOp::DeleteRemoteDir { .. } => "delete_remote_dir",
            SyncOp::Conflict { .. } => "conflict",
            SyncOp::KeepLocalUpload { .. } => "keep_local_upload",
            SyncOp::KeepRemoteDownload { .. } => "keep_remote_download",
            SyncOp::TypeConflict { .. } => "type_conflict",
        }
    }
}

/// Complete ordered plan plus baseline housekeeping.
#[derive(Debug, Clone, Default)]
pub struct SyncPlan {
    pub ops: Vec<SyncOp>,
    /// Baseline entries for paths already consistent on both sides.
    pub base_refresh: Vec<BaseEntry>,
    /// Baseline paths that no longer exist on either side.
    pub base_stale: Vec<String>,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn depth(path: &str) -> usize {
    path.matches('/').count()
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|value| !value.is_empty())
}

fn local_changed(local: &LocalEntry, base: &BaseEntry) -> bool {
    if base.is_dir || local.kind != EntryKind::File {
        return true;
    }
    if base.local_size != Some(local.size) {
        return true;
    }
    match (&base.local_hash, &local.hash) {
        (Some(base_hash), Some(hash)) => base_hash != hash,
        _ => true,
    }
}

fn remote_changed(remote: &RemoteEntry, base: &BaseEntry) -> bool {
    if base.is_dir || remote.kind != EntryKind::File {
        return true;
    }
    if let (Some(base_etag), Some(remote_etag)) =
        (non_empty(&base.remote_etag), non_empty(&remote.etag))
    {
        if base_etag != remote_etag {
            return true;
        }
    }
    if base.remote_size != Some(remote.size) {
        return true;
    }
    if let (Some(base_mtime), Some(remote_mtime)) = (base.remote_mtime, remote.mtime_ms) {
        if base_mtime != remote_mtime {
            return true;
        }
    }
    false
}

fn content_equal(local: &LocalEntry, remote: &RemoteEntry) -> bool {
    if local.size != remote.size {
        return false;
    }
    let Some(local_hash) = &local.hash else {
        return false;
    };
    let Some(remote_hash) = &remote.hash else {
        return false;
    };
    let remote_hash = remote_hash.strip_prefix("sha256:").unwrap_or(remote_hash);
    local_hash == remote_hash
}

fn dir_base(path: &str, synced_at: i64) -> BaseEntry {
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

fn pair_base(local: &LocalEntry, remote: &RemoteEntry, synced_at: i64) -> BaseEntry {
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

fn local_changed_under(
    prefix_path: &str,
    local: &BTreeMap<String, LocalEntry>,
    base: &BTreeMap<String, BaseEntry>,
) -> bool {
    let prefix = format!("{prefix_path}/");
    for (path, base_entry) in base {
        if !path.starts_with(&prefix) {
            continue;
        }
        match local.get(path) {
            None => return true,
            Some(entry) => {
                if base_entry.is_dir {
                    if entry.kind != EntryKind::Dir {
                        return true;
                    }
                } else if entry.kind != EntryKind::File || local_changed(entry, base_entry) {
                    return true;
                }
            }
        }
    }
    for path in local.keys() {
        if path.starts_with(&prefix) && !base.contains_key(path) {
            return true;
        }
    }
    false
}

fn remote_changed_under(
    prefix_path: &str,
    remote: &BTreeMap<String, RemoteEntry>,
    base: &BTreeMap<String, BaseEntry>,
) -> bool {
    let prefix = format!("{prefix_path}/");
    for (path, base_entry) in base {
        if !path.starts_with(&prefix) {
            continue;
        }
        match remote.get(path) {
            None => return true,
            Some(entry) => {
                if base_entry.is_dir {
                    if entry.kind != EntryKind::Dir {
                        return true;
                    }
                } else if entry.kind != EntryKind::File || remote_changed(entry, base_entry) {
                    return true;
                }
            }
        }
    }
    for path in remote.keys() {
        if path.starts_with(&prefix) && !base.contains_key(path) {
            return true;
        }
    }
    false
}

/// Direction of a sync round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SyncDirection {
    /// Existing three-way merge with conflict copies.
    #[default]
    Bidirectional,
    /// Local is the source of truth (local -> cloud).
    UploadOnly,
    /// Remote is the source of truth (cloud -> local).
    DownloadOnly,
}

/// Options controlling deletion propagation for one-way sync.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlanOptions {
    pub direction: SyncDirection,
    /// Upload/directed mode: delete remote entries absent locally.
    pub delete_remote_missing_local: bool,
    /// Download mode: delete local entries absent remotely.
    pub delete_local_missing_remote: bool,
}

/// Build an ordered sync plan from current local/remote scans and the baseline.
pub fn plan_sync(
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, RemoteEntry>,
    base: &BTreeMap<String, BaseEntry>,
    conflict_label: &str,
    timestamp: &str,
) -> SyncPlan {
    plan_sync_with_options(
        local,
        remote,
        base,
        conflict_label,
        timestamp,
        &PlanOptions::default(),
    )
}

/// Build an ordered sync plan using explicit direction/deletion options.
pub fn plan_sync_with_options(
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, RemoteEntry>,
    base: &BTreeMap<String, BaseEntry>,
    conflict_label: &str,
    timestamp: &str,
    options: &PlanOptions,
) -> SyncPlan {
    if options.direction == SyncDirection::UploadOnly {
        return plan_upload(local, remote, base, options.delete_remote_missing_local);
    }
    if options.direction == SyncDirection::DownloadOnly {
        return plan_download(local, remote, base, options.delete_local_missing_remote);
    }
    let synced_at = now_unix();
    let mut plan = SyncPlan::default();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for key in local.keys().chain(remote.keys()).chain(base.keys()) {
        taken.insert(key.clone());
    }

    let all_paths: BTreeSet<String> = local
        .keys()
        .chain(remote.keys())
        .chain(base.keys())
        .cloned()
        .collect();
    let mut type_conflicts: BTreeSet<String> = BTreeSet::new();

    // First detect type mismatches where both sides exist with different kinds.
    for path in &all_paths {
        if let (Some(l), Some(r)) = (local.get(path), remote.get(path)) {
            if l.kind != r.kind {
                type_conflicts.insert(path.clone());
                plan.ops.push(SyncOp::TypeConflict { path: path.clone() });
            }
        }
    }

    // Files.
    for path in &all_paths {
        if type_conflicts.contains(path) {
            continue;
        }
        let l = local.get(path).filter(|e| e.kind == EntryKind::File);
        let r = remote.get(path).filter(|e| e.kind == EntryKind::File);
        let b = base.get(path).filter(|e| !e.is_dir);
        match (l, r) {
            (Some(local_entry), Some(remote_entry)) => {
                let l_changed = b
                    .map(|base_entry| local_changed(local_entry, base_entry))
                    .unwrap_or(true);
                let r_changed = b
                    .map(|base_entry| remote_changed(remote_entry, base_entry))
                    .unwrap_or(true);
                if !l_changed && !r_changed {
                    plan.base_refresh
                        .push(pair_base(local_entry, remote_entry, synced_at));
                } else if l_changed && !r_changed {
                    plan.ops.push(SyncOp::Upload { path: path.clone() });
                } else if !l_changed && r_changed {
                    let truncated = b
                        .and_then(|base_entry| base_entry.remote_size)
                        .map(|base_size| remote_entry.size < base_size)
                        .unwrap_or(false);
                    if truncated {
                        // Remote copy looks half-written/truncated; heal from local.
                        plan.ops.push(SyncOp::Upload { path: path.clone() });
                    } else if local_entry.hash.is_some()
                        && remote_entry
                            .hash
                            .as_deref()
                            .map(|rh| {
                                let rh = rh.strip_prefix("sha256:").unwrap_or(rh);
                                Some(rh) == local_entry.hash.as_deref()
                            })
                            .unwrap_or(false)
                    {
                        plan.base_refresh
                            .push(pair_base(local_entry, remote_entry, synced_at));
                    } else {
                        plan.ops.push(SyncOp::Download { path: path.clone() });
                    }
                } else if content_equal(local_entry, remote_entry) {
                    plan.base_refresh
                        .push(pair_base(local_entry, remote_entry, synced_at));
                } else {
                    let conflict = conflict_path(path, conflict_label, timestamp, &mut taken);
                    plan.ops.push(SyncOp::Conflict {
                        path: path.clone(),
                        conflict_path: conflict,
                    });
                }
            }
            (Some(local_entry), None) => {
                if let Some(base_entry) = b {
                    if local_changed(local_entry, base_entry) {
                        plan.ops
                            .push(SyncOp::KeepLocalUpload { path: path.clone() });
                    } else {
                        plan.ops
                            .push(SyncOp::DeleteLocalFile { path: path.clone() });
                    }
                } else {
                    plan.ops.push(SyncOp::Upload { path: path.clone() });
                }
            }
            (None, Some(remote_entry)) => {
                if let Some(base_entry) = b {
                    if remote_changed(remote_entry, base_entry) {
                        plan.ops
                            .push(SyncOp::KeepRemoteDownload { path: path.clone() });
                    } else {
                        plan.ops
                            .push(SyncOp::DeleteRemoteFile { path: path.clone() });
                    }
                } else {
                    plan.ops.push(SyncOp::Download { path: path.clone() });
                }
            }
            (None, None) => {
                if b.is_some() && !type_conflicts.contains(path) {
                    // Base file, neither side present.
                    if local
                        .get(path)
                        .map(|e| e.kind == EntryKind::Dir)
                        .unwrap_or(false)
                        || remote
                            .get(path)
                            .map(|e| e.kind == EntryKind::Dir)
                            .unwrap_or(false)
                    {
                        // A directory replaced the file; directory loop handles it.
                    } else {
                        plan.base_stale.push(path.clone());
                    }
                }
            }
        }
    }

    // Directories.
    for path in &all_paths {
        if type_conflicts.contains(path) {
            continue;
        }
        let is_local_dir = local
            .get(path)
            .map(|e| e.kind == EntryKind::Dir)
            .unwrap_or(false);
        let is_remote_dir = remote
            .get(path)
            .map(|e| e.kind == EntryKind::Dir)
            .unwrap_or(false);
        let base_dir = base.get(path).map(|e| e.is_dir).unwrap_or(false);
        if !is_local_dir && !is_remote_dir && !base_dir {
            continue;
        }
        match (is_local_dir, is_remote_dir, base_dir) {
            (true, true, _) => {
                if !base_dir {
                    plan.base_refresh.push(dir_base(path, synced_at));
                }
            }
            (true, false, true) => {
                if local_changed_under(path, local, base) {
                    plan.ops.push(SyncOp::MkDirRemote { path: path.clone() });
                } else {
                    plan.ops.push(SyncOp::DeleteLocalDir { path: path.clone() });
                }
            }
            (true, false, false) => {
                plan.ops.push(SyncOp::MkDirRemote { path: path.clone() });
            }
            (false, true, true) => {
                if remote_changed_under(path, remote, base) {
                    plan.ops.push(SyncOp::MkDirLocal { path: path.clone() });
                } else {
                    plan.ops
                        .push(SyncOp::DeleteRemoteDir { path: path.clone() });
                }
            }
            (false, true, false) => {
                plan.ops.push(SyncOp::MkDirLocal { path: path.clone() });
            }
            (false, false, true) => {
                plan.base_stale.push(path.clone());
            }
            _ => {}
        }
    }

    // Order operations: mkdir ascending, transfers, deletions deepest first.
    let mut mkdirs_local = Vec::new();
    let mut mkdirs_remote = Vec::new();
    let mut transfers = Vec::new();
    let mut deletes = Vec::new();
    let mut type_ops = Vec::new();
    for op in plan.ops {
        match op {
            SyncOp::MkDirLocal { .. } => mkdirs_local.push(op),
            SyncOp::MkDirRemote { .. } => mkdirs_remote.push(op),
            SyncOp::DeleteLocalFile { .. }
            | SyncOp::DeleteRemoteFile { .. }
            | SyncOp::DeleteLocalDir { .. }
            | SyncOp::DeleteRemoteDir { .. } => deletes.push(op),
            SyncOp::TypeConflict { .. } => type_ops.push(op),
            _ => transfers.push(op),
        }
    }
    mkdirs_local.sort_by(|a, b| {
        depth(a.path())
            .cmp(&depth(b.path()))
            .then(a.path().cmp(b.path()))
    });
    mkdirs_remote.sort_by(|a, b| {
        depth(a.path())
            .cmp(&depth(b.path()))
            .then(a.path().cmp(b.path()))
    });
    transfers.sort_by(|a, b| a.path().cmp(b.path()));
    deletes.sort_by(|a, b| {
        depth(b.path())
            .cmp(&depth(a.path()))
            .then(b.path().cmp(a.path()))
    });
    type_ops.sort_by(|a, b| a.path().cmp(b.path()));
    plan.ops = mkdirs_local
        .into_iter()
        .chain(mkdirs_remote)
        .chain(transfers)
        .chain(deletes)
        .chain(type_ops)
        .collect();
    plan.base_refresh
        .sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    plan.base_stale.sort();
    plan.base_stale.dedup();
    plan
}

fn order_plan(mut plan: SyncPlan) -> SyncPlan {
    let mut mkdirs_local = Vec::new();
    let mut mkdirs_remote = Vec::new();
    let mut transfers = Vec::new();
    let mut deletes = Vec::new();
    let mut type_ops = Vec::new();
    for op in plan.ops {
        match op {
            SyncOp::MkDirLocal { .. } => mkdirs_local.push(op),
            SyncOp::MkDirRemote { .. } => mkdirs_remote.push(op),
            SyncOp::DeleteLocalFile { .. }
            | SyncOp::DeleteRemoteFile { .. }
            | SyncOp::DeleteLocalDir { .. }
            | SyncOp::DeleteRemoteDir { .. } => deletes.push(op),
            SyncOp::TypeConflict { .. } => type_ops.push(op),
            _ => transfers.push(op),
        }
    }
    mkdirs_local.sort_by(|a, b| {
        depth(a.path())
            .cmp(&depth(b.path()))
            .then(a.path().cmp(b.path()))
    });
    mkdirs_remote.sort_by(|a, b| {
        depth(a.path())
            .cmp(&depth(b.path()))
            .then(a.path().cmp(b.path()))
    });
    transfers.sort_by(|a, b| a.path().cmp(b.path()));
    deletes.sort_by(|a, b| {
        depth(b.path())
            .cmp(&depth(a.path()))
            .then(b.path().cmp(a.path()))
    });
    type_ops.sort_by(|a, b| a.path().cmp(b.path()));
    plan.ops = mkdirs_local
        .into_iter()
        .chain(mkdirs_remote)
        .chain(transfers)
        .chain(deletes)
        .chain(type_ops)
        .collect();
    plan.base_refresh
        .sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    plan.base_stale.sort();
    plan.base_stale.dedup();
    plan
}

fn plan_upload(
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, RemoteEntry>,
    base: &BTreeMap<String, BaseEntry>,
    delete_remote_missing_local: bool,
) -> SyncPlan {
    let synced_at = now_unix();
    let mut plan = SyncPlan::default();
    let all_paths: BTreeSet<String> = local
        .keys()
        .chain(remote.keys())
        .chain(base.keys())
        .cloned()
        .collect();
    let mut type_conflicts = BTreeSet::new();
    for path in &all_paths {
        if let (Some(l), Some(r)) = (local.get(path), remote.get(path)) {
            if l.kind != r.kind {
                type_conflicts.insert(path.clone());
                plan.ops.push(SyncOp::TypeConflict { path: path.clone() });
            }
        }
    }
    for path in &all_paths {
        if type_conflicts.contains(path) {
            continue;
        }
        let local_file = local.get(path).filter(|e| e.kind == EntryKind::File);
        let remote_file = remote.get(path).filter(|e| e.kind == EntryKind::File);
        match (local_file, remote_file) {
            (Some(l), Some(r)) => {
                // Remote backends may not expose content hashes (e.g. WebDAV);
                // fall back to the SQLite baseline so unchanged files are not
                // re-uploaded on every sync round.
                let unchanged = base
                    .get(path)
                    .filter(|entry| !entry.is_dir)
                    .is_some_and(|entry| !local_changed(l, entry) && !remote_changed(r, entry));
                if content_equal(l, r) || unchanged {
                    plan.base_refresh.push(pair_base(l, r, synced_at));
                } else {
                    plan.ops.push(SyncOp::Upload { path: path.clone() });
                }
            }
            (Some(_), None) => plan.ops.push(SyncOp::Upload { path: path.clone() }),
            (None, Some(_)) => {
                if delete_remote_missing_local {
                    plan.ops
                        .push(SyncOp::DeleteRemoteFile { path: path.clone() });
                }
            }
            (None, None) => {
                let l_dir = local
                    .get(path)
                    .map(|e| e.kind == EntryKind::Dir)
                    .unwrap_or(false);
                let r_dir = remote
                    .get(path)
                    .map(|e| e.kind == EntryKind::Dir)
                    .unwrap_or(false);
                if base.contains_key(path) && !l_dir && !r_dir {
                    plan.base_stale.push(path.clone());
                }
            }
        }
    }
    for path in &all_paths {
        if type_conflicts.contains(path) {
            continue;
        }
        let l_dir = local
            .get(path)
            .map(|e| e.kind == EntryKind::Dir)
            .unwrap_or(false);
        let r_dir = remote
            .get(path)
            .map(|e| e.kind == EntryKind::Dir)
            .unwrap_or(false);
        let base_dir = base.get(path).map(|e| e.is_dir).unwrap_or(false);
        match (l_dir, r_dir, base_dir) {
            (true, true, _) => {
                if !base_dir {
                    plan.base_refresh.push(dir_base(path, synced_at));
                }
            }
            (true, false, _) => plan.ops.push(SyncOp::MkDirRemote { path: path.clone() }),
            (false, true, _) => {
                if delete_remote_missing_local {
                    plan.ops
                        .push(SyncOp::DeleteRemoteDir { path: path.clone() });
                }
            }
            (false, false, true) => plan.base_stale.push(path.clone()),
            _ => {}
        }
    }
    order_plan(plan)
}

fn plan_download(
    local: &BTreeMap<String, LocalEntry>,
    remote: &BTreeMap<String, RemoteEntry>,
    base: &BTreeMap<String, BaseEntry>,
    delete_local_missing_remote: bool,
) -> SyncPlan {
    let synced_at = now_unix();
    let mut plan = SyncPlan::default();
    let all_paths: BTreeSet<String> = local
        .keys()
        .chain(remote.keys())
        .chain(base.keys())
        .cloned()
        .collect();
    let mut type_conflicts = BTreeSet::new();
    for path in &all_paths {
        if let (Some(l), Some(r)) = (local.get(path), remote.get(path)) {
            if l.kind != r.kind {
                type_conflicts.insert(path.clone());
                plan.ops.push(SyncOp::TypeConflict { path: path.clone() });
            }
        }
    }
    for path in &all_paths {
        if type_conflicts.contains(path) {
            continue;
        }
        let local_file = local.get(path).filter(|e| e.kind == EntryKind::File);
        let remote_file = remote.get(path).filter(|e| e.kind == EntryKind::File);
        match (local_file, remote_file) {
            (Some(l), Some(r)) => {
                // See plan_upload: without a remote content hash, use the
                // persisted baseline to avoid downloading the same file on
                // every scheduled round.
                let unchanged = base
                    .get(path)
                    .filter(|entry| !entry.is_dir)
                    .is_some_and(|entry| !local_changed(l, entry) && !remote_changed(r, entry));
                if content_equal(l, r) || unchanged {
                    plan.base_refresh.push(pair_base(l, r, synced_at));
                } else {
                    plan.ops.push(SyncOp::Download { path: path.clone() });
                }
            }
            (Some(_), None) => {
                if delete_local_missing_remote {
                    plan.ops
                        .push(SyncOp::DeleteLocalFile { path: path.clone() });
                }
            }
            (None, Some(_)) => plan.ops.push(SyncOp::Download { path: path.clone() }),
            (None, None) => {
                let l_dir = local
                    .get(path)
                    .map(|e| e.kind == EntryKind::Dir)
                    .unwrap_or(false);
                let r_dir = remote
                    .get(path)
                    .map(|e| e.kind == EntryKind::Dir)
                    .unwrap_or(false);
                if base.contains_key(path) && !l_dir && !r_dir {
                    plan.base_stale.push(path.clone());
                }
            }
        }
    }
    for path in &all_paths {
        if type_conflicts.contains(path) {
            continue;
        }
        let l_dir = local
            .get(path)
            .map(|e| e.kind == EntryKind::Dir)
            .unwrap_or(false);
        let r_dir = remote
            .get(path)
            .map(|e| e.kind == EntryKind::Dir)
            .unwrap_or(false);
        let base_dir = base.get(path).map(|e| e.is_dir).unwrap_or(false);
        match (l_dir, r_dir, base_dir) {
            (true, true, _) => {
                if !base_dir {
                    plan.base_refresh.push(dir_base(path, synced_at));
                }
            }
            (true, false, _) => {
                if delete_local_missing_remote {
                    plan.ops.push(SyncOp::DeleteLocalDir { path: path.clone() });
                }
            }
            (false, true, _) => plan.ops.push(SyncOp::MkDirLocal { path: path.clone() }),
            (false, false, true) => plan.base_stale.push(path.clone()),
            _ => {}
        }
    }
    order_plan(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_file(path: &str, content: &str) -> LocalEntry {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(content.as_bytes());
        LocalEntry {
            rel_path: path.into(),
            kind: EntryKind::File,
            size: content.len() as u64,
            mtime_ms: 100,
            hash: Some(hex::encode(hasher.finalize())),
        }
    }

    fn remote_file(path: &str, content: &str, etag: &str) -> RemoteEntry {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(content.as_bytes());
        RemoteEntry {
            path: path.into(),
            kind: EntryKind::File,
            size: content.len() as u64,
            mtime_ms: Some(100),
            etag: Some(etag.into()),
            hash: Some(hex::encode(hasher.finalize())),
        }
    }

    fn base_file(path: &str, content: &str, etag: &str) -> BaseEntry {
        let local = local_file(path, content);
        BaseEntry {
            rel_path: path.into(),
            is_dir: false,
            local_hash: local.hash,
            local_size: Some(local.size),
            local_mtime: Some(100),
            remote_etag: Some(etag.into()),
            remote_size: Some(local.size),
            remote_mtime: Some(100),
            synced_at: 1,
        }
    }

    fn maps(
        local: Vec<LocalEntry>,
        remote: Vec<RemoteEntry>,
        base: Vec<BaseEntry>,
    ) -> (
        BTreeMap<String, LocalEntry>,
        BTreeMap<String, RemoteEntry>,
        BTreeMap<String, BaseEntry>,
    ) {
        (
            local.into_iter().map(|e| (e.rel_path.clone(), e)).collect(),
            remote.into_iter().map(|e| (e.path.clone(), e)).collect(),
            base.into_iter().map(|e| (e.rel_path.clone(), e)).collect(),
        )
    }

    #[test]
    fn initial_sync_uploads_and_downloads_without_conflict() {
        let (local, remote, base) = maps(
            vec![local_file("local.txt", "hello")],
            vec![remote_file("remote.txt", "world", "e2")],
            vec![],
        );
        let plan = plan_sync(&local, &remote, &base, "nas", "T");
        assert_eq!(
            plan.ops,
            vec![
                SyncOp::Upload {
                    path: "local.txt".into()
                },
                SyncOp::Download {
                    path: "remote.txt".into()
                },
            ]
        );
    }

    #[test]
    fn local_change_uploads_and_remote_change_downloads() {
        let (local, remote, base) = maps(
            vec![
                local_file("changed-local.txt", "new local"),
                local_file("changed-remote.txt", "base"),
            ],
            vec![
                remote_file("changed-local.txt", "base", "e1"),
                remote_file("changed-remote.txt", "new remote", "e2"),
            ],
            vec![
                base_file("changed-local.txt", "base", "e1"),
                base_file("changed-remote.txt", "base", "e1"),
            ],
        );
        let plan = plan_sync(&local, &remote, &base, "nas", "T");
        assert_eq!(
            plan.ops,
            vec![
                SyncOp::Upload {
                    path: "changed-local.txt".into()
                },
                SyncOp::Download {
                    path: "changed-remote.txt".into()
                },
            ]
        );
    }

    #[test]
    fn both_modified_creates_conflict_and_equal_changes_refresh_base() {
        let (local, remote, base) = maps(
            vec![
                local_file("both.txt", "local"),
                local_file("same.txt", "same"),
            ],
            vec![
                remote_file("both.txt", "remote", "e2"),
                remote_file("same.txt", "same", "e3"),
            ],
            vec![
                base_file("both.txt", "base", "e1"),
                base_file("same.txt", "base", "e1"),
            ],
        );
        let plan = plan_sync(&local, &remote, &base, "nas", "20261222-000000");
        assert_eq!(
            plan.ops,
            vec![SyncOp::Conflict {
                path: "both.txt".into(),
                conflict_path: "both.conflict-nas-20261222-000000.txt".into(),
            }]
        );
        assert!(plan
            .base_refresh
            .iter()
            .any(|entry| entry.rel_path == "same.txt"));
    }

    #[test]
    fn deletion_cases_and_modified_vs_deleted() {
        // Remote deleted, local unchanged -> delete local; local modified -> keep local upload.
        let (local, remote, base) = maps(
            vec![
                local_file("unchanged.txt", "base"),
                local_file("modified.txt", "new"),
            ],
            vec![],
            vec![
                base_file("unchanged.txt", "base", "e1"),
                base_file("modified.txt", "base", "e1"),
            ],
        );
        let plan = plan_sync(&local, &remote, &base, "nas", "T");
        assert_eq!(
            plan.ops,
            vec![
                SyncOp::KeepLocalUpload {
                    path: "modified.txt".into()
                },
                SyncOp::DeleteLocalFile {
                    path: "unchanged.txt".into()
                },
            ]
        );

        // Local deleted, remote unchanged -> delete remote; remote modified -> keep remote download.
        let (local, remote, base) = maps(
            vec![],
            vec![
                remote_file("unchanged.txt", "base", "e1"),
                remote_file("modified.txt", "new", "e2"),
            ],
            vec![
                base_file("unchanged.txt", "base", "e1"),
                base_file("modified.txt", "base", "e1"),
            ],
        );
        let plan = plan_sync(&local, &remote, &base, "nas", "T");
        assert_eq!(
            plan.ops,
            vec![
                SyncOp::KeepRemoteDownload {
                    path: "modified.txt".into()
                },
                SyncOp::DeleteRemoteFile {
                    path: "unchanged.txt".into()
                },
            ]
        );
    }

    #[test]
    fn truncated_remote_is_healed_from_unchanged_local() {
        let mut remote = remote_file("a.bin", "abc", "e2");
        remote.size = 1;
        remote.hash = None;
        let (local, remote_map, base) = maps(
            vec![local_file("a.bin", "abcdef")],
            vec![remote],
            vec![base_file("a.bin", "abcdef", "e1")],
        );
        let plan = plan_sync(&local, &remote_map, &base, "nas", "T");
        assert_eq!(
            plan.ops,
            vec![SyncOp::Upload {
                path: "a.bin".into()
            }]
        );
    }

    #[test]
    fn directories_are_created_and_deleted_after_files() {
        let mut local = BTreeMap::new();
        local.insert(
            "dir".to_string(),
            LocalEntry {
                rel_path: "dir".into(),
                kind: EntryKind::Dir,
                size: 0,
                mtime_ms: 0,
                hash: None,
            },
        );
        local.insert(
            "empty".to_string(),
            LocalEntry {
                rel_path: "empty".into(),
                kind: EntryKind::Dir,
                size: 0,
                mtime_ms: 0,
                hash: None,
            },
        );
        let lfile = local_file("dir/a.txt", "x");
        local.insert(lfile.rel_path.clone(), lfile);
        let base = BTreeMap::new();
        let remote = BTreeMap::new();
        let plan = plan_sync(&local, &remote, &base, "nas", "T");
        assert_eq!(
            plan.ops,
            vec![
                SyncOp::MkDirRemote { path: "dir".into() },
                SyncOp::MkDirRemote {
                    path: "empty".into()
                },
                SyncOp::Upload {
                    path: "dir/a.txt".into()
                },
            ]
        );
    }

    #[test]
    fn upload_direction_is_local_authoritative_and_keeps_remote_by_default() {
        let (local, remote, base) = maps(
            vec![
                local_file("local.txt", "local-new"),
                local_file("same.txt", "same"),
            ],
            vec![
                remote_file("local.txt", "remote-old", "e1"),
                remote_file("same.txt", "same", "e1"),
                remote_file("remote-only.txt", "keep-me", "e2"),
            ],
            vec![
                base_file("local.txt", "base", "e1"),
                base_file("same.txt", "same", "e1"),
            ],
        );
        let plan = plan_sync_with_options(
            &local,
            &remote,
            &base,
            "nas",
            "T",
            &PlanOptions {
                direction: SyncDirection::UploadOnly,
                delete_remote_missing_local: false,
                delete_local_missing_remote: true,
            },
        );
        assert_eq!(
            plan.ops,
            vec![SyncOp::Upload {
                path: "local.txt".into()
            }]
        );
        assert!(plan
            .base_refresh
            .iter()
            .any(|entry| entry.rel_path == "same.txt"));

        let plan = plan_sync_with_options(
            &local,
            &remote,
            &base,
            "nas",
            "T",
            &PlanOptions {
                direction: SyncDirection::UploadOnly,
                delete_remote_missing_local: true,
                delete_local_missing_remote: false,
            },
        );
        assert_eq!(
            plan.ops,
            vec![
                SyncOp::Upload {
                    path: "local.txt".into()
                },
                SyncOp::DeleteRemoteFile {
                    path: "remote-only.txt".into()
                },
            ]
        );
    }

    #[test]
    fn download_direction_is_remote_authoritative_and_keeps_local_by_default() {
        let (local, remote, base) = maps(
            vec![
                local_file("remote.txt", "local-old"),
                local_file("local-only.txt", "keep-me"),
            ],
            vec![remote_file("remote.txt", "remote-new", "e2")],
            vec![base_file("remote.txt", "base", "e1")],
        );
        let plan = plan_sync_with_options(
            &local,
            &remote,
            &base,
            "nas",
            "T",
            &PlanOptions {
                direction: SyncDirection::DownloadOnly,
                delete_remote_missing_local: true,
                delete_local_missing_remote: false,
            },
        );
        assert_eq!(
            plan.ops,
            vec![SyncOp::Download {
                path: "remote.txt".into()
            }]
        );

        let plan = plan_sync_with_options(
            &local,
            &remote,
            &base,
            "nas",
            "T",
            &PlanOptions {
                direction: SyncDirection::DownloadOnly,
                delete_remote_missing_local: false,
                delete_local_missing_remote: true,
            },
        );
        assert_eq!(
            plan.ops,
            vec![
                SyncOp::Download {
                    path: "remote.txt".into()
                },
                SyncOp::DeleteLocalFile {
                    path: "local-only.txt".into()
                },
            ]
        );
    }

    #[test]
    fn one_way_modes_use_baseline_when_remote_has_no_hash() {
        let mut remote_up = remote_file("a.txt", "same", "e1");
        remote_up.hash = None;
        let (local, remote, base) = maps(
            vec![local_file("a.txt", "same")],
            vec![remote_up],
            vec![base_file("a.txt", "same", "e1")],
        );
        let plan = plan_sync_with_options(
            &local,
            &remote,
            &base,
            "nas",
            "T",
            &PlanOptions {
                direction: SyncDirection::UploadOnly,
                delete_remote_missing_local: false,
                delete_local_missing_remote: false,
            },
        );
        assert!(
            plan.ops.is_empty(),
            "unchanged file must not be re-uploaded"
        );
        assert_eq!(plan.base_refresh.len(), 1);

        let mut remote_down = remote_file("b.txt", "same", "e2");
        remote_down.hash = None;
        let (local, remote, base) = maps(
            vec![local_file("b.txt", "same")],
            vec![remote_down],
            vec![base_file("b.txt", "same", "e2")],
        );
        let plan = plan_sync_with_options(
            &local,
            &remote,
            &base,
            "nas",
            "T",
            &PlanOptions {
                direction: SyncDirection::DownloadOnly,
                delete_remote_missing_local: false,
                delete_local_missing_remote: false,
            },
        );
        assert!(
            plan.ops.is_empty(),
            "unchanged file must not be re-downloaded"
        );
        assert_eq!(plan.base_refresh.len(), 1);

        // A remote edit in upload-only mode must still be overwritten by local.
        let mut remote_changed = remote_file("b.txt", "remote edit", "e3");
        remote_changed.hash = None;
        let (local, remote, base) = maps(
            vec![local_file("b.txt", "same")],
            vec![remote_changed],
            vec![base_file("b.txt", "same", "e2")],
        );
        let plan = plan_sync_with_options(
            &local,
            &remote,
            &base,
            "nas",
            "T",
            &PlanOptions {
                direction: SyncDirection::UploadOnly,
                delete_remote_missing_local: false,
                delete_local_missing_remote: false,
            },
        );
        assert_eq!(
            plan.ops,
            vec![SyncOp::Upload {
                path: "b.txt".into()
            }]
        );
    }

    #[test]
    fn upload_direction_never_deletes_local_entries() {
        let (local, remote, base) = maps(
            vec![],
            vec![remote_file("only-remote.txt", "remote", "e1")],
            vec![base_file("only-remote.txt", "remote", "e1")],
        );
        let plan = plan_sync_with_options(
            &local,
            &remote,
            &base,
            "nas",
            "T",
            &PlanOptions {
                direction: SyncDirection::UploadOnly,
                delete_remote_missing_local: false,
                delete_local_missing_remote: true,
            },
        );
        assert!(plan.ops.is_empty());
    }
}
