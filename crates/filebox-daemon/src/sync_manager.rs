//! Sync target registry, credentials, runtime status and background worker scheduler.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use filebox_core::config::AppPaths;
use filebox_core::repo::temp::write_atomic;
use filebox_ipc::events::{ConflictEvent, SyncEvent, EVENT_CONFLICT, EVENT_SYNC};
use filebox_ipc::methods::{
    ConflictRecordInfo, SyncAccountAddParams, SyncAccountInfo, SyncAccountPatch, SyncProgress,
    SyncRunState, SyncStatusInfo, SyncSummaryInfo, SyncTargetAddParams, SyncTargetInfo,
    SyncTargetPatch, SyncTargetTestResult,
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

/// Persisted sync account (backend endpoint and non-secret options).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncAccountRecord {
    pub id: String,
    pub name: String,
    pub backend: String,
    #[serde(default)]
    pub config: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SyncAccountsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    accounts: Vec<SyncAccountRecord>,
}

impl Default for SyncAccountsFile {
    fn default() -> Self {
        Self {
            version: 1,
            accounts: Vec::new(),
        }
    }
}

impl SyncAccountsFile {
    fn path(paths: &AppPaths) -> std::path::PathBuf {
        paths.config_dir().join("sync_accounts.json")
    }

    fn load_or_default(paths: &AppPaths) -> Result<Self, DaemonError> {
        let path = Self::path(paths);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|err| {
                DaemonError::Config(format!("sync_accounts.json is malformed: {err}"))
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(DaemonError::Io(err)),
        }
    }

    fn save(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| DaemonError::Config(format!("failed to serialize accounts: {err}")))?;
        write_atomic(&Self::path(paths), text.as_bytes())?;
        Ok(())
    }
}

/// Persisted sync target configuration (contains no secrets).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncTargetRecord {
    pub id: String,
    pub vault_id: String,
    pub name: String,
    /// Shared account providing backend endpoint and credentials.
    #[serde(default)]
    pub account_id: String,
    /// Legacy inline backend (only used when `account_id` is empty).
    #[serde(default)]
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
    pub daily_upload_limit_bytes: u64,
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

const KEYRING_SERVICE: &str = "filebox.sync";

/// Whether sync account credentials should be stored in the OS credential
/// manager instead of the fallback `credentials.json` file.
///
/// Test/temporary homes stay on the isolated file fallback so automated tests
/// never touch the real user keyring; production Windows installs use the
/// Windows Credential Manager. Unix services without an unlocked session use
/// the 0600 fallback file.
fn keyring_enabled(paths: &AppPaths) -> bool {
    if let Ok(value) = std::env::var("FILEBOX_KEYRING") {
        if value == "0" || value.eq_ignore_ascii_case("false") {
            return false;
        }
        if value == "1" || value.eq_ignore_ascii_case("true") {
            return cfg!(windows);
        }
    }
    if !cfg!(windows) {
        return false;
    }
    let root = paths.root();
    let temp = std::env::temp_dir();
    !root.starts_with(&temp)
}

#[cfg(windows)]
fn keyring_entry(account_id: &str) -> Result<keyring::Entry, keyring::Error> {
    keyring::Entry::new(KEYRING_SERVICE, account_id)
}

#[cfg(windows)]
fn keyring_read(account_id: &str) -> Result<Option<Value>, String> {
    match keyring_entry(account_id).and_then(|entry| entry.get_password()) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|err| format!("keyring credential is malformed: {err}")),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(format!("keyring read failed: {err}")),
    }
}

#[cfg(windows)]
fn keyring_write(account_id: &str, secret: &Value) -> Result<(), String> {
    let text = serde_json::to_string(secret).map_err(|err| err.to_string())?;
    keyring_entry(account_id)
        .and_then(|entry| entry.set_password(&text))
        .map_err(|err| format!("keyring write failed: {err}"))
}

#[cfg(windows)]
fn keyring_delete(account_id: &str) -> Result<(), String> {
    match keyring_entry(account_id).and_then(|entry| entry.delete_credential()) {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(format!("keyring delete failed: {err}")),
    }
}

#[cfg(not(windows))]
fn keyring_read(_account_id: &str) -> Result<Option<Value>, String> {
    Ok(None)
}

#[cfg(not(windows))]
fn keyring_write(_account_id: &str, _secret: &Value) -> Result<(), String> {
    Err("system keyring is only enabled on Windows".to_string())
}

#[cfg(not(windows))]
fn keyring_delete(_account_id: &str) -> Result<(), String> {
    Ok(())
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
    accounts: Vec<SyncAccountRecord>,
    targets: Vec<SyncTargetRecord>,
    /// Credentials keyed by account id.
    credentials: HashMap<String, Value>,
    statuses: HashMap<String, Arc<Mutex<SyncStatusInfo>>>,
    triggers: HashMap<String, mpsc::UnboundedSender<WorkerCommand>>,
    workers: HashMap<String, JoinHandle<()>>,
    started: bool,
}

