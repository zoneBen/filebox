//! Sync target registry, credentials, runtime status and background worker scheduler.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use filebox_core::config::AppPaths;
use filebox_core::repo::temp::write_atomic;
use filebox_ipc::events::{ConflictEvent, SyncEvent, EVENT_CONFLICT, EVENT_SYNC};
use filebox_ipc::methods::{
    ConflictRecordInfo, SyncProgress, SyncRunState, SyncStatusInfo, SyncSummaryInfo,
    SyncTargetAddParams, SyncTargetInfo, SyncTargetPatch, SyncTargetTestResult,
};
use filebox_mount::{PathChanged, VfsEventSink};
use filebox_sync::transfer::unix_to_rfc3339;
use filebox_sync::{
    EngineConfig, EngineEvent, ExcludeRules, FtpBackend, FtpConfig, RemoteBackend, SftpBackend,
    SftpConfig, SyncDirection, SyncEngine, SyncError, SyncObserver, SyncStore, WebDavBackend,
    WebDavConfig,
};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::error::DaemonError;
use crate::events::EventBus;
use crate::state::AppState;

fn default_true() -> bool {
    true
}

fn default_interval() -> u64 {
    300
}

fn default_policy() -> String {
    "keep_both".to_string()
}

fn default_direction() -> String {
    "bidirectional".to_string()
}

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

fn rfc3339_after(duration: Duration) -> String {
    (OffsetDateTime::now_utc() + time::Duration::seconds_f64(duration.as_secs_f64()))
        .format(&Rfc3339)
        .unwrap_or_else(|_| now_rfc3339())
}

