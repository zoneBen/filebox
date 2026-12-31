//! IPC method name constants and strongly-typed parameters/results.

use filebox_core::crypto::kdf::KdfParams;
use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---- Method names ----
pub const SYSTEM_PING: &str = "system.ping";
pub const SYSTEM_SHUTDOWN: &str = "system.shutdown";
pub const SYSTEM_APP_INFO: &str = "system.app_info";

pub const VAULT_LIST: &str = "vault.list";
pub const VAULT_CREATE: &str = "vault.create";
pub const VAULT_REGISTER: &str = "vault.register";
pub const VAULT_IMPORT: &str = "vault.import";
pub const VAULT_UNLOCK: &str = "vault.unlock";
pub const VAULT_LOCK: &str = "vault.lock";
pub const VAULT_REMOVE: &str = "vault.remove";
pub const VAULT_STATUS: &str = "vault.status";
pub const VAULT_USAGE: &str = "vault.usage";

pub const MOUNT_MOUNT: &str = "mount.mount";
pub const MOUNT_UNMOUNT: &str = "mount.unmount";
pub const MOUNT_LIST: &str = "mount.list";
pub const MOUNT_CANDIDATES: &str = "mount.candidates";

pub const SYNC_ACCOUNTS_LIST: &str = "sync.accounts.list";
pub const SYNC_ACCOUNT_ADD: &str = "sync.account.add";
pub const SYNC_ACCOUNT_UPDATE: &str = "sync.account.update";
pub const SYNC_ACCOUNT_REMOVE: &str = "sync.account.remove";
pub const SYNC_ACCOUNT_TEST: &str = "sync.account.test";

pub const SYNC_TARGETS_LIST: &str = "sync.targets.list";
pub const SYNC_TARGET_ADD: &str = "sync.target.add";
pub const SYNC_TARGET_UPDATE: &str = "sync.target.update";
pub const SYNC_TARGET_REMOVE: &str = "sync.target.remove";
pub const SYNC_TARGET_TEST: &str = "sync.target.test";
pub const SYNC_RUN: &str = "sync.run";
pub const SYNC_PAUSE: &str = "sync.pause";
pub const SYNC_RESUME: &str = "sync.resume";
pub const SYNC_STATUS: &str = "sync.status";
pub const SYNC_CONFLICTS_LIST: &str = "sync.conflicts.list";

pub const KEY_EXPORT: &str = "key.export";
pub const KEY_CHANGE_PASSWORD: &str = "key.change_password";

pub const CONFIG_GET: &str = "config.get";
pub const CONFIG_UPDATE: &str = "config.update";

pub const EVENTS_SUBSCRIBE: &str = "events.subscribe";

/// Mount lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MountStatus {
    Starting,
    Mounted,
    Unmounting,
    Stopped,
    Error,
}

/// Information about an active mount.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountInfo {
    pub mount_id: String,
    pub vault_id: String,
    pub mount_point: String,
    pub read_only: bool,
    pub status: MountStatus,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Summary of a registered vault returned by `vault.list`/`vault.create`/`vault.import`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultSummary {
    pub id: String,
    pub name: String,
    pub storage_path: String,
    pub created_at: String,
    pub locked: bool,
    #[serde(default)]
    pub mounts: Vec<MountInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_mount_point: Option<String>,
}

/// `system.ping` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingResult {
    pub version: String,
    pub pid: u32,
    pub uptime_secs: u64,
}

/// `system.app_info` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInfoResult {
    pub version: String,
    pub os: String,
    pub home: String,
    pub config_dir: String,
    pub logs_dir: String,
    pub run_dir: String,
    pub data_dir: String,
    pub socket: String,
}

/// `system.shutdown` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShutdownParams {
    #[serde(default)]
    pub force: bool,
}

/// `vault.create` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultCreateParams {
    pub name: String,
    pub storage_path: String,
    pub password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdf: Option<KdfParams>,
}

/// `vault.register` params (register an existing encrypted directory).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultRegisterParams {
    pub name: String,
    pub storage_path: String,
}

/// `vault.import` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultImportParams {
    pub name: String,
    pub storage_path: String,
    /// Path to a `.fbkey` file on the daemon host. May be empty when
    /// `key_content` (browser upload) is supplied instead.
    #[serde(default)]
    pub key_file_path: String,
    /// Raw `.fbkey` JSON content uploaded by the browser UI (max 1 MiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_passphrase: Option<String>,
    pub new_password: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdf: Option<KdfParams>,
}

/// Params containing only a vault id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultIdParams {
    pub vault_id: String,
}

/// `vault.unlock` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultUnlockParams {
    pub vault_id: String,
    pub password: String,
    #[serde(default)]
    pub remember: bool,
}

/// `vault.unlock` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultUnlockResult {
    pub mountable: bool,
}