fn migrate_legacy_accounts(
    accounts: &mut Vec<SyncAccountRecord>,
    targets: &mut [SyncTargetRecord],
    credentials: &mut HashMap<String, Value>,
) -> (bool, bool, bool) {
    let mut changed_accounts = false;
    let mut changed_targets = false;
    let mut changed_credentials = false;
    let mut by_fingerprint: HashMap<String, String> = HashMap::new();

    for target in targets.iter_mut() {
        let has_account = !target.account_id.is_empty()
            && accounts
                .iter()
                .any(|account| account.id == target.account_id);
        if has_account {
            // Clean up any leftover credential stored under the old target id.
            if credentials.remove(&target.id).is_some() {
                changed_credentials = true;
            }
            continue;
        }
        let legacy_secret = credentials.remove(&target.id);
        if legacy_secret.is_some() {
            changed_credentials = true;
        }
        let secret = legacy_secret
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let config = if target.config.is_object() {
            target.config.clone()
        } else {
            json!({})
        };
        let fingerprint = format!(
            "{}|{}|{}",
            target.backend,
            serde_json::to_string(&config).unwrap_or_default(),
            serde_json::to_string(&secret).unwrap_or_default()
        );
        let account_id = if let Some(existing) = by_fingerprint.get(&fingerprint) {
            existing.clone()
        } else if let Some(existing) = accounts.iter().find(|account| {
            account.backend == target.backend
                && account.config == config
                && credentials
                    .get(&account.id)
                    .map(|stored| stored == &secret)
                    .unwrap_or(false)
        }) {
            let id = existing.id.clone();
            by_fingerprint.insert(fingerprint, id.clone());
            id
        } else {
            let id = new_target_id();
            let account = SyncAccountRecord {
                id: id.clone(),
                name: target.name.clone(),
                backend: target.backend.clone(),
                config,
            };
            accounts.push(account);
            credentials.insert(id.clone(), secret);
            changed_accounts = true;
            changed_credentials = true;
            by_fingerprint.insert(fingerprint, id.clone());
            id
        };
        target.account_id = account_id;
        // The account now owns the endpoint config; drop the legacy copy so
        // later edits through the account update every target consistently.
        if target.config != json!({}) {
            target.config = json!({});
            changed_targets = true;
        }
    }
    (changed_accounts, changed_targets, changed_credentials)
}