fn new_target_id() -> String {
    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Persisted sync target configuration (contains no secrets).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncTargetRecord {
    pub id: String,
    pub vault_id: String,
    pub name: String,
    pub backend: String,
    #[serde(default)]
    pub root: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub auto_sync: bool,
    #[serde(default = "default_interval")]
    pub interval_secs: u64,
    #[serde(default = "default_policy")]
    pub conflict_policy: String,
    #[serde(default = "default_direction")]
    pub direction: String,
    #[serde(default)]
    pub delete_remote_missing_local: bool,
    #[serde(default)]
    pub delete_local_missing_remote: bool,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub config: Value,
}

impl SyncTargetRecord {
    fn direction(&self) -> SyncDirection {
        match self.direction.as_str() {
            "upload" => SyncDirection::UploadOnly,
            "download" => SyncDirection::DownloadOnly,
            _ => SyncDirection::Bidirectional,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyncTargetsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    targets: Vec<SyncTargetRecord>,
}

fn default_version() -> u32 {
    1
}

impl Default for SyncTargetsFile {
    fn default() -> Self {
        Self {
            version: 1,
            targets: Vec::new(),
        }
    }
}

impl SyncTargetsFile {
    fn path(paths: &AppPaths) -> std::path::PathBuf {
        paths.config_dir().join("sync_targets.json")
    }

    fn load_or_default(paths: &AppPaths) -> Result<Self, DaemonError> {
        let path = Self::path(paths);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|err| {
                DaemonError::Config(format!("sync_targets.json is malformed: {err}"))
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(DaemonError::Io(err)),
        }
    }

    fn save(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| DaemonError::Config(format!("failed to serialize targets: {err}")))?;
        write_atomic(&Self::path(paths), text.as_bytes())?;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CredentialsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    credentials: HashMap<String, Value>,
}

impl CredentialsFile {
    fn path(paths: &AppPaths) -> std::path::PathBuf {
        paths.data_dir().join("credentials.json")
    }

    fn load_or_default(paths: &AppPaths) -> Result<Self, DaemonError> {
        let path = Self::path(paths);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|err| {
                DaemonError::Config(format!("credentials.json is malformed: {err}"))
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                version: 1,
                credentials: HashMap::new(),
            }),
            Err(err) => Err(DaemonError::Io(err)),
        }
    }

    fn save(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        let text = serde_json::to_string_pretty(self).map_err(|err| {
            DaemonError::Config(format!("failed to serialize credentials: {err}"))
        })?;
        write_atomic(&Self::path(paths), text.as_bytes())?;
        Ok(())
    }
}

#[derive(Debug)]
enum WorkerCommand {
    Run,
    LocalChange,
    Pause,
    Resume,
    Stop,
}

/// Sync configuration, status and worker handles held by `AppState`.
pub struct SyncManager {
    targets: Vec<SyncTargetRecord>,
    credentials: HashMap<String, Value>,
    statuses: HashMap<String, Arc<Mutex<SyncStatusInfo>>>,
    triggers: HashMap<String, mpsc::UnboundedSender<WorkerCommand>>,
    workers: HashMap<String, JoinHandle<()>>,
    started: bool,
}

impl SyncManager {
    /// Load targets and credentials from disk.
    pub fn load(paths: &AppPaths) -> Result<Self, DaemonError> {
        let targets = SyncTargetsFile::load_or_default(paths)?.targets;
        let credentials = CredentialsFile::load_or_default(paths)?.credentials;
        Ok(Self {
            targets,
            credentials,
            statuses: HashMap::new(),
            triggers: HashMap::new(),
            workers: HashMap::new(),
            started: false,
        })
    }

    fn save_targets(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        SyncTargetsFile {
            version: 1,
            targets: self.targets.clone(),
        }
        .save(paths)
    }

    fn save_credentials(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        CredentialsFile {
            version: 1,
            credentials: self.credentials.clone(),
        }
        .save(paths)
    }

    fn default_status(record: &SyncTargetRecord) -> SyncStatusInfo {
        SyncStatusInfo {
            target_id: record.id.clone(),
            vault_id: record.vault_id.clone(),
            state: SyncRunState::Idle,
            phase: None,
            progress: None,
            result: None,
            error: None,
            last_sync_at: None,
            next_planned_at: None,
            paused: false,
            running: false,
        }
    }

    fn ensure_status(&mut self, record: &SyncTargetRecord) -> Arc<Mutex<SyncStatusInfo>> {
        self.statuses
            .entry(record.id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(Self::default_status(record))))
            .clone()
    }

    fn status_snapshot(&mut self, record: &SyncTargetRecord) -> SyncStatusInfo {
        let status = self.ensure_status(record);
        let snapshot = status.lock().unwrap_or_else(|e| e.into_inner()).clone();
        snapshot
    }

    /// All targets optionally filtered by vault.
    pub fn list_targets(&mut self, vault_id: Option<&str>) -> Vec<SyncTargetInfo> {
        let records: Vec<SyncTargetRecord> = self
            .targets
            .iter()
            .filter(|record| vault_id.map(|id| record.vault_id == id).unwrap_or(true))
            .cloned()
            .collect();
        let mut out = Vec::new();
        for record in records {
            let status = self.status_snapshot(&record);
            let has_secret = self
                .credentials
                .get(&record.id)
                .map(|value| !value.is_null())
                .unwrap_or(false);
            out.push(SyncTargetInfo {
                id: record.id.clone(),
                vault_id: record.vault_id.clone(),
                name: record.name.clone(),
                backend: record.backend.clone(),
                root: record.root.clone(),
                enabled: record.enabled,
                auto_sync: record.auto_sync,
                interval_secs: record.interval_secs,
                conflict_policy: record.conflict_policy.clone(),
                direction: record.direction.clone(),
                delete_remote_missing_local: record.delete_remote_missing_local,
                delete_local_missing_remote: record.delete_local_missing_remote,
                exclude: record.exclude.clone(),
                config: record.config.clone(),
                has_secret,
                status,
            });
        }
        out
    }

    /// Status for one target.
    pub fn status(&mut self, target_id: &str) -> Result<SyncStatusInfo, DaemonError> {
        let record = self
            .targets
            .iter()
            .find(|record| record.id == target_id)
            .cloned()
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))?;
        Ok(self.status_snapshot(&record))
    }

    /// Add a target and its credentials.
    pub fn add_target(
        &mut self,
        paths: &AppPaths,
        params: SyncTargetAddParams,
    ) -> Result<SyncTargetRecord, DaemonError> {
        let name = params.name.trim().to_string();
        if name.is_empty() {
            return Err(DaemonError::InvalidParams(
                "target name must not be empty".to_string(),
            ));
        }
        let record_id = new_target_id();
        let record = SyncTargetRecord {
            id: record_id.clone(),
            vault_id: params.vault_id,
            name,
            backend: params.backend,
            root: params.root.trim().to_string(),
            enabled: params.options.enabled,
            auto_sync: params.options.auto_sync,
            interval_secs: params.options.interval_secs,
            conflict_policy: if params.options.conflict_policy.trim().is_empty() {
                "keep_both".to_string()
            } else {
                params.options.conflict_policy
            },
            direction: if params.options.direction.trim().is_empty() {
                "bidirectional".to_string()
            } else {
                params.options.direction
            },
            delete_remote_missing_local: params.options.delete_remote_missing_local,
            delete_local_missing_remote: params.options.delete_local_missing_remote,
            exclude: params.options.exclude,
            config: if params.config.is_null() {
                json!({})
            } else {
                params.config
            },
        };
        if record.conflict_policy != "keep_both" {
            return Err(DaemonError::InvalidParams(
                "conflict_policy must be keep_both in v1".to_string(),
            ));
        }
        validate_direction(&record.direction)?;
        if !record.config.is_object() {
            return Err(DaemonError::InvalidParams(
                "config must be a JSON object".to_string(),
            ));
        }
        let secrets = if params.secrets.is_null() {
            json!({})
        } else {
            params.secrets
        };
        validate_backend_config(&record, &secrets)?;
        self.targets.push(record.clone());
        self.credentials.insert(record.id.clone(), secrets);
        if let Err(err) = self.save_targets(paths) {
            self.targets.pop();
            self.credentials.remove(&record.id);
            return Err(err);
        }
        if let Err(err) = self.save_credentials(paths) {
            self.targets.retain(|item| item.id != record.id);
            self.credentials.remove(&record.id);
            let _ = self.save_targets(paths);
            return Err(err);
        }
        self.ensure_status(&record);
        Ok(record)
    }

    /// Update a target's non-secret options and optionally its secrets.
    pub fn update_target(
        &mut self,
        paths: &AppPaths,
        target_id: &str,
        patch: SyncTargetPatch,
    ) -> Result<SyncTargetRecord, DaemonError> {
        let index = self
            .targets
            .iter()
            .position(|record| record.id == target_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))?;
        let previous = self.targets[index].clone();
        let previous_secret = self.credentials.get(target_id).cloned();
        let mut candidate = previous.clone();
        if let Some(name) = patch.name {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() {
                return Err(DaemonError::InvalidParams(
                    "target name must not be empty".to_string(),
                ));
            }
            candidate.name = trimmed;
        }
        if let Some(backend) = patch.backend {
            candidate.backend = backend;
        }
        if let Some(root) = patch.root {
            candidate.root = root.trim().to_string();
        }
        if let Some(config) = patch.config {
            if !config.is_object() {
                return Err(DaemonError::InvalidParams(
                    "config must be a JSON object".to_string(),
                ));
            }
            candidate.config = config;
        }
        if let Some(enabled) = patch.enabled {
            candidate.enabled = enabled;
        }
        if let Some(auto_sync) = patch.auto_sync {
            candidate.auto_sync = auto_sync;
        }
        if let Some(interval_secs) = patch.interval_secs {
            candidate.interval_secs = interval_secs;
        }
        if let Some(policy) = patch.conflict_policy {
            if policy != "keep_both" {
                return Err(DaemonError::InvalidParams(
                    "conflict_policy must be keep_both in v1".to_string(),
                ));
            }
            candidate.conflict_policy = policy;
        }
        if let Some(direction) = patch.direction {
            validate_direction(&direction)?;
            candidate.direction = direction;
        }
        if let Some(flag) = patch.delete_remote_missing_local {
            candidate.delete_remote_missing_local = flag;
        }
        if let Some(flag) = patch.delete_local_missing_remote {
            candidate.delete_local_missing_remote = flag;
        }
        if let Some(exclude) = patch.exclude {
            candidate.exclude = exclude;
        }
        let secret = match patch.secrets.as_ref() {
            Some(value) if !value.is_null() => {
                if !value.is_object() {
                    return Err(DaemonError::InvalidParams(
                        "secrets must be a JSON object".to_string(),
                    ));
                }
                value.clone()
            }
            _ => previous_secret.clone().unwrap_or_else(|| json!({})),
        };
        validate_backend_config(&candidate, &secret)?;
        self.targets[index] = candidate.clone();
        if let Some(secrets) = patch.secrets {
            if !secrets.is_null() {
                self.credentials.insert(target_id.to_string(), secrets);
            }
        }
        if let Err(err) = self.save_targets(paths) {
            self.targets[index] = previous;
            if let Some(secret) = previous_secret {
                self.credentials.insert(target_id.to_string(), secret);
            }
            return Err(err);
        }
        if let Err(err) = self.save_credentials(paths) {
            self.targets[index] = previous;
            if let Some(secret) = previous_secret {
                self.credentials.insert(target_id.to_string(), secret);
            }
            let _ = self.save_targets(paths);
            return Err(err);
        }
        self.statuses
            .entry(candidate.id.clone())
            .or_insert_with(|| Arc::new(Mutex::new(Self::default_status(&candidate))));
        Ok(candidate)
    }

    /// Remove a target, its credentials, optional state DB and worker.
    pub fn remove_target(
        &mut self,
        paths: &AppPaths,
        target_id: &str,
        delete_state_db: bool,
    ) -> Result<(), DaemonError> {
        let index = self
            .targets
            .iter()
            .position(|record| record.id == target_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))?;
        let record = self.targets[index].clone();
        if let Some(tx) = self.triggers.remove(target_id) {
            let _ = tx.send(WorkerCommand::Stop);
        }
        if let Some(handle) = self.workers.remove(target_id) {
            handle.abort();
        }
        self.targets.remove(index);
        self.credentials.remove(target_id);
        self.statuses.remove(target_id);
        self.save_targets(paths)?;
        self.save_credentials(paths)?;
        if delete_state_db {
            let _ = try_remove_state_db(paths, &record.vault_id, target_id);
        }
        Ok(())
    }

    /// Whether any sync target references `vault_id`.
    pub fn has_targets_for_vault(&self, vault_id: &str) -> bool {
        self.targets
            .iter()
            .any(|record| record.vault_id == vault_id)
    }

    /// Trigger a manual run for a target (queues if already running).
    pub fn trigger_run(&self, target_id: &str) -> Result<(), DaemonError> {
        let exists = self.targets.iter().any(|record| record.id == target_id);
        if !exists {
            return Err(DaemonError::business("NOT_FOUND", "sync target not found"));
        }
        if let Some(tx) = self.triggers.get(target_id) {
            let _ = tx.send(WorkerCommand::Run);
        }
        let record = self
            .targets
            .iter()
            .find(|record| record.id == target_id)
            .cloned();
        if let Some(status) = self.statuses.get(target_id) {
            if let Ok(mut status) = status.lock() {
                if !status.running {
                    status.state = SyncRunState::Queued;
                }
            }
        }
        let _ = record;
        Ok(())
    }

    /// Pause or resume automatic syncing.
    pub fn set_paused(&mut self, target_id: &str, paused: bool) -> Result<(), DaemonError> {
        let record = self
            .targets
            .iter()
            .find(|record| record.id == target_id)
            .cloned()
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))?;
        let status = self.ensure_status(&record);
        status.lock().unwrap_or_else(|e| e.into_inner()).paused = paused;
        if let Some(tx) = self.triggers.get(target_id) {
            let _ = tx.send(if paused {
                WorkerCommand::Pause
            } else {
                WorkerCommand::Resume
            });
        }
        Ok(())
    }

    /// Notify targets of a vault about local filesystem changes (debounced).
    pub fn notify_local_change(&self, vault_id: &str) {
        for record in &self.targets {
            if record.vault_id == vault_id && record.enabled && record.auto_sync {
                if let Some(tx) = self.triggers.get(&record.id) {
                    let _ = tx.send(WorkerCommand::LocalChange);
                }
            }
        }
    }

    /// Build a backend for a target using stored credentials.
    pub fn backend_for(&self, target_id: &str) -> Result<Arc<dyn RemoteBackend>, DaemonError> {
        let record = self
            .targets
            .iter()
            .find(|record| record.id == target_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))?;
        let secret = self
            .credentials
            .get(target_id)
            .cloned()
            .unwrap_or(Value::Null);
        build_backend(record, &secret)
            .map_err(|message| DaemonError::business("SYNC_CONFIG_ERROR", message))
    }

    fn target_clone(&self, target_id: &str) -> Option<SyncTargetRecord> {
        self.targets
            .iter()
            .find(|record| record.id == target_id)
            .cloned()
    }

    /// Vault id owning a target.
    pub fn target_vault_id(&self, target_id: &str) -> Option<String> {
        self.targets
            .iter()
            .find(|record| record.id == target_id)
            .map(|record| record.vault_id.clone())
    }
}