/// `vault.remove` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultRemoveParams {
    pub vault_id: String,
    #[serde(default)]
    pub delete_data: bool,
}

/// `vault.status` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultStatusResult {
    pub locked: bool,
    #[serde(default)]
    pub mounts: Vec<MountInfo>,
    #[serde(default)]
    pub syncs: Vec<Value>,
}

/// `vault.usage` result: on-disk ciphertext storage footprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultUsageResult {
    pub vault_id: String,
    pub storage_path: String,
    pub total_bytes: u64,
    pub file_count: u64,
}

/// `mount.mount` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountParams {
    pub vault_id: String,
    pub mount_point: String,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub allow_other: bool,
}

/// Params containing only a mount id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountIdParams {
    pub mount_id: String,
}

/// `mount.candidates` result: suggested/previous mount points.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountCandidatesResult {
    pub vault_id: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_mount_point: Option<String>,
    #[serde(default)]
    pub candidates: Vec<String>,
}

/// `key.export` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyExportParams {
    pub vault_id: String,
    pub out_path: String,
    /// `"passphrase"` or `"none"`.
    pub protection: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passphrase: Option<String>,
    #[serde(default)]
    pub confirm_insecure: bool,
}

/// `key.export` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyExportResult {
    pub path: String,
    pub checksum: String,
}

/// `key.change_password` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyChangePasswordParams {
    pub vault_id: String,
    pub old_password: String,
    pub new_password: String,
}

/// `config.get` / `config.update` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigGetResult {
    pub version: u32,
    pub language: String,
    pub log_level: String,
    pub attr_ttl_ms: u64,
    pub mount_default_uid: u32,
    pub mount_default_gid: u32,
    pub web_enabled: bool,
    pub web_bind: String,
    pub web_port: u16,
    /// Persist vault unlock passwords on this machine and auto-unlock/remount
    /// vaults when the daemon starts.
    #[serde(default)]
    pub trust_this_machine: bool,
}

/// `config.update` params (partial update).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigUpdateParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attr_ttl_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_default_uid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_default_gid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_bind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_this_machine: Option<bool>,
}

/// Reusable sync account (backend endpoint and credentials, no secrets here).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncAccountInfo {
    pub id: String,
    pub name: String,
    /// `webdav`, `ftp` or `sftp`.
    pub backend: String,
    /// Backend-specific non-secret options (URL, host, port, username, etc).
    pub config: Value,
    pub has_secret: bool,
    #[serde(default)]
    pub target_count: u64,
}

/// `sync.account.add` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncAccountAddParams {
    pub name: String,
    /// `webdav`, `ftp` or `sftp`.
    pub backend: String,
    #[serde(default)]
    pub config: Value,
    /// Backend-specific secrets (`password` for WebDAV/FTP/SFTP).
    #[serde(default)]
    pub secrets: Value,
}

/// Partial update for a sync account.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncAccountPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<Value>,
}

/// `sync.account.update` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncAccountUpdateParams {
    pub account_id: String,
    pub patch: SyncAccountPatch,
}

/// Params containing only an account id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncAccountIdParams {
    pub account_id: String,
}

/// Options for a sync target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncTargetOptions {
    pub enabled: bool,
    pub auto_sync: bool,
    pub interval_secs: u64,
    pub conflict_policy: String,
    /// `bidirectional`, `upload` or `download`.
    #[serde(default = "default_sync_direction")]
    pub direction: String,
    #[serde(default)]
    pub delete_remote_missing_local: bool,
    #[serde(default)]
    pub delete_local_missing_remote: bool,
    /// Daily upload quota in bytes (0 = unlimited).
    #[serde(default)]
    pub daily_upload_limit_bytes: u64,
    pub exclude: Vec<String>,
}

fn default_sync_direction() -> String {
    "bidirectional".to_string()
}

impl Default for SyncTargetOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_sync: true,
            interval_secs: 300,
            conflict_policy: "keep_both".to_string(),
            direction: "bidirectional".to_string(),
            delete_remote_missing_local: false,
            delete_local_missing_remote: false,
            daily_upload_limit_bytes: 0,
            exclude: Vec::new(),
        }
    }
}

/// `sync.target.add` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncTargetAddParams {
    pub vault_id: String,
    pub name: String,
    /// Existing account id. When omitted, `backend`/`config`/`secrets` are
    /// used to create a dedicated account for backward compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// `webdav`, `ftp` or `sftp` (legacy inline account creation).
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub root: String,
    /// Backend-specific non-secret options (URL, username, etc).
    #[serde(default)]
    pub config: Value,
    /// Backend-specific secrets (`password` for WebDAV/FTP/SFTP).
    #[serde(default)]
    pub secrets: Value,
    #[serde(default)]
    pub options: SyncTargetOptions,
}