impl SyncManager {
    /// Load accounts, targets and credentials from disk, migrating legacy
    /// target-embedded configs/secrets into shared accounts.
    pub fn load(paths: &AppPaths) -> Result<Self, DaemonError> {
        let mut targets = SyncTargetsFile::load_or_default(paths)?.targets;
        let mut accounts = SyncAccountsFile::load_or_default(paths)?.accounts;
        let mut credentials = CredentialsFile::load_or_default(paths)?.credentials;
        let (changed_accounts, changed_targets, mut changed_credentials) =
            migrate_legacy_accounts(&mut accounts, &mut targets, &mut credentials);
        if keyring_enabled(paths) {
            let ids: std::collections::BTreeSet<String> = accounts
                .iter()
                .map(|account| account.id.clone())
                .chain(credentials.keys().cloned())
                .collect();
            let mut keyring_ok = true;
            for id in ids {
                match keyring_read(&id) {
                    Ok(Some(secret)) => {
                        if credentials.get(&id) != Some(&secret) {
                            credentials.insert(id, secret);
                            changed_credentials = true;
                        }
                    }
                    Ok(None) => {
                        if let Some(secret) = credentials.get(&id).cloned() {
                            if keyring_write(&id, &secret).is_err() {
                                keyring_ok = false;
                                break;
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "sync credential keyring unavailable; using file fallback");
                        keyring_ok = false;
                        break;
                    }
                }
            }
            if keyring_ok {
                // Secrets now live in the OS credential manager; remove them
                // from the plaintext fallback file.
                CredentialsFile {
                    version: 1,
                    credentials: HashMap::new(),
                }
                .save(paths)?;
                changed_credentials = false;
            }
        }
        if changed_accounts {
            SyncAccountsFile {
                version: 1,
                accounts: accounts.clone(),
            }
            .save(paths)?;
        }
        if changed_targets {
            SyncTargetsFile {
                version: 1,
                targets: targets.clone(),
            }
            .save(paths)?;
        }
        if changed_credentials {
            CredentialsFile {
                version: 1,
                credentials: credentials.clone(),
            }
            .save(paths)?;
        }
        Ok(Self {
            accounts,
            targets,
            credentials,
            statuses: HashMap::new(),
            triggers: HashMap::new(),
            workers: HashMap::new(),
            started: false,
        })
    }

    fn save_accounts(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        SyncAccountsFile {
            version: 1,
            accounts: self.accounts.clone(),
        }
        .save(paths)
    }

    fn save_targets(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        SyncTargetsFile {
            version: 1,
            targets: self.targets.clone(),
        }
        .save(paths)
    }

    fn save_credentials(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        if keyring_enabled(paths) {
            let mut all_stored = true;
            for (account_id, secret) in &self.credentials {
                if secret.is_object() && keyring_write(account_id, secret).is_err() {
                    all_stored = false;
                    break;
                }
            }
            if all_stored {
                return CredentialsFile {
                    version: 1,
                    credentials: HashMap::new(),
                }
                .save(paths);
            }
            tracing::warn!("system keyring unavailable; falling back to credentials.json");
        }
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

    /// All sync accounts with secret presence and target usage counts.
    pub fn list_accounts(&self) -> Vec<SyncAccountInfo> {
        self.accounts
            .iter()
            .map(|account| {
                let has_secret = self
                    .credentials
                    .get(&account.id)
                    .map(|value| !value.is_null())
                    .unwrap_or(false);
                let target_count = self
                    .targets
                    .iter()
                    .filter(|target| target.account_id == account.id)
                    .count() as u64;
                SyncAccountInfo {
                    id: account.id.clone(),
                    name: account.name.clone(),
                    backend: account.backend.clone(),
                    config: account.config.clone(),
                    has_secret,
                    target_count,
                }
            })
            .collect()
    }

    fn account_clone(&self, account_id: &str) -> Option<SyncAccountRecord> {
        self.accounts
            .iter()
            .find(|account| account.id == account_id)
            .cloned()
    }

    fn account_secret(&self, account_id: &str) -> Value {
        self.credentials
            .get(account_id)
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// Add a reusable sync account and its credentials.
    pub fn add_account(
        &mut self,
        paths: &AppPaths,
        params: SyncAccountAddParams,
    ) -> Result<SyncAccountRecord, DaemonError> {
        let name = params.name.trim().to_string();
        if name.is_empty() {
            return Err(DaemonError::InvalidParams(
                "account name must not be empty".to_string(),
            ));
        }
        if !params.config.is_object() {
            return Err(DaemonError::InvalidParams(
                "config must be a JSON object".to_string(),
            ));
        }
        let secrets = if params.secrets.is_null() {
            json!({})
        } else {
            params.secrets
        };
        if !secrets.is_object() {
            return Err(DaemonError::InvalidParams(
                "secrets must be a JSON object".to_string(),
            ));
        }
        let account = SyncAccountRecord {
            id: new_target_id(),
            name,
            backend: params.backend,
            config: params.config,
        };
        validate_account_config(&account, &secrets)?;
        self.accounts.push(account.clone());
        self.credentials.insert(account.id.clone(), secrets);
        if let Err(err) = self.save_accounts(paths) {
            self.accounts.pop();
            self.credentials.remove(&account.id);
            return Err(err);
        }
        if let Err(err) = self.save_credentials(paths) {
            self.accounts.retain(|item| item.id != account.id);
            self.credentials.remove(&account.id);
            let _ = self.save_accounts(paths);
            return Err(err);
        }
        Ok(account)
    }

    /// Update a reusable sync account and optionally its credentials.
    pub fn update_account(
        &mut self,
        paths: &AppPaths,
        account_id: &str,
        patch: SyncAccountPatch,
    ) -> Result<SyncAccountRecord, DaemonError> {
        let index = self
            .accounts
            .iter()
            .position(|account| account.id == account_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync account not found"))?;
        let previous = self.accounts[index].clone();
        let previous_secret = self.credentials.get(account_id).cloned();
        let mut candidate = previous.clone();
        if let Some(name) = patch.name {
            let trimmed = name.trim().to_string();
            if trimmed.is_empty() {
                return Err(DaemonError::InvalidParams(
                    "account name must not be empty".to_string(),
                ));
            }
            candidate.name = trimmed;
        }
        if let Some(backend) = patch.backend {
            candidate.backend = backend;
        }
        if let Some(config) = patch.config {
            if !config.is_object() {
                return Err(DaemonError::InvalidParams(
                    "config must be a JSON object".to_string(),
                ));
            }
            candidate.config = config;
        }
        let secrets = match patch.secrets.as_ref() {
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
        validate_account_config(&candidate, &secrets)?;
        self.accounts[index] = candidate.clone();
        if patch.secrets.as_ref().is_some_and(|value| !value.is_null()) {
            self.credentials.insert(account_id.to_string(), secrets);
        }
        if let Err(err) = self.save_accounts(paths) {
            self.accounts[index] = previous;
            if let Some(secret) = previous_secret {
                self.credentials.insert(account_id.to_string(), secret);
            }
            return Err(err);
        }
        if let Err(err) = self.save_credentials(paths) {
            self.accounts[index] = previous;
            if let Some(secret) = previous_secret {
                self.credentials.insert(account_id.to_string(), secret);
            }
            let _ = self.save_accounts(paths);
            return Err(err);
        }
        // Keep target legacy backend fields consistent for callers that read them.
        for target in &mut self.targets {
            if target.account_id == account_id {
                target.backend = candidate.backend.clone();
            }
        }
        let _ = self.save_targets(paths);
        Ok(candidate)
    }

    /// Remove an unused sync account.
    pub fn remove_account(
        &mut self,
        paths: &AppPaths,
        account_id: &str,
    ) -> Result<(), DaemonError> {
        if self
            .targets
            .iter()
            .any(|target| target.account_id == account_id)
        {
            return Err(DaemonError::business(
                "SYNC_ACCOUNT_IN_USE",
                "sync account is still used by one or more sync targets",
            ));
        }
        let index = self
            .accounts
            .iter()
            .position(|account| account.id == account_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync account not found"))?;
        let previous = self.accounts.remove(index);
        let previous_secret = self.credentials.remove(account_id);
        if let Err(err) = self.save_accounts(paths) {
            self.accounts.insert(index, previous);
            if let Some(secret) = previous_secret {
                self.credentials.insert(account_id.to_string(), secret);
            }
            return Err(err);
        }
        if let Err(err) = self.save_credentials(paths) {
            self.accounts.insert(index, previous);
            if let Some(secret) = previous_secret {
                self.credentials.insert(account_id.to_string(), secret);
            }
            let _ = self.save_accounts(paths);
            return Err(err);
        }
        if keyring_enabled(paths) {
            let _ = keyring_delete(account_id);
        }
        Ok(())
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
            let account = self.account_clone(&record.account_id);
            let (account_name, backend, config, has_secret) = match account {
                Some(account) => {
                    let has_secret = self
                        .credentials
                        .get(&account.id)
                        .map(|value| !value.is_null())
                        .unwrap_or(false);
                    (account.name, account.backend, account.config, has_secret)
                }
                None => {
                    let has_secret = self
                        .credentials
                        .get(&record.id)
                        .map(|value| !value.is_null())
                        .unwrap_or(false);
                    (
                        record.name.clone(),
                        record.backend.clone(),
                        record.config.clone(),
                        has_secret,
                    )
                }
            };
            out.push(SyncTargetInfo {
                id: record.id.clone(),
                vault_id: record.vault_id.clone(),
                name: record.name.clone(),
                account_id: record.account_id.clone(),
                account_name,
                backend,
                root: record.root.clone(),
                enabled: record.enabled,
                auto_sync: record.auto_sync,
                interval_secs: record.interval_secs,
                conflict_policy: record.conflict_policy.clone(),
                direction: record.direction.clone(),
                delete_remote_missing_local: record.delete_remote_missing_local,
                delete_local_missing_remote: record.delete_local_missing_remote,
                daily_upload_limit_bytes: record.daily_upload_limit_bytes,
                exclude: record.exclude.clone(),
                config,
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

    /// Add a target linked to a shared account.
    ///
    /// Legacy callers that pass `backend`/`config`/`secrets` inline get a
    /// dedicated account created transparently.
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
        let conflict_policy = if params.options.conflict_policy.trim().is_empty() {
            "keep_both".to_string()
        } else {
            params.options.conflict_policy
        };
        if conflict_policy != "keep_both" {
            return Err(DaemonError::InvalidParams(
                "conflict_policy must be keep_both in v1".to_string(),
            ));
        }
        let direction = if params.options.direction.trim().is_empty() {
            "bidirectional".to_string()
        } else {
            params.options.direction
        };
        validate_direction(&direction)?;
        let root = params.root.trim().to_string();

        let (account, secret, new_account, new_secret) = if let Some(account_id) = params
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            let account = self.account_clone(account_id).ok_or_else(|| {
                DaemonError::InvalidParams(format!("sync account not found: {account_id}"))
            })?;
            let secret = self.account_secret(&account.id);
            (account, secret, false, false)
        } else {
            if !params.config.is_object() {
                return Err(DaemonError::InvalidParams(
                    "config must be a JSON object".to_string(),
                ));
            }
            let secret = if params.secrets.is_null() {
                json!({})
            } else {
                params.secrets
            };
            if !secret.is_object() {
                return Err(DaemonError::InvalidParams(
                    "secrets must be a JSON object".to_string(),
                ));
            }
            let account = SyncAccountRecord {
                id: new_target_id(),
                name: name.clone(),
                backend: params.backend,
                config: params.config,
            };
            validate_account_config(&account, &secret)?;
            (account, secret, true, true)
        };

        let record_id = new_target_id();
        let record = SyncTargetRecord {
            id: record_id,
            vault_id: params.vault_id,
            name,
            account_id: account.id.clone(),
            backend: account.backend.clone(),
            root,
            enabled: params.options.enabled,
            auto_sync: params.options.auto_sync,
            interval_secs: params.options.interval_secs,
            conflict_policy,
            direction,
            delete_remote_missing_local: params.options.delete_remote_missing_local,
            delete_local_missing_remote: params.options.delete_local_missing_remote,
            daily_upload_limit_bytes: params.options.daily_upload_limit_bytes,
            exclude: params.options.exclude,
            config: json!({}),
        };
        validate_target_backend(&account, &record, &secret)?;

        if new_account {
            self.accounts.push(account.clone());
            self.credentials.insert(account.id.clone(), secret);
        }
        self.targets.push(record.clone());
        if new_account {
            if let Err(err) = self.save_accounts(paths) {
                self.accounts.retain(|item| item.id != account.id);
                self.credentials.remove(&account.id);
                self.targets.pop();
                return Err(err);
            }
        }
        if let Err(err) = self.save_targets(paths) {
            self.targets.pop();
            if new_account {
                self.accounts.retain(|item| item.id != account.id);
                self.credentials.remove(&account.id);
                let _ = self.save_accounts(paths);
            }
            return Err(err);
        }
        if new_secret {
            if let Err(err) = self.save_credentials(paths) {
                self.targets.pop();
                self.accounts.retain(|item| item.id != account.id);
                self.credentials.remove(&account.id);
                let _ = self.save_targets(paths);
                let _ = self.save_accounts(paths);
                return Err(err);
            }
        }
        self.ensure_status(&record);
        Ok(record)
    }

    /// Update a target's options, switch its shared account, or (for legacy
    /// callers) update the linked account's backend config/secrets inline.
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
        let previous_account = self.account_clone(&previous.account_id);
        let previous_secret = previous_account
            .as_ref()
            .map(|account| self.account_secret(&account.id));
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
        if let Some(root) = patch.root {
            candidate.root = root.trim().to_string();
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
        if let Some(limit) = patch.daily_upload_limit_bytes {
            candidate.daily_upload_limit_bytes = limit;
        }
        if let Some(exclude) = patch.exclude {
            candidate.exclude = exclude;
        }

        let mut account = previous_account.clone().ok_or_else(|| {
            DaemonError::business("SYNC_CONFIG_ERROR", "sync account not found for target")
        })?;
        let mut secret = previous_secret.clone().unwrap_or_else(|| json!({}));
        if let Some(account_id) = patch
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
        {
            let selected = self.account_clone(account_id).ok_or_else(|| {
                DaemonError::InvalidParams(format!("sync account not found: {account_id}"))
            })?;
            secret = self.account_secret(&selected.id);
            account = selected;
            candidate.account_id = account.id.clone();
            candidate.backend = account.backend.clone();
            candidate.config = json!({});
        }
        let mut account_changed = false;
        let mut secret_changed = false;
        if let Some(backend) = patch.backend {
            account.backend = backend;
            account_changed = true;
        }
        if let Some(config) = patch.config {
            if !config.is_object() {
                return Err(DaemonError::InvalidParams(
                    "config must be a JSON object".to_string(),
                ));
            }
            account.config = config;
            account_changed = true;
        }
        if let Some(value) = patch.secrets.as_ref() {
            if !value.is_null() {
                if !value.is_object() {
                    return Err(DaemonError::InvalidParams(
                        "secrets must be a JSON object".to_string(),
                    ));
                }
                secret = value.clone();
                secret_changed = true;
            }
        }
        candidate.backend = account.backend.clone();
        candidate.config = json!({});
        validate_account_config(&account, &secret)?;
        validate_target_backend(&account, &candidate, &secret)?;

        if account_changed || secret_changed {
            if let Some(account_index) = self.accounts.iter().position(|item| item.id == account.id)
            {
                self.accounts[account_index] = account.clone();
                if secret_changed {
                    self.credentials.insert(account.id.clone(), secret.clone());
                }
            }
        }
        self.targets[index] = candidate.clone();
        if account_changed {
            if let Err(err) = self.save_accounts(paths) {
                self.targets[index] = previous;
                if let Some(old_account) = previous_account {
                    if let Some(account_index) = self
                        .accounts
                        .iter()
                        .position(|item| item.id == old_account.id)
                    {
                        self.accounts[account_index] = old_account;
                    }
                }
                if let Some(old_secret) = previous_secret {
                    self.credentials
                        .insert(candidate.account_id.clone(), old_secret);
                }
                return Err(err);
            }
        }
        if let Err(err) = self.save_targets(paths) {
            self.targets[index] = previous;
            if let Some(old_account) = previous_account {
                let target_account_id = old_account.id.clone();
                if let Some(account_index) = self
                    .accounts
                    .iter()
                    .position(|item| item.id == target_account_id)
                {
                    self.accounts[account_index] = old_account;
                }
                if let Some(old_secret) = previous_secret {
                    self.credentials.insert(target_account_id, old_secret);
                }
                if account_changed {
                    let _ = self.save_accounts(paths);
                }
            }
            return Err(err);
        }
        if secret_changed {
            if let Err(err) = self.save_credentials(paths) {
                self.targets[index] = previous;
                if let Some(old_account) = previous_account {
                    let target_account_id = old_account.id.clone();
                    if let Some(account_index) = self
                        .accounts
                        .iter()
                        .position(|item| item.id == target_account_id)
                    {
                        self.accounts[account_index] = old_account;
                    }
                    if let Some(old_secret) = previous_secret {
                        self.credentials.insert(target_account_id, old_secret);
                    }
                    let _ = self.save_targets(paths);
                    if account_changed {
                        let _ = self.save_accounts(paths);
                    }
                }
                return Err(err);
            }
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
        self.statuses.remove(target_id);
        self.save_targets(paths)?;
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

    /// Build a backend for a target through its shared account.
    pub fn backend_for(&self, target_id: &str) -> Result<Arc<dyn RemoteBackend>, DaemonError> {
        let record = self
            .targets
            .iter()
            .find(|record| record.id == target_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))?;
        let account = self.account_clone(&record.account_id).ok_or_else(|| {
            DaemonError::business("SYNC_CONFIG_ERROR", "sync account not found for target")
        })?;
        let secret = self.account_secret(&account.id);
        build_backend(&account, &record.root, &record.id, &record.name, &secret)
            .map_err(|message| DaemonError::business("SYNC_CONFIG_ERROR", message))
    }

    /// Build a backend directly from a shared account (connection test).
    pub fn account_backend_for(
        &self,
        account_id: &str,
    ) -> Result<Arc<dyn RemoteBackend>, DaemonError> {
        let account = self
            .account_clone(account_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync account not found"))?;
        let secret = self.account_secret(account_id);
        build_backend(&account, "/", &account.id, &account.name, &secret)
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

/// Build a backend from a shared account plus target-specific root/id/name.
fn build_backend(
    account: &SyncAccountRecord,
    root: &str,
    target_id: &str,
    target_name: &str,
    secret: &Value,
) -> Result<Arc<dyn RemoteBackend>, String> {
    match account.backend.as_str() {
        "webdav" => {
            let url = account
                .config
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .ok_or_else(|| "config.url is required".to_string())?
                .to_string();
            let allow_insecure_http = account
                .config
                .get("allow_insecure_http")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let username = account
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
                target_id.to_string(),
                target_name.to_string(),
                WebDavConfig {
                    base_url: url,
                    root: root.to_string(),
                    username,
                    password,
                    allow_insecure_http,
                },
            )
            .map_err(|err| err.to_string())?;
            Ok(Arc::new(backend))
        }
        "ftp" => {
            let (host, port) = config_host_port(&account.config, 21)?;
            let username = account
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
                target_id.to_string(),
                target_name.to_string(),
                FtpConfig {
                    host,
                    port,
                    username,
                    password,
                    root: root.to_string(),
                },
            )
            .map_err(|err| err.to_string())?;
            Ok(Arc::new(backend))
        }
        "sftp" => {
            let (host, port) = config_host_port(&account.config, 22)?;
            let username = account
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
                target_id.to_string(),
                target_name.to_string(),
                SftpConfig {
                    host,
                    port,
                    username,
                    password,
                    root: root.to_string(),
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

fn validate_account_config(account: &SyncAccountRecord, secret: &Value) -> Result<(), DaemonError> {
    if !secret.is_object() {
        return Err(DaemonError::InvalidParams(
            "secrets must be a JSON object".to_string(),
        ));
    }
    if !account.config.is_object() {
        return Err(DaemonError::InvalidParams(
            "config must be a JSON object".to_string(),
        ));
    }
    build_backend(account, "/", &account.id, &account.name, secret)
        .map(|_| ())
        .map_err(|message| {
            DaemonError::InvalidParams(format!("invalid sync account configuration: {message}"))
        })
}

fn validate_target_backend(
    account: &SyncAccountRecord,
    record: &SyncTargetRecord,
    secret: &Value,
) -> Result<(), DaemonError> {
    build_backend(account, &record.root, &record.id, &record.name, secret)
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
        deferred: summary.deferred,
        uploaded_bytes: summary.uploaded_bytes,
        quota_used_bytes: summary.quota_used_bytes,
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RunOutcome {
    errors: u64,
    deferred: u64,
}

async fn run_target_once(
    state: Arc<AppState>,
    target_id: &str,
    status: Arc<Mutex<SyncStatusInfo>>,
) -> Result<RunOutcome, String> {
    let events = state.events().clone();
    let (record, account, secret) = {
        let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        let Some(record) = manager.target_clone(target_id) else {
            return Ok(RunOutcome::default());
        };
        let Some(account) = manager.account_clone(&record.account_id) else {
            let message = "sync account not found for target".to_string();
            drop(manager);
            mark_failed(&status, &events, target_id, &message);
            return Err(message);
        };
        let secret = manager.account_secret(&account.id);
        (record, account, secret)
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
    let backend = match build_backend(&account, &record.root, &record.id, &record.name, &secret) {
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
        retries: 5,
        retry_base_delay: Duration::from_millis(500),
        daily_upload_limit_bytes: record.daily_upload_limit_bytes,
    };
    let engine = SyncEngine::new(config, backend, store);
    let observer = DaemonObserver {
        events: events.clone(),
        target_id: target_id.to_string(),
        status: status.clone(),
    };
    match engine.run_once(Some(&observer)).await {
        Ok(summary) => {
            let errors = summary.errors;
            let deferred = summary.deferred;
            let error = if errors > 0 {
                Some(format!(
                    "{errors} sync operation(s) failed; retrying automatically"
                ))
            } else {
                None
            };
            let info = summary_to_info(summary);
            {
                let mut guard = status.lock().unwrap_or_else(|e| e.into_inner());
                guard.state = if errors > 0 {
                    SyncRunState::Error
                } else {
                    SyncRunState::Idle
                };
                guard.running = false;
                guard.phase = Some("completed".to_string());
                guard.progress = None;
                guard.error = error.clone();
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
                    error: error.clone(),
                },
            );
            Ok(RunOutcome { errors, deferred })
        }
        Err(err) => {
            let message = err.to_string();
            tracing::warn!(target_id = target_id, error = %message, "sync round failed");
            mark_failed(&status, &events, target_id, &message);
            Err(message)
        }
    }
}

/// Exponential backoff for retrying a failed round (15s .. 15min).
fn worker_retry_delay(failures: u32) -> Duration {
    let exponent = failures.saturating_sub(1).min(6);
    let secs = 15u64.saturating_mul(1u64 << exponent).min(15 * 60);
    Duration::from_secs(secs)
}

/// Delay until the next UTC day when the daily upload quota resets.
fn quota_reset_delay() -> Duration {
    let now = OffsetDateTime::now_utc();
    let Some(next_day) = now.date().next_day() else {
        return Duration::from_secs(3600);
    };
    let next_midnight = next_day.midnight().assume_utc();
    let delta = next_midnight - now;
    Duration::from_secs(delta.whole_seconds().max(1) as u64 + 5)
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
    let mut retry_at: Option<Instant> = None;
    let mut failure_count: u32 = 0;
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
        let retry_due = retry_at.is_some_and(|at| now >= at) && enabled && auto_sync && !paused;
        if pending_run || debounce_due || interval_due || retry_due {
            pending_run = false;
            debounce = None;
            retry_at = None;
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
            let outcome = run_target_once(state_arc.clone(), &target_id, status.clone()).await;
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
            let retry_delay = match outcome {
                Ok(outcome) if outcome.errors > 0 => {
                    failure_count = failure_count.saturating_add(1);
                    Some(worker_retry_delay(failure_count))
                }
                Ok(outcome) if outcome.deferred > 0 => {
                    failure_count = 0;
                    Some(quota_reset_delay())
                }
                Ok(_) => {
                    failure_count = 0;
                    None
                }
                Err(_) => {
                    failure_count = failure_count.saturating_add(1);
                    Some(worker_retry_delay(failure_count))
                }
            };
            if let Some(delay) = retry_delay {
                if enabled && auto_sync && !paused {
                    let at = Instant::now() + delay;
                    retry_at = Some(at);
                    // A failed round or quota deferral waits for its backoff /
                    // quota reset instead of firing again on the shorter timer.
                    if interval_secs > 0 {
                        next_interval = Some(at);
                    }
                    status
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .next_planned_at = Some(rfc3339_after(delay));
                    tracing::info!(
                        target_id = %target_id,
                        delay_secs = delay.as_secs(),
                        "sync round will retry"
                    );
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

/// Build a backend for an account (used by `sync.account.test` handler).
pub fn backend_for_account(
    state: &Arc<AppState>,
    account_id: &str,
) -> Result<Arc<dyn RemoteBackend>, DaemonError> {
    let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    manager.account_backend_for(account_id)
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
                    account_id: None,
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
            account_id: None,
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
    fn worker_retry_delay_backs_off_and_caps() {
        assert_eq!(worker_retry_delay(1), Duration::from_secs(15));
        assert_eq!(worker_retry_delay(2), Duration::from_secs(30));
        assert_eq!(worker_retry_delay(3), Duration::from_secs(60));
        assert_eq!(worker_retry_delay(20), Duration::from_secs(15 * 60));
    }

    #[test]
    fn shared_account_is_reused_by_multiple_targets() {
        let (_tmp, paths) = fast_paths();
        let mut manager = SyncManager::load(&paths).unwrap();
        let account = manager
            .add_account(
                &paths,
                SyncAccountAddParams {
                    name: "Home NAS".into(),
                    backend: "webdav".into(),
                    config: json!({"url": "https://nas.example.com/dav", "username": "u"}),
                    secrets: json!({"password": "secret"}),
                },
            )
            .unwrap();
        let options = SyncTargetOptions {
            daily_upload_limit_bytes: 2 * 1024 * 1024 * 1024,
            ..SyncTargetOptions::default()
        };
        for (vault, name) in [("v1", "A"), ("v2", "B")] {
            let record = manager
                .add_target(
                    &paths,
                    SyncTargetAddParams {
                        vault_id: vault.into(),
                        account_id: Some(account.id.clone()),
                        name: name.into(),
                        backend: String::new(),
                        root: format!("/{name}"),
                        config: Value::Null,
                        secrets: Value::Null,
                        options: options.clone(),
                    },
                )
                .unwrap();
            assert_eq!(record.account_id, account.id);
            assert_eq!(record.daily_upload_limit_bytes, 2 * 1024 * 1024 * 1024);
        }
        let accounts = manager.list_accounts();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].target_count, 2);
        assert!(accounts[0].has_secret);
        let targets = manager.list_targets(None);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].account_name, "Home NAS");
        assert_eq!(targets[0].config["url"], "https://nas.example.com/dav");
        assert_eq!(targets[1].backend, "webdav");

        let first_target = targets[0].id.clone();
        let second_target = targets[1].id.clone();
        manager.remove_target(&paths, &first_target, false).unwrap();
        assert_eq!(manager.list_accounts()[0].target_count, 1);
        assert_eq!(
            manager
                .remove_account(&paths, &account.id)
                .unwrap_err()
                .to_rpc_error()
                .kind(),
            Some("SYNC_ACCOUNT_IN_USE")
        );
        manager
            .remove_target(&paths, &second_target, false)
            .unwrap();
        manager.remove_account(&paths, &account.id).unwrap();
        assert!(manager.list_accounts().is_empty());
        assert!(manager.targets.is_empty());
    }

    #[test]
    fn updating_account_applies_to_all_targets_and_keeps_old_secret() {
        let (_tmp, paths) = fast_paths();
        let mut manager = SyncManager::load(&paths).unwrap();
        let account = manager
            .add_account(
                &paths,
                SyncAccountAddParams {
                    name: "NAS".into(),
                    backend: "webdav".into(),
                    config: json!({"url": "https://nas.example.com/dav", "username": "u"}),
                    secrets: json!({"password": "old"}),
                },
            )
            .unwrap();
        let record = manager
            .add_target(
                &paths,
                SyncTargetAddParams {
                    vault_id: "v1".into(),
                    account_id: Some(account.id.clone()),
                    name: "Target".into(),
                    backend: String::new(),
                    root: "/backup".into(),
                    config: Value::Null,
                    secrets: Value::Null,
                    options: SyncTargetOptions::default(),
                },
            )
            .unwrap();
        manager
            .update_account(
                &paths,
                &account.id,
                SyncAccountPatch {
                    name: Some("Renamed NAS".into()),
                    config: Some(json!({"url": "https://new.example.com/dav", "username": "u2"})),
                    ..SyncAccountPatch::default()
                },
            )
            .unwrap();
        let info = manager.list_targets(None);
        assert_eq!(info[0].account_name, "Renamed NAS");
        assert_eq!(info[0].config["url"], "https://new.example.com/dav");
        assert_eq!(info[0].config["username"], "u2");
        assert!(manager.backend_for(&record.id).is_ok());
        assert_eq!(manager.credentials[&account.id]["password"], "old");
        assert!(!manager.credentials.contains_key(&record.id));
    }

    #[test]
    fn legacy_inline_targets_migrate_to_shared_accounts_on_load() {
        let (_tmp, paths) = fast_paths();
        let legacy_secret = json!({"password": "secret"});
        let mut targets = Vec::new();
        for (id, vault_id) in [("legacy-1", "v1"), ("legacy-2", "v2")] {
            targets.push(SyncTargetRecord {
                id: id.into(),
                vault_id: vault_id.into(),
                name: format!("Target {id}"),
                account_id: String::new(),
                backend: "webdav".into(),
                root: "/backup".into(),
                enabled: true,
                auto_sync: true,
                interval_secs: 300,
                conflict_policy: "keep_both".into(),
                direction: "bidirectional".into(),
                delete_remote_missing_local: false,
                delete_local_missing_remote: false,
                daily_upload_limit_bytes: 0,
                exclude: vec![],
                config: json!({"url": "https://nas.example.com/dav", "username": "u"}),
            });
        }
        SyncTargetsFile {
            version: 1,
            targets,
        }
        .save(&paths)
        .unwrap();
        let mut legacy_credentials = HashMap::new();
        legacy_credentials.insert("legacy-1".to_string(), legacy_secret.clone());
        legacy_credentials.insert("legacy-2".to_string(), legacy_secret);
        CredentialsFile {
            version: 1,
            credentials: legacy_credentials,
        }
        .save(&paths)
        .unwrap();

        let mut manager = SyncManager::load(&paths).unwrap();
        assert_eq!(manager.accounts.len(), 1);
        assert_eq!(manager.list_accounts()[0].target_count, 2);
        assert!(manager
            .targets
            .iter()
            .all(|target| target.account_id == manager.accounts[0].id));
        assert!(manager
            .targets
            .iter()
            .all(|target| target.config == json!({})));
        assert!(!manager.credentials.contains_key("legacy-1"));
        assert!(!manager.credentials.contains_key("legacy-2"));
        assert_eq!(
            manager.credentials[&manager.accounts[0].id]["password"],
            "secret"
        );
        let info = manager.list_targets(None);
        assert_eq!(info.len(), 2);
        assert_eq!(info[0].config["username"], "u");
        assert_eq!(info[0].account_name, "Target legacy-1");
        // Migration persists; reloading is stable and does not duplicate accounts.
        let reloaded = SyncManager::load(&paths).unwrap();
        assert_eq!(reloaded.accounts.len(), 1);
        assert_eq!(reloaded.targets.len(), 2);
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