fn validate_direction(direction: &str) -> Result<(), DaemonError> {
    match direction {
        "bidirectional" | "upload" | "download" => Ok(()),
        _ => Err(DaemonError::InvalidParams(
            "direction must be bidirectional, upload or download".to_string(),
        )),
    }
}

fn config_host_port(config: &Value, default_port: u16) -> Result<(String, u16), String> {
    let host = config
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .ok_or_else(|| "config.host is required".to_string())?
        .to_string();
    let port = match config.get("port") {
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .ok_or_else(|| "config.port is out of range".to_string())?,
        Some(Value::String(text)) if !text.trim().is_empty() => text
            .trim()
            .parse::<u16>()
            .map_err(|_| "config.port is invalid".to_string())?,
        _ => default_port,
    };
    Ok((host, port))
}

/// Build a backend from a record and secrets (also used for validation).
fn build_backend(
    record: &SyncTargetRecord,
    secret: &Value,
) -> Result<Arc<dyn RemoteBackend>, String> {
    match record.backend.as_str() {
        "webdav" => {
            let url = record
                .config
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .ok_or_else(|| "config.url is required".to_string())?
                .to_string();
            let allow_insecure_http = record
                .config
                .get("allow_insecure_http")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let username = record
                .config
                .get("username")
                .and_then(Value::as_str)
                .map(str::to_string);
            let password = match secret.get("password").and_then(Value::as_str) {
                Some(password) => Some(password.to_string()),
                None if username.is_none() => None,
                None => return Err("secret password is required for WebDAV".to_string()),
            };
            let backend = WebDavBackend::new(
                record.id.clone(),
                record.name.clone(),
                WebDavConfig {
                    base_url: url,
                    root: record.root.clone(),
                    username,
                    password,
                    allow_insecure_http,
                },
            )
            .map_err(|err| err.to_string())?;
            Ok(Arc::new(backend))
        }
        "ftp" => {
            let (host, port) = config_host_port(&record.config, 21)?;
            let username = record
                .config
                .get("username")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or("anonymous")
                .to_string();
            let password = secret
                .get("password")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let backend = FtpBackend::new(
                record.id.clone(),
                record.name.clone(),
                FtpConfig {
                    host,
                    port,
                    username,
                    password,
                    root: record.root.clone(),
                },
            )
            .map_err(|err| err.to_string())?;
            Ok(Arc::new(backend))
        }
        "sftp" => {
            let (host, port) = config_host_port(&record.config, 22)?;
            let username = record
                .config
                .get("username")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| "config.username is required for SFTP".to_string())?
                .to_string();
            let password = secret
                .get("password")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| "secret password is required for SFTP".to_string())?
                .to_string();
            let backend = SftpBackend::new(
                record.id.clone(),
                record.name.clone(),
                SftpConfig {
                    host,
                    port,
                    username,
                    password,
                    root: record.root.clone(),
                },
            )
            .map_err(|err| err.to_string())?;
            Ok(Arc::new(backend))
        }
        other => Err(format!(
            "unsupported sync backend '{other}' (expected webdav, ftp or sftp)"
        )),
    }
}