/// Partial update for a sync target.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncTargetPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_sync: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_remote_missing_local: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_local_missing_remote: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_upload_limit_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude: Option<Vec<String>>,
}

/// `sync.target.update` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncTargetUpdateParams {
    pub target_id: String,
    pub patch: SyncTargetPatch,
}

/// `sync.target.remove` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncTargetRemoveParams {
    pub target_id: String,
    #[serde(default)]
    pub delete_state_db: bool,
}

/// Params containing only a target id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncTargetIdParams {
    pub target_id: String,
}

/// `sync.targets.list` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncTargetsListParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_id: Option<String>,
}

/// `sync.target.test` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncTargetTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `sync.run` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRunResult {
    pub started: bool,
}

/// Sync progress counters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncProgress {
    pub done: u64,
    pub total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

/// Summary of the last completed sync round.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSummaryInfo {
    pub uploaded: u64,
    pub downloaded: u64,
    pub deleted: u64,
    pub conflicts: u64,
    pub errors: u64,
    /// Operations deferred because the daily upload quota was reached.
    #[serde(default)]
    pub deferred: u64,
    /// Ciphertext bytes uploaded in this round.
    #[serde(default)]
    pub uploaded_bytes: u64,
    /// Daily upload bytes used so far (UTC day).
    #[serde(default)]
    pub quota_used_bytes: u64,
    pub scanned_local: usize,
    pub scanned_remote: usize,
    pub started_at: String,
    pub finished_at: String,
}

/// High-level sync worker state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SyncRunState {
    #[default]
    Idle,
    Queued,
    Running,
    Error,
}

/// Runtime status for a sync target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStatusInfo {
    pub target_id: String,
    pub vault_id: String,
    pub state: SyncRunState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<SyncProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<SyncSummaryInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_sync_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_planned_at: Option<String>,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub running: bool,
}

/// Sync target record plus runtime status (never contains secrets).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncTargetInfo {
    pub id: String,
    pub vault_id: String,
    pub name: String,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub account_name: String,
    pub backend: String,
    pub root: String,
    pub enabled: bool,
    pub auto_sync: bool,
    pub interval_secs: u64,
    pub conflict_policy: String,
    #[serde(default = "default_sync_direction")]
    pub direction: String,
    #[serde(default)]
    pub delete_remote_missing_local: bool,
    #[serde(default)]
    pub delete_local_missing_remote: bool,
    #[serde(default)]
    pub daily_upload_limit_bytes: u64,
    pub exclude: Vec<String>,
    pub config: Value,
    pub has_secret: bool,
    pub status: SyncStatusInfo,
}

/// Conflict record returned by `sync.conflicts.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictRecordInfo {
    pub id: i64,
    pub rel_path: String,
    pub conflict_path: String,
    pub detected_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<String>,
    pub local_kept: bool,
}

/// `events.subscribe` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topics: Option<Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_params_roundtrip() {
        let params = VaultCreateParams {
            name: "Work".into(),
            storage_path: "/tmp/work".into(),
            password: "pw".into(),
            kdf: None,
        };
        let value = serde_json::to_value(&params).unwrap();
        assert_eq!(value["name"], "Work");
        assert!(value.get("kdf").is_none());
        let parsed: VaultCreateParams = serde_json::from_value(value).unwrap();
        assert_eq!(parsed, params);

        let mount = MountParams {
            vault_id: "v1".into(),
            mount_point: "/mnt/work".into(),
            read_only: true,
            allow_other: false,
        };
        let value = serde_json::to_value(&mount).unwrap();
        assert_eq!(value["read_only"], true);
        assert_eq!(value["allow_other"], false);
    }

    #[test]
    fn defaults_apply_for_optional_fields() {
        let unlock: VaultUnlockParams =
            serde_json::from_value(serde_json::json!({"vault_id": "v", "password": "p"})).unwrap();
        assert!(!unlock.remember);

        let remove: VaultRemoveParams =
            serde_json::from_value(serde_json::json!({"vault_id": "v"})).unwrap();
        assert!(!remove.delete_data);

        let shutdown: ShutdownParams = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!shutdown.force);

        let mount: MountParams = serde_json::from_value(serde_json::json!({
            "vault_id": "v", "mount_point": "X:"
        }))
        .unwrap();
        assert!(!mount.read_only);
        assert!(!mount.allow_other);
    }

    #[test]
    fn mount_status_serializes_snake_case() {
        assert_eq!(
            serde_json::to_value(MountStatus::Mounted).unwrap(),
            serde_json::json!("mounted")
        );
        assert_eq!(
            serde_json::to_value(MountStatus::Unmounting).unwrap(),
            serde_json::json!("unmounting")
        );
    }
}