fn validate_backend_config(record: &SyncTargetRecord, secret: &Value) -> Result<(), DaemonError> {
    if !secret.is_object() {
        return Err(DaemonError::InvalidParams(
            "secrets must be a JSON object".to_string(),
        ));
    }
    build_backend(record, secret)
        .map(|_| ())
        .map_err(|message| {
            DaemonError::InvalidParams(format!("invalid sync target configuration: {message}"))
        })
}

/// Path of one target's SQLite state database.
pub fn state_db_path(paths: &AppPaths, vault_id: &str, target_id: &str) -> std::path::PathBuf {
    paths
        .data_dir()
        .join("sync")
        .join(vault_id)
        .join(format!("{target_id}.db"))
}

fn try_remove_state_db(paths: &AppPaths, vault_id: &str, target_id: &str) -> bool {
    let db_path = state_db_path(paths, vault_id, target_id);
    let targets = [
        db_path.clone(),
        db_path.with_extension("db-wal"),
        db_path.with_extension("db-shm"),
    ];
    let mut all_removed = true;
    for path in &targets {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => all_removed = false,
        }
    }
    all_removed
}

/// Remove a target's state DB files, retrying briefly while an aborted sync
/// worker releases SQLite/WAL handles (notably on Windows).
pub fn remove_state_db_with_retry(
    paths: &AppPaths,
    vault_id: &str,
    target_id: &str,
) -> Result<(), DaemonError> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if try_remove_state_db(paths, vault_id, target_id) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let db_path = state_db_path(paths, vault_id, target_id);
            return Err(DaemonError::Io(std::io::Error::other(format!(
                "failed to delete sync state database {} (still in use)",
                db_path.display()
            ))));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Map a sync error into a daemon RPC error.
pub fn map_sync_error(err: SyncError) -> DaemonError {
    match err {
        SyncError::Auth(message) => DaemonError::business("SYNC_AUTH_FAILED", message),
        SyncError::NotFound(message) => DaemonError::business("NOT_FOUND", message),
        SyncError::Conflict(message) => DaemonError::business("SYNC_CONFLICT", message),
        SyncError::Config(message) | SyncError::InvalidPath(message) => {
            DaemonError::InvalidParams(message)
        }
        other => DaemonError::business("SYNC_FAILED", other.to_string()),
    }
}

/// Read conflict records from a target's state DB.
pub fn list_conflicts(
    paths: &AppPaths,
    target_id: &str,
    vault_id: &str,
) -> Result<Vec<ConflictRecordInfo>, DaemonError> {
    let store =
        SyncStore::open(&state_db_path(paths, vault_id, target_id)).map_err(map_sync_error)?;
    let records = store.list_conflicts().map_err(map_sync_error)?;
    Ok(records
        .into_iter()
        .map(|record| ConflictRecordInfo {
            id: record.id,
            rel_path: record.rel_path,
            conflict_path: record.conflict_path,
            detected_at: unix_to_rfc3339(record.detected_at),
            resolved_at: record.resolved_at.map(unix_to_rfc3339),
            local_kept: record.local_kept,
        })
        .collect())
}

/// Observer publishing engine progress to the daemon event bus and runtime status.
struct DaemonObserver {
    events: EventBus,
    target_id: String,
    status: Arc<Mutex<SyncStatusInfo>>,
}

impl SyncObserver for DaemonObserver {
    fn on_event(&self, event: &EngineEvent) {
        match event {
            EngineEvent::Phase { phase, progress } => {
                {
                    let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
                    status.phase = Some(phase.clone());
                    status.progress = progress.as_ref().map(|progress| SyncProgress {
                        done: progress.done,
                        total: progress.total,
                        current: progress.current.clone(),
                    });
                }
                let payload = SyncEvent {
                    target_id: self.target_id.clone(),
                    phase: phase.clone(),
                    progress: progress.as_ref().map(|progress| {
                        json!({
                            "done": progress.done,
                            "total": progress.total,
                            "current": progress.current,
                        })
                    }),
                    result: None,
                    error: None,
                };
                self.events.publish(EVENT_SYNC, &payload);
            }
            EngineEvent::Conflict {
                rel_path,
                conflict_path,
            } => {
                self.events.publish(
                    EVENT_CONFLICT,
                    &ConflictEvent {
                        target_id: self.target_id.clone(),
                        rel_path: rel_path.clone(),
                        conflict_path: conflict_path.clone(),
                    },
                );
            }
        }
    }
}

fn summary_to_info(summary: filebox_sync::SyncSummary) -> SyncSummaryInfo {
    SyncSummaryInfo {
        uploaded: summary.uploaded,
        downloaded: summary.downloaded,
        deleted: summary.deleted,
        conflicts: summary.conflicts,
        errors: summary.errors,
        scanned_local: summary.scanned_local,
        scanned_remote: summary.scanned_remote,
        started_at: summary.started_at,
        finished_at: summary.finished_at,
    }
}

fn mark_failed(
    status: &Arc<Mutex<SyncStatusInfo>>,
    events: &EventBus,
    target_id: &str,
    message: &str,
) {
    {
        let mut guard = status.lock().unwrap_or_else(|e| e.into_inner());
        guard.state = SyncRunState::Error;
        guard.running = false;
        guard.phase = Some("failed".to_string());
        guard.progress = None;
        guard.error = Some(message.to_string());
    }
    events.publish(
        EVENT_SYNC,
        &SyncEvent {
            target_id: target_id.to_string(),
            phase: "failed".to_string(),
            progress: None,
            result: None,
            error: Some(message.to_string()),
        },
    );
}

async fn run_target_once(
    state: Arc<AppState>,
    target_id: &str,
    status: Arc<Mutex<SyncStatusInfo>>,
) -> Result<(), String> {
    let events = state.events().clone();
    let record = {
        let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        match manager.target_clone(target_id) {
            Some(record) => record,
            None => return Ok(()),
        }
    };
    let secret = {
        let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        manager
            .credentials
            .get(target_id)
            .cloned()
            .unwrap_or(Value::Null)
    };
    let storage_path = {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        match vaults.record(&record.vault_id) {
            Some(vault) => std::path::PathBuf::from(&vault.storage_path),
            None => {
                let message = "vault not found for sync target".to_string();
                mark_failed(&status, &events, target_id, &message);
                return Err(message);
            }
        }
    };
    let backend = match build_backend(&record, &secret) {
        Ok(backend) => backend,
        Err(message) => {
            mark_failed(&status, &events, target_id, &message);
            return Err(message);
        }
    };
    let db_path = state_db_path(state.paths(), &record.vault_id, target_id);
    let store = match SyncStore::open(&db_path) {
        Ok(store) => Arc::new(store),
        Err(err) => {
            let message = err.to_string();
            mark_failed(&status, &events, target_id, &message);
            return Err(message);
        }
    };
    let config = EngineConfig {
        vault_id: record.vault_id.clone(),
        vault_root: storage_path,
        target_id: record.id.clone(),
        target_name: record.name.clone(),
        remote_root: record.root.clone(),
        exclude: ExcludeRules::new(record.exclude.clone()),
        direction: record.direction(),
        delete_remote_missing_local: record.delete_remote_missing_local,
        delete_local_missing_remote: record.delete_local_missing_remote,
        retries: 3,
        retry_base_delay: Duration::from_millis(200),
    };
    let engine = SyncEngine::new(config, backend, store);
    let observer = DaemonObserver {
        events: events.clone(),
        target_id: target_id.to_string(),
        status: status.clone(),
    };
    match engine.run_once(Some(&observer)).await {
        Ok(summary) => {
            let info = summary_to_info(summary);
            {
                let mut guard = status.lock().unwrap_or_else(|e| e.into_inner());
                guard.state = SyncRunState::Idle;
                guard.running = false;
                guard.phase = Some("completed".to_string());
                guard.progress = None;
                guard.error = None;
                guard.last_sync_at = Some(info.finished_at.clone());
                guard.result = Some(info.clone());
            }
            events.publish(
                EVENT_SYNC,
                &SyncEvent {
                    target_id: target_id.to_string(),
                    phase: "completed".to_string(),
                    progress: None,
                    result: Some(serde_json::to_value(&info).unwrap_or(Value::Null)),
                    error: None,
                },
            );
            Ok(())
        }
        Err(err) => {
            let message = err.to_string();
            tracing::warn!(target_id = target_id, error = %message, "sync round failed");
            mark_failed(&status, &events, target_id, &message);
            Err(message)
        }
    }
}

async fn worker_loop(
    state: Weak<AppState>,
    target_id: String,
    status: Arc<Mutex<SyncStatusInfo>>,
    mut rx: mpsc::UnboundedReceiver<WorkerCommand>,
) {
    let mut paused = status.lock().unwrap_or_else(|e| e.into_inner()).paused;
    let mut pending_run = false;
    let mut debounce: Option<Instant> = None;
    let mut next_interval: Option<Instant> = None;
    let mut schedule_initialized = false;
    loop {
        tokio::select! {
            command = rx.recv() => {
                match command {
                    Some(WorkerCommand::Stop) | None => break,
                    Some(WorkerCommand::Run) => pending_run = true,
                    Some(WorkerCommand::LocalChange) => {
                        debounce = Some(Instant::now() + Duration::from_secs(3));
                    }
                    Some(WorkerCommand::Pause) => {
                        paused = true;
                        status.lock().unwrap_or_else(|e| e.into_inner()).paused = true;
                    }
                    Some(WorkerCommand::Resume) => {
                        paused = false;
                        status.lock().unwrap_or_else(|e| e.into_inner()).paused = false;
                        pending_run = true;
                    }
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
        let Some(state_arc) = state.upgrade() else {
            break;
        };
        let schedule = {
            let manager = state_arc.sync.lock().unwrap_or_else(|e| e.into_inner());
            manager
                .targets
                .iter()
                .find(|record| record.id == target_id)
                .map(|record| (record.enabled, record.auto_sync, record.interval_secs))
        };
        let Some((enabled, auto_sync, interval_secs)) = schedule else {
            break;
        };
        if !schedule_initialized {
            schedule_initialized = true;
            if enabled && auto_sync && interval_secs > 0 && !paused {
                next_interval = Some(Instant::now() + Duration::from_secs(interval_secs));
                status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .next_planned_at = Some(rfc3339_after(Duration::from_secs(interval_secs)));
            }
        }
        let now = Instant::now();
        let debounce_due = debounce.is_some_and(|at| now >= at) && enabled && !paused;
        let interval_due = next_interval.is_some_and(|at| now >= at)
            && enabled
            && auto_sync
            && interval_secs > 0
            && !paused;
        if pending_run || debounce_due || interval_due {
            pending_run = false;
            debounce = None;
            if enabled && auto_sync && interval_secs > 0 {
                next_interval = Some(now + Duration::from_secs(interval_secs));
                status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .next_planned_at = Some(rfc3339_after(Duration::from_secs(interval_secs)));
            } else {
                next_interval = None;
                status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .next_planned_at = None;
            }
            {
                let mut guard = status.lock().unwrap_or_else(|e| e.into_inner());
                guard.state = SyncRunState::Running;
                guard.running = true;
                guard.phase = Some("starting".to_string());
                guard.progress = None;
                guard.error = None;
            }
            let _ = run_target_once(state_arc.clone(), &target_id, status.clone()).await;
            {
                let guard = status.lock().unwrap_or_else(|e| e.into_inner());
                if guard.running {
                    // Defensive: run_target_once already cleared running.
                    drop(guard);
                    status.lock().unwrap_or_else(|e| e.into_inner()).running = false;
                }
            }
            // Merge any triggers queued during the run into one follow-up.
            while let Ok(command) = rx.try_recv() {
                match command {
                    WorkerCommand::Run => pending_run = true,
                    WorkerCommand::LocalChange => {
                        debounce = Some(Instant::now() + Duration::from_secs(3));
                    }
                    WorkerCommand::Pause => {
                        paused = true;
                        status.lock().unwrap_or_else(|e| e.into_inner()).paused = true;
                    }
                    WorkerCommand::Resume => {
                        paused = false;
                        status.lock().unwrap_or_else(|e| e.into_inner()).paused = false;
                    }
                    WorkerCommand::Stop => return,
                }
            }
        }
    }
}

fn spawn_worker_locked(
    manager: &mut SyncManager,
    state: &Arc<AppState>,
    record: &SyncTargetRecord,
) {
    let Some(runtime) = state.runtime_handle() else {
        return;
    };
    if manager.workers.contains_key(&record.id) && manager.triggers.contains_key(&record.id) {
        return;
    }
    let status = manager.ensure_status(record);
    let (tx, rx) = mpsc::unbounded_channel();
    let weak = Arc::downgrade(state);
    let target_id = record.id.clone();
    let handle = runtime.spawn(worker_loop(weak, target_id.clone(), status, rx));
    manager.triggers.insert(record.id.clone(), tx);
    manager.workers.insert(record.id.clone(), handle);
}

/// Start background workers for all persisted targets.
pub fn start_workers(state: &Arc<AppState>) {
    if state.runtime_handle().is_none() {
        return;
    }
    let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    manager.started = true;
    let records = manager.targets.clone();
    for record in records {
        spawn_worker_locked(&mut manager, state, &record);
    }
}

/// Ensure a worker exists for a target (after adding a target dynamically).
pub fn ensure_worker(state: &Arc<AppState>, target_id: &str) {
    let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    if !manager.started {
        return;
    }
    let Some(record) = manager.target_clone(target_id) else {
        return;
    };
    spawn_worker_locked(&mut manager, state, &record);
}

/// Stop all workers during daemon shutdown.
pub fn stop_workers(state: &AppState) {
    let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    for (_, tx) in manager.triggers.drain() {
        let _ = tx.send(WorkerCommand::Stop);
    }
    for (_, handle) in manager.workers.drain() {
        handle.abort();
    }
    manager.started = false;
}

/// VFS event sink forwarding mount changes to sync workers (debounced).
pub struct DaemonVfsSink {
    pub state: Weak<AppState>,
    pub vault_id: String,
}

impl VfsEventSink for DaemonVfsSink {
    fn on_path_changed(&self, _event: &PathChanged) {
        if let Some(state) = self.state.upgrade() {
            let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
            manager.notify_local_change(&self.vault_id);
        }
    }
}

/// Build a backend for `target_id` (used by `sync.target.test` handler).
pub fn backend_for_target(
    state: &Arc<AppState>,
    target_id: &str,
) -> Result<Arc<dyn RemoteBackend>, DaemonError> {
    let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    manager.backend_for(target_id)
}

/// Format a sync target test result from a ping future.
pub async fn run_ping(backend: Arc<dyn RemoteBackend>) -> SyncTargetTestResult {
    let started = Instant::now();
    match backend.ping().await {
        Ok(()) => SyncTargetTestResult {
            ok: true,
            latency_ms: started.elapsed().as_millis() as u64,
            message: None,
        },
        Err(err) => SyncTargetTestResult {
            ok: false,
            latency_ms: started.elapsed().as_millis() as u64,
            message: Some(err.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filebox_ipc::methods::SyncTargetOptions;

    fn fast_paths() -> (tempfile::TempDir, AppPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        paths.create_dirs().unwrap();
        (tmp, paths)
    }

    #[test]
    fn target_crud_persists_registry_and_private_credentials() {
        let (_tmp, paths) = fast_paths();
        let mut manager = SyncManager::load(&paths).unwrap();
        let record = manager
            .add_target(
                &paths,
                SyncTargetAddParams {
                    vault_id: "v1".into(),
                    name: "My NAS".into(),
                    backend: "webdav".into(),
                    root: "/filebox".into(),
                    config: json!({"url": "https://nas.example.com/dav", "username": "u"}),
                    secrets: json!({"password": "secret"}),
                    options: SyncTargetOptions::default(),
                },
            )
            .unwrap();
        assert_eq!(record.id.len(), 16);
        assert!(SyncTargetsFile::path(&paths).is_file());
        assert!(CredentialsFile::path(&paths).is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(CredentialsFile::path(&paths))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        let reloaded = SyncManager::load(&paths).unwrap();
        assert_eq!(reloaded.targets.len(), 1);
        assert!(reloaded.targets[0].config.get("password").is_none());

        let updated = manager
            .update_target(
                &paths,
                &record.id,
                SyncTargetPatch {
                    name: Some("New NAS".into()),
                    interval_secs: Some(60),
                    secrets: Some(json!({"password": "new-secret"})),
                    ..SyncTargetPatch::default()
                },
            )
            .unwrap();
        assert_eq!(updated.name, "New NAS");
        assert_eq!(updated.interval_secs, 60);
        let info = manager.list_targets(Some("v1"));
        assert_eq!(info.len(), 1);
        assert!(info[0].has_secret);
        assert_eq!(info[0].config.get("username").unwrap(), "u");
        assert!(info[0].config.get("password").is_none());

        manager.remove_target(&paths, &record.id, true).unwrap();
        assert!(manager.list_targets(None).is_empty());
        assert!(SyncManager::load(&paths).unwrap().targets.is_empty());
    }

    #[test]
    fn rejects_invalid_configs_and_secrets() {
        let (_tmp, paths) = fast_paths();
        let mut manager = SyncManager::load(&paths).unwrap();
        let base = SyncTargetAddParams {
            vault_id: "v1".into(),
            name: "NAS".into(),
            backend: "webdav".into(),
            root: String::new(),
            config: json!({"url": "http://remote.example.com/dav"}),
            secrets: json!({"password": "pw"}),
            options: SyncTargetOptions::default(),
        };
        assert!(manager.add_target(&paths, base.clone()).is_err());
        let mut missing_secret = base.clone();
        missing_secret.config = json!({"url": "https://remote.example.com/dav", "username": "u"});
        missing_secret.secrets = json!({});
        assert!(manager.add_target(&paths, missing_secret).is_err());
        let mut ftp = base.clone();
        ftp.backend = "ftp".into();
        ftp.config = json!({"host": "ftp.example.com", "port": 21, "username": "u"});
        ftp.secrets = json!({"password": "pw"});
        assert!(manager.add_target(&paths, ftp).is_ok());
        let mut sftp = base;
        sftp.backend = "sftp".into();
        sftp.config = json!({"host": "sftp.example.com", "username": "u"});
        sftp.secrets = json!({"password": "pw"});
        assert!(manager.add_target(&paths, sftp).is_ok());
    }

    #[test]
    fn maps_sync_errors_to_daemon_kinds() {
        assert_eq!(
            map_sync_error(SyncError::Auth("bad".into()))
                .to_rpc_error()
                .kind(),
            Some("SYNC_AUTH_FAILED")
        );
        assert_eq!(
            map_sync_error(SyncError::NotFound("missing".into()))
                .to_rpc_error()
                .kind(),
            Some("NOT_FOUND")
        );
        assert_eq!(
            map_sync_error(SyncError::Config("bad".into()))
                .to_rpc_error()
                .kind(),
            Some("INVALID_PARAMS")
        );
    }
}
