//! RPC method dispatch and handlers.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use filebox_core::crypto::key_export::KeyProtection;
use filebox_core::encoding::hex_encode;
use filebox_core::repo::temp::write_atomic;
use filebox_core::repo::VaultRepo;
use filebox_core::vault::{CreateOptions, VaultManager};
use filebox_ipc::events::{MountEvent, VaultEvent, EVENT_MOUNT, EVENT_VAULT};
use filebox_ipc::methods::*;
use filebox_ipc::protocol::{RpcRequest, RpcResponse};
use filebox_mount::{Vfs, VfsConfig};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use crate::config::{AppConfig, VaultRecord};
use crate::error::DaemonError;
use crate::mount_manager::{mount_platform, serial_from_vault_id, MountManager};
use crate::state::AppState;
use crate::sync_manager::{self, DaemonVfsSink};
use crate::vault_secret;

/// Dispatch an RPC request to its handler and build a response.
pub fn dispatch(state: &Arc<AppState>, request: &RpcRequest) -> RpcResponse {
    tracing::debug!(method = %request.method, "handling IPC request");
    match handle_method(state, &request.method, request.params.as_ref()) {
        Ok(result) => RpcResponse::ok(request.id, result),
        Err(err) => {
            let rpc_error = err.to_rpc_error();
            tracing::debug!(
                method = %request.method,
                code = rpc_error.code,
                kind = ?rpc_error.kind(),
                "IPC request failed"
            );
            RpcResponse::err(request.id, rpc_error)
        }
    }
}

fn handle_method(
    state: &Arc<AppState>,
    method: &str,
    params: Option<&Value>,
) -> Result<Value, DaemonError> {
    match method {
        SYSTEM_PING => handle_ping(state),
        SYSTEM_SHUTDOWN => {
            let _: ShutdownParams = parse_params(params)?;
            state.request_shutdown();
            Ok(json!({}))
        }
        SYSTEM_APP_INFO => handle_app_info(state),
        VAULT_LIST => handle_vault_list(state),
        VAULT_CREATE => handle_vault_create(state, parse_params(params)?),
        VAULT_REGISTER => handle_vault_register(state, parse_params(params)?),
        VAULT_IMPORT => handle_vault_import(state, parse_params(params)?),
        VAULT_UNLOCK => handle_vault_unlock(state, parse_params(params)?),
        VAULT_LOCK => handle_vault_lock(state, parse_params(params)?),
        VAULT_REMOVE => handle_vault_remove(state, parse_params(params)?),
        VAULT_STATUS => handle_vault_status(state, parse_params(params)?),
        VAULT_USAGE => handle_vault_usage(state, parse_params(params)?),
        MOUNT_MOUNT => handle_mount(state, parse_params(params)?),
        MOUNT_UNMOUNT => handle_unmount(state, parse_params(params)?),
        MOUNT_LIST => handle_mount_list(state),
        MOUNT_CANDIDATES => handle_mount_candidates(state, parse_params(params)?),
        KEY_EXPORT => handle_key_export(state, parse_params(params)?),
        KEY_CHANGE_PASSWORD => handle_key_change_password(state, parse_params(params)?),
        CONFIG_GET => handle_config_get(state),
        CONFIG_UPDATE => handle_config_update(state, parse_params(params)?),
        SYNC_ACCOUNTS_LIST => handle_sync_accounts_list(state),
        SYNC_ACCOUNT_ADD => handle_sync_account_add(state, parse_params(params)?),
        SYNC_ACCOUNT_UPDATE => handle_sync_account_update(state, parse_params(params)?),
        SYNC_ACCOUNT_REMOVE => handle_sync_account_remove(state, parse_params(params)?),
        SYNC_ACCOUNT_TEST => handle_sync_account_test(state, parse_params(params)?),
        SYNC_TARGETS_LIST => handle_sync_targets_list(state, parse_params(params)?),
        SYNC_TARGET_ADD => handle_sync_target_add(state, parse_params(params)?),
        SYNC_TARGET_UPDATE => handle_sync_target_update(state, parse_params(params)?),
        SYNC_TARGET_REMOVE => handle_sync_target_remove(state, parse_params(params)?),
        SYNC_TARGET_TEST => handle_sync_target_test(state, parse_params(params)?),
        SYNC_RUN => handle_sync_run(state, parse_params(params)?),
        SYNC_PAUSE => handle_sync_pause(state, parse_params(params)?),
        SYNC_RESUME => handle_sync_resume(state, parse_params(params)?),
        SYNC_STATUS => handle_sync_status(state, parse_params(params)?),
        SYNC_CONFLICTS_LIST => handle_sync_conflicts_list(state, parse_params(params)?),
        EVENTS_SUBSCRIBE => {
            let _: SubscribeParams = parse_params(params)?;
            Ok(json!({}))
        }
        other => Err(DaemonError::UnknownMethod(other.to_string())),
    }
}

fn parse_params<T: DeserializeOwned>(params: Option<&Value>) -> Result<T, DaemonError> {
    let value = match params {
        None | Some(Value::Null) => json!({}),
        Some(Value::Object(map)) => Value::Object(map.clone()),
        Some(_) => {
            return Err(DaemonError::InvalidParams(
                "params must be a JSON object".to_string(),
            ))
        }
    };
    serde_json::from_value(value)
        .map_err(|err| DaemonError::InvalidParams(format!("invalid params: {err}")))
}

fn to_json<T: Serialize>(value: &T) -> Result<Value, DaemonError> {
    serde_json::to_value(value)
        .map_err(|err| DaemonError::Internal(format!("failed to serialize response: {err}")))
}

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

fn absolute_path(input: &str) -> Result<PathBuf, DaemonError> {
    if input.trim().is_empty() {
        return Err(DaemonError::InvalidParams(
            "path must not be empty".to_string(),
        ));
    }
    std::path::absolute(input).map_err(DaemonError::Io)
}

fn new_mount_id() -> String {
    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    hex_encode(&bytes)
}

fn lock_admin(state: &AppState) -> std::sync::MutexGuard<'_, ()> {
    state.admin_lock.lock().unwrap_or_else(|e| e.into_inner())
}

fn handle_ping(state: &AppState) -> Result<Value, DaemonError> {
    to_json(&PingResult {
        version: env!("CARGO_PKG_VERSION").to_string(),
        pid: std::process::id(),
        uptime_secs: state.uptime_secs(),
    })
}

fn handle_app_info(state: &AppState) -> Result<Value, DaemonError> {
    let paths = state.paths();
    to_json(&AppInfoResult {
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
        home: paths.root().to_string_lossy().into_owned(),
        config_dir: paths.config_dir().to_string_lossy().into_owned(),
        logs_dir: paths.logs_dir().to_string_lossy().into_owned(),
        run_dir: paths.run_dir().to_string_lossy().into_owned(),
        data_dir: paths.data_dir().to_string_lossy().into_owned(),
        socket: state.endpoint().to_string(),
    })
}

fn vault_summary(record: &VaultRecord, unlocked: bool, mounts: &MountManager) -> VaultSummary {
    VaultSummary {
        id: record.id.clone(),
        name: record.name.clone(),
        storage_path: record.storage_path.clone(),
        created_at: record.created_at.clone(),
        locked: !unlocked,
        mounts: mounts.list_for_vault(&record.id),
        last_mount_point: record.last_mount_point.clone(),
    }
}

fn handle_vault_list(state: &Arc<AppState>) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
    let mounts = state.mounts.lock().unwrap_or_else(|e| e.into_inner());
    let summaries: Vec<VaultSummary> = vaults
        .records
        .iter()
        .map(|record| vault_summary(record, vaults.is_unlocked(&record.id), &mounts))
        .collect();
    to_json(&summaries)
}

fn register_created_vault(
    state: &AppState,
    session: filebox_core::vault::VaultSession,
    name: String,
    storage: PathBuf,
) -> Result<VaultSummary, DaemonError> {
    let vault_id = session.vault_id().to_string();
    let created_at = session.config().created_at.clone();
    let record = VaultRecord {
        id: vault_id.clone(),
        name,
        storage_path: storage.to_string_lossy().into_owned(),
        created_at,
        last_mounted_at: None,
        last_mount_point: None,
        remember_in_keyring: false,
    };
    let mut vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
    if vaults.record(&vault_id).is_some() {
        return Err(DaemonError::business(
            "VAULT_ALREADY_EXISTS",
            "vault is already registered",
        ));
    }
    vaults.records.push(record.clone());
    vaults.insert_session(vault_id.clone(), Arc::new(session));
    if let Err(err) = vaults.save(&state.paths) {
        vaults.records.retain(|r| r.id != vault_id);
        vaults.remove_session(&vault_id);
        return Err(err);
    }
    let summary = VaultSummary {
        id: record.id.clone(),
        name: record.name.clone(),
        storage_path: record.storage_path.clone(),
        created_at: record.created_at.clone(),
        locked: false,
        mounts: Vec::new(),
        last_mount_point: None,
    };
    drop(vaults);
    state.events.publish(
        EVENT_VAULT,
        &VaultEvent {
            vault_id,
            state: "unlocked".to_string(),
            error: None,
        },
    );
    Ok(summary)
}

fn handle_vault_create(
    state: &Arc<AppState>,
    params: VaultCreateParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let storage = absolute_path(&params.storage_path)?;
    let options = CreateOptions {
        kdf: params.kdf,
        ..CreateOptions::default()
    };
    let session = VaultManager::create(&storage, &params.password, options)?;
    let summary = register_created_vault(state, session, params.name, storage)?;
    let trust = state.config_snapshot().general.trust_this_machine;
    persist_vault_password(state, &summary.id, &params.password, trust);
    to_json(&summary)
}

fn handle_vault_register(
    state: &Arc<AppState>,
    params: VaultRegisterParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let storage = absolute_path(&params.storage_path)?;
    let config = filebox_core::vault::VaultConfig::load(&storage)?;
    let vault_id = config.vault_id.to_string();
    let mut vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = vaults.record(&vault_id) {
        let summary = VaultSummary {
            id: existing.id.clone(),
            name: existing.name.clone(),
            storage_path: existing.storage_path.clone(),
            created_at: existing.created_at.clone(),
            locked: true,
            mounts: Vec::new(),
            last_mount_point: existing.last_mount_point.clone(),
        };
        return to_json(&summary);
    }
    let record = VaultRecord {
        id: vault_id.clone(),
        name: if params.name.trim().is_empty() {
            storage
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Vault".to_string())
        } else {
            params.name
        },
        storage_path: storage.to_string_lossy().into_owned(),
        created_at: config.created_at.clone(),
        last_mounted_at: None,
        last_mount_point: None,
        remember_in_keyring: false,
    };
    vaults.records.push(record.clone());
    if let Err(err) = vaults.save(&state.paths) {
        vaults.records.retain(|r| r.id != vault_id);
        return Err(err);
    }
    let summary = VaultSummary {
        id: record.id,
        name: record.name,
        storage_path: record.storage_path,
        created_at: record.created_at,
        locked: true,
        mounts: Vec::new(),
        last_mount_point: None,
    };
    drop(vaults);
    to_json(&summary)
}

const MAX_KEY_CONTENT_BYTES: usize = 1024 * 1024;

fn write_uploaded_key(state: &AppState, content: &str) -> Result<PathBuf, DaemonError> {
    if content.len() > MAX_KEY_CONTENT_BYTES {
        return Err(DaemonError::InvalidParams(
            "key_content is too large (max 1 MiB)".to_string(),
        ));
    }
    let dir = state.paths().data_dir().join("tmp");
    std::fs::create_dir_all(&dir)?;
    let mut suffix = [0u8; 16];
    OsRng.fill_bytes(&mut suffix);
    let path = dir.join(format!("import-{}.fbkey", hex_encode(&suffix)));
    write_atomic(&path, content.as_bytes())?;
    Ok(path)
}

fn handle_vault_import(
    state: &Arc<AppState>,
    params: VaultImportParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let storage = absolute_path(&params.storage_path)?;
    let (key_path, uploaded) = match params.key_content.as_deref() {
        Some(content) => {
            if !params.key_file_path.trim().is_empty() {
                return Err(DaemonError::InvalidParams(
                    "provide either key_file_path or key_content, not both".to_string(),
                ));
            }
            (write_uploaded_key(state, content)?, true)
        }
        None => (absolute_path(&params.key_file_path)?, false),
    };
    let options = CreateOptions {
        kdf: params.kdf,
        ..CreateOptions::default()
    };
    let import_result = VaultManager::import_key_file(
        &storage,
        &key_path,
        params.key_passphrase.as_deref(),
        &params.new_password,
        options,
    );
    if uploaded {
        let _ = std::fs::remove_file(&key_path);
    }
    let session = import_result?;
    let summary = register_created_vault(state, session, params.name, storage)?;
    let trust = state.config_snapshot().general.trust_this_machine;
    persist_vault_password(state, &summary.id, &params.new_password, trust);
    to_json(&summary)
}

fn handle_vault_unlock(
    state: &Arc<AppState>,
    params: VaultUnlockParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let storage = {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        let Some(record) = vaults.record(&params.vault_id) else {
            return Err(DaemonError::business("NOT_FOUND", "vault not found"));
        };
        if vaults.is_unlocked(&params.vault_id) {
            return to_json(&VaultUnlockResult { mountable: true });
        }
        PathBuf::from(&record.storage_path)
    };
    let session = VaultManager::unlock(&storage, &params.password)?;
    if session.vault_id().to_string() != params.vault_id {
        return Err(DaemonError::business(
            "VAULT_ID_MISMATCH",
            "vault id does not match storage",
        ));
    }
    {
        let mut vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        vaults.insert_session(params.vault_id.clone(), Arc::new(session));
    }
    state.events.publish(
        EVENT_VAULT,
        &VaultEvent {
            vault_id: params.vault_id.clone(),
            state: "unlocked".to_string(),
            error: None,
        },
    );
    let persist = params.remember || state.config_snapshot().general.trust_this_machine;
    persist_vault_password(state, &params.vault_id, &params.password, persist);
    to_json(&VaultUnlockResult { mountable: true })
}

fn handle_vault_lock(state: &Arc<AppState>, params: VaultIdParams) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    {
        let mounts = state.mounts.lock().unwrap_or_else(|e| e.into_inner());
        if mounts.has_mount_for_vault(&params.vault_id) {
            return Err(DaemonError::business(
                "VAULT_MOUNTED",
                "unmount all mounts before locking the vault",
            ));
        }
    }
    let mut vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
    if vaults.record(&params.vault_id).is_none() {
        return Err(DaemonError::business("NOT_FOUND", "vault not found"));
    }
    let removed = vaults.remove_session(&params.vault_id);
    drop(vaults);
    if removed.is_some() {
        state.events.publish(
            EVENT_VAULT,
            &VaultEvent {
                vault_id: params.vault_id,
                state: "locked".to_string(),
                error: None,
            },
        );
    }
    Ok(json!({}))
}

fn handle_vault_remove(
    state: &Arc<AppState>,
    params: VaultRemoveParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    {
        let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        if manager.has_targets_for_vault(&params.vault_id) {
            return Err(DaemonError::business(
                "VAULT_HAS_SYNC_TARGETS",
                "remove sync targets for this vault before removing it",
            ));
        }
    }
    {
        let mounts = state.mounts.lock().unwrap_or_else(|e| e.into_inner());
        if mounts.has_mount_for_vault(&params.vault_id) {
            return Err(DaemonError::business(
                "VAULT_MOUNTED",
                "unmount all mounts before removing the vault",
            ));
        }
    }
    let mut vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
    let Some(record) = vaults.record(&params.vault_id).cloned() else {
        return Err(DaemonError::business("NOT_FOUND", "vault not found"));
    };
    vaults.records.retain(|r| r.id != params.vault_id);
    vaults.remove_session(&params.vault_id);
    if let Err(err) = vaults.save(&state.paths) {
        vaults.records.push(record.clone());
        return Err(err);
    }
    drop(vaults);
    if let Err(err) = vault_secret::delete_password(&state.paths, &params.vault_id) {
        tracing::warn!(
            vault_id = %params.vault_id,
            error = %err,
            "failed to remove stored vault password"
        );
    }
    if params.delete_data {
        std::fs::remove_dir_all(&record.storage_path)?;
    }
    state.events.publish(
        EVENT_VAULT,
        &VaultEvent {
            vault_id: params.vault_id,
            state: "removed".to_string(),
            error: None,
        },
    );
    Ok(json!({}))
}

fn handle_vault_status(state: &Arc<AppState>, params: VaultIdParams) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
    if vaults.record(&params.vault_id).is_none() {
        return Err(DaemonError::business("NOT_FOUND", "vault not found"));
    }
    let mounts = state.mounts.lock().unwrap_or_else(|e| e.into_inner());
    to_json(&VaultStatusResult {
        locked: !vaults.is_unlocked(&params.vault_id),
        mounts: mounts.list_for_vault(&params.vault_id),
        syncs: Vec::new(),
    })
}

fn directory_usage(root: &std::path::Path) -> std::io::Result<(u64, u64)> {
    let mut bytes = 0u64;
    let mut files = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
                files = files.saturating_add(1);
            }
        }
    }
    Ok((bytes, files))
}

fn handle_vault_usage(state: &Arc<AppState>, params: VaultIdParams) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let storage_path = {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        let Some(record) = vaults.record(&params.vault_id) else {
            return Err(DaemonError::business("NOT_FOUND", "vault not found"));
        };
        PathBuf::from(&record.storage_path)
    };
    if !storage_path.exists() {
        return Err(DaemonError::business(
            "NOT_FOUND",
            "vault storage directory does not exist",
        ));
    }
    let (total_bytes, file_count) = directory_usage(&storage_path)?;
    to_json(&VaultUsageResult {
        vault_id: params.vault_id,
        storage_path: storage_path.to_string_lossy().into_owned(),
        total_bytes,
        file_count,
    })
}

fn handle_mount_candidates(
    state: &Arc<AppState>,
    params: VaultIdParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let saved = {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        let record = vaults
            .record(&params.vault_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "vault not found"))?;
        record.last_mount_point.clone()
    };
    #[cfg(windows)]
    let mounts = state.mounts.lock().unwrap_or_else(|e| e.into_inner());
    let mut candidates: Vec<String> = Vec::new();
    if let Some(saved) = saved
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        candidates.push(saved.to_string());
    }
    #[cfg(windows)]
    {
        for code in (b'D'..=b'Z').rev() {
            let drive = format!("{}:", code as char);
            if candidates
                .iter()
                .any(|item| item.eq_ignore_ascii_case(&drive))
            {
                continue;
            }
            let root = format!("{drive}\\");
            if !std::path::Path::new(&root).exists() && !mounts.is_mount_point_used(&drive) {
                candidates.push(drive);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let default_dir = state
            .paths()
            .data_dir()
            .join("mounts")
            .join(&params.vault_id);
        if !candidates
            .iter()
            .any(|item| item == &default_dir.to_string_lossy())
        {
            let _ = std::fs::create_dir_all(&default_dir);
            candidates.push(default_dir.to_string_lossy().into_owned());
        }
    }
    to_json(&MountCandidatesResult {
        vault_id: params.vault_id,
        platform: if cfg!(windows) { "windows" } else { "unix" }.to_string(),
        saved_mount_point: saved,
        candidates,
    })
}

fn handle_mount(state: &Arc<AppState>, params: MountParams) -> Result<Value, DaemonError> {
    let info = mount_vault(state, params)?;
    to_json(&info)
}

/// Mount a vault for `params`; acquires the admin lock internally so startup
/// auto-mount and `mount.mount` share identical validation and event handling.
pub(crate) fn mount_vault(
    state: &Arc<AppState>,
    params: MountParams,
) -> Result<MountInfo, DaemonError> {
    let _admin = lock_admin(state);
    let config = state
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let session = {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        if vaults.record(&params.vault_id).is_none() {
            return Err(DaemonError::business("NOT_FOUND", "vault not found"));
        }
        vaults.session(&params.vault_id).ok_or_else(|| {
            DaemonError::business("VAULT_LOCKED", "vault must be unlocked before mounting")
        })?
    };
    let mount_point = params.mount_point.trim().to_string();
    if mount_point.is_empty() {
        return Err(DaemonError::InvalidParams(
            "mount_point must not be empty".to_string(),
        ));
    }
    {
        let mounts = state.mounts.lock().unwrap_or_else(|e| e.into_inner());
        if mounts.is_mount_point_used(&mount_point) {
            return Err(DaemonError::business(
                "MOUNT_POINT_BUSY",
                "mount point is already in use",
            ));
        }
    }

    let vfs_config = VfsConfig {
        uid: config.mount.default_uid,
        gid: config.mount.default_gid,
        read_only: params.read_only,
        attr_ttl: Duration::from_millis(config.general.attr_ttl_ms),
        event_sink: Some(Arc::new(DaemonVfsSink {
            state: Arc::downgrade(state),
            vault_id: params.vault_id.clone(),
        })),
        ..VfsConfig::default()
    };
    let repo = VaultRepo::from_arc(session);
    let vfs = Arc::new(Vfs::new(repo, vfs_config));
    let serial = serial_from_vault_id(&params.vault_id);
    let runtime = mount_platform(
        vfs,
        &mount_point,
        params.read_only,
        params.allow_other,
        "FileBox",
        serial,
    )?;

    let mount_id = new_mount_id();
    let started_at = now_rfc3339();
    let info = MountInfo {
        mount_id: mount_id.clone(),
        vault_id: params.vault_id.clone(),
        mount_point: mount_point.clone(),
        read_only: params.read_only,
        status: MountStatus::Mounted,
        started_at: started_at.clone(),
        error: None,
    };
    {
        let mut mounts = state.mounts.lock().unwrap_or_else(|e| e.into_inner());
        mounts.insert(info.clone(), runtime);
    }
    {
        let mut vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(record) = vaults.record_mut(&params.vault_id) {
            record.last_mounted_at = Some(started_at);
            record.last_mount_point = Some(mount_point.clone());
            if let Err(err) = vaults.save(&state.paths) {
                tracing::warn!(error = %err, "failed to persist last mount point");
            }
        }
    }
    state.events.publish(
        EVENT_MOUNT,
        &MountEvent {
            mount_id: mount_id.clone(),
            vault_id: params.vault_id,
            status: MountStatus::Mounted,
            mount_point,
            error: None,
        },
    );
    Ok(info)
}

fn handle_unmount(state: &Arc<AppState>, params: MountIdParams) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let mut mounts = state.mounts.lock().unwrap_or_else(|e| e.into_inner());
    let index = mounts
        .find_index(&params.mount_id)
        .ok_or_else(|| DaemonError::business("NOT_FOUND", "mount not found"))?;
    let unmount_result = mounts
        .get(index)
        .map(|entry| entry.runtime.unmount())
        .unwrap_or_else(|| Err("mount disappeared".to_string()));
    match unmount_result {
        Ok(()) => {
            let removed = mounts
                .remove(index)
                .ok_or_else(|| DaemonError::business("NOT_FOUND", "mount not found"))?;
            let mut info = removed.info.clone();
            info.status = MountStatus::Stopped;
            info.error = None;
            drop(mounts);
            drop(removed);
            state.events.publish(
                EVENT_MOUNT,
                &MountEvent {
                    mount_id: info.mount_id,
                    vault_id: info.vault_id,
                    status: MountStatus::Stopped,
                    mount_point: info.mount_point,
                    error: None,
                },
            );
            Ok(json!({}))
        }
        Err(message) => {
            let (vault_id, mount_point) = if let Some(entry) = mounts.get_mut(index) {
                entry.info.status = MountStatus::Error;
                entry.info.error = Some(message.clone());
                (entry.info.vault_id.clone(), entry.info.mount_point.clone())
            } else {
                (String::new(), String::new())
            };
            drop(mounts);
            state.events.publish(
                EVENT_MOUNT,
                &MountEvent {
                    mount_id: params.mount_id,
                    vault_id,
                    status: MountStatus::Error,
                    mount_point,
                    error: Some(message.clone()),
                },
            );
            Err(DaemonError::business(
                "MOUNT_UNMOUNT_FAILED",
                format!("failed to unmount: {message}"),
            ))
        }
    }
}

fn handle_mount_list(state: &Arc<AppState>) -> Result<Value, DaemonError> {
    let mounts = state.mounts.lock().unwrap_or_else(|e| e.into_inner());
    to_json(&mounts.list())
}

fn handle_key_export(state: &Arc<AppState>, params: KeyExportParams) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let protection = match params.protection.as_str() {
        "passphrase" => KeyProtection::Passphrase,
        "none" => {
            if !params.confirm_insecure {
                return Err(DaemonError::InvalidParams(
                    "unprotected key export requires confirm_insecure=true".to_string(),
                ));
            }
            KeyProtection::None
        }
        other => {
            return Err(DaemonError::InvalidParams(format!(
                "invalid protection '{other}' (expected 'passphrase' or 'none')"
            )))
        }
    };
    if matches!(protection, KeyProtection::Passphrase)
        && params
            .passphrase
            .as_deref()
            .map(|value| value.is_empty())
            .unwrap_or(true)
    {
        return Err(DaemonError::InvalidParams(
            "passphrase is required for protected key export".to_string(),
        ));
    }
    let session = {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        if vaults.record(&params.vault_id).is_none() {
            return Err(DaemonError::business("NOT_FOUND", "vault not found"));
        }
        vaults.session(&params.vault_id).ok_or_else(|| {
            DaemonError::business("VAULT_LOCKED", "vault must be unlocked for key export")
        })?
    };
    let out_path = absolute_path(&params.out_path)?;
    let outcome = VaultManager::export_key(
        &session,
        &out_path,
        protection,
        params.passphrase.as_deref(),
    )?;
    to_json(&KeyExportResult {
        path: outcome.path.to_string_lossy().into_owned(),
        checksum: outcome.checksum,
    })
}

fn handle_key_change_password(
    state: &Arc<AppState>,
    params: KeyChangePasswordParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let (storage, remembered) = {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        let Some(record) = vaults.record(&params.vault_id) else {
            return Err(DaemonError::business("NOT_FOUND", "vault not found"));
        };
        (
            PathBuf::from(&record.storage_path),
            record.remember_in_keyring,
        )
    };
    VaultManager::change_password(&storage, &params.old_password, &params.new_password)?;
    let trust = state.config_snapshot().general.trust_this_machine;
    persist_vault_password(
        state,
        &params.vault_id,
        &params.new_password,
        trust || remembered,
    );
    Ok(json!({}))
}

fn handle_config_get(state: &Arc<AppState>) -> Result<Value, DaemonError> {
    let config = state.config.read().unwrap_or_else(|e| e.into_inner());
    to_json(&config.to_get_result())
}

fn handle_config_update(
    state: &Arc<AppState>,
    params: ConfigUpdateParams,
) -> Result<Value, DaemonError> {
    if let Some(bind) = &params.web_bind {
        filebox_web::parse_loopback_bind(bind).map_err(DaemonError::InvalidParams)?;
    }
    let _admin = lock_admin(state);
    let view = {
        let mut config = state.config.write().unwrap_or_else(|e| e.into_inner());
        apply_config_update(&mut config, &params);
        config.save(&state.paths)?;
        config.to_get_result()
    };
    if params.trust_this_machine == Some(false) {
        clear_stored_vault_passwords(state);
    }
    to_json(&view)
}

/// Store or remove the vault unlock password and keep the registry's
/// `remember_in_keyring` flag in sync with what is actually persisted.
fn persist_vault_password(state: &AppState, vault_id: &str, password: &str, persist: bool) {
    let stored = if persist {
        match vault_secret::store_password(&state.paths, vault_id, password) {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(
                    vault_id = %vault_id,
                    error = %err,
                    "failed to store vault password on this machine"
                );
                false
            }
        }
    } else {
        if let Err(err) = vault_secret::delete_password(&state.paths, vault_id) {
            tracing::warn!(
                vault_id = %vault_id,
                error = %err,
                "failed to remove stored vault password"
            );
        }
        false
    };
    let mut vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(record) = vaults.record_mut(vault_id) {
        if record.remember_in_keyring != stored {
            record.remember_in_keyring = stored;
            if let Err(err) = vaults.save(&state.paths) {
                tracing::warn!(error = %err, "failed to persist vault registry");
            }
        }
    }
}

/// Revoke "trust this machine": drop every stored vault password and flag.
fn clear_stored_vault_passwords(state: &AppState) {
    let ids: Vec<String> = {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        vaults
            .records
            .iter()
            .map(|record| record.id.clone())
            .collect()
    };
    for vault_id in &ids {
        if let Err(err) = vault_secret::delete_password(&state.paths, vault_id) {
            tracing::warn!(
                vault_id = %vault_id,
                error = %err,
                "failed to clear stored vault password"
            );
        }
    }
    let mut vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
    let mut changed = false;
    for record in &mut vaults.records {
        if record.remember_in_keyring {
            record.remember_in_keyring = false;
            changed = true;
        }
    }
    if changed {
        if let Err(err) = vaults.save(&state.paths) {
            tracing::warn!(error = %err, "failed to persist vault registry");
        }
    }
}

fn apply_config_update(config: &mut AppConfig, params: &ConfigUpdateParams) {
    if let Some(language) = &params.language {
        config.general.language = language.clone();
    }
    if let Some(log_level) = &params.log_level {
        config.general.log_level = log_level.clone();
    }
    if let Some(attr_ttl_ms) = params.attr_ttl_ms {
        config.general.attr_ttl_ms = attr_ttl_ms;
    }
    if let Some(uid) = params.mount_default_uid {
        config.mount.default_uid = uid;
    }
    if let Some(gid) = params.mount_default_gid {
        config.mount.default_gid = gid;
    }
    if let Some(enabled) = params.web_enabled {
        config.web.enabled = enabled;
    }
    if let Some(bind) = &params.web_bind {
        config.web.bind = bind.clone();
    }
    if let Some(port) = params.web_port {
        config.web.port = port;
    }
    if let Some(trust) = params.trust_this_machine {
        config.general.trust_this_machine = trust;
    }
}

fn handle_sync_accounts_list(state: &Arc<AppState>) -> Result<Value, DaemonError> {
    let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    to_json(&manager.list_accounts())
}

fn sync_account_info(
    state: &Arc<AppState>,
    account_id: &str,
) -> Result<SyncAccountInfo, DaemonError> {
    let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    manager
        .list_accounts()
        .into_iter()
        .find(|account| account.id == account_id)
        .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync account not found"))
}

fn handle_sync_account_add(
    state: &Arc<AppState>,
    params: SyncAccountAddParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let account = {
        let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        manager.add_account(&state.paths, params)?
    };
    let info = sync_account_info(state, &account.id)?;
    to_json(&info)
}

fn handle_sync_account_update(
    state: &Arc<AppState>,
    params: SyncAccountUpdateParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let account = {
        let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        manager.update_account(&state.paths, &params.account_id, params.patch)?
    };
    let info = sync_account_info(state, &account.id)?;
    to_json(&info)
}

fn handle_sync_account_remove(
    state: &Arc<AppState>,
    params: SyncAccountIdParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    manager.remove_account(&state.paths, &params.account_id)?;
    Ok(json!({}))
}

fn run_backend_test(
    state: &Arc<AppState>,
    backend: Arc<dyn filebox_sync::RemoteBackend>,
) -> Result<Value, DaemonError> {
    let handle = state
        .runtime_handle()
        .ok_or_else(|| DaemonError::Internal("no async runtime for sync test".to_string()))?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    handle.spawn(async move {
        let result = sync_manager::run_ping(backend).await;
        let _ = tx.send(result);
    });
    let result = rx
        .recv_timeout(Duration::from_secs(20))
        .map_err(|_| DaemonError::business("SYNC_TIMEOUT", "sync connection test timed out"))?;
    to_json(&result)
}

fn handle_sync_account_test(
    state: &Arc<AppState>,
    params: SyncAccountIdParams,
) -> Result<Value, DaemonError> {
    let backend = sync_manager::backend_for_account(state, &params.account_id)?;
    run_backend_test(state, backend)
}

fn sync_target_info(state: &AppState, target_id: &str) -> Result<SyncTargetInfo, DaemonError> {
    let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    let vault_id = manager
        .target_vault_id(target_id)
        .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))?;
    manager
        .list_targets(Some(&vault_id))
        .into_iter()
        .find(|info| info.id == target_id)
        .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))
}

fn handle_sync_targets_list(
    state: &Arc<AppState>,
    params: SyncTargetsListParams,
) -> Result<Value, DaemonError> {
    let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    let targets = manager.list_targets(params.vault_id.as_deref());
    to_json(&targets)
}

fn handle_sync_target_add(
    state: &Arc<AppState>,
    params: SyncTargetAddParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        if vaults.record(&params.vault_id).is_none() {
            return Err(DaemonError::business("NOT_FOUND", "vault not found"));
        }
    }
    let record = {
        let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        manager.add_target(&state.paths, params)?
    };
    sync_manager::ensure_worker(state, &record.id);
    let info = sync_target_info(state, &record.id)?;
    to_json(&info)
}

fn handle_sync_target_update(
    state: &Arc<AppState>,
    params: SyncTargetUpdateParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let record = {
        let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        manager.update_target(&state.paths, &params.target_id, params.patch)?
    };
    sync_manager::ensure_worker(state, &record.id);
    let info = sync_target_info(state, &record.id)?;
    to_json(&info)
}

fn handle_sync_target_remove(
    state: &Arc<AppState>,
    params: SyncTargetRemoveParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let vault_id = {
        let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        manager
            .target_vault_id(&params.target_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))?
    };
    {
        let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        manager.remove_target(&state.paths, &params.target_id, params.delete_state_db)?;
    }
    if params.delete_state_db {
        sync_manager::remove_state_db_with_retry(&state.paths, &vault_id, &params.target_id)?;
    }
    Ok(json!({}))
}

fn handle_sync_target_test(
    state: &Arc<AppState>,
    params: SyncTargetIdParams,
) -> Result<Value, DaemonError> {
    let backend = sync_manager::backend_for_target(state, &params.target_id)?;
    run_backend_test(state, backend)
}

fn handle_sync_run(
    state: &Arc<AppState>,
    params: SyncTargetIdParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    sync_manager::ensure_worker(state, &params.target_id);
    {
        let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        manager.trigger_run(&params.target_id)?;
    }
    to_json(&SyncRunResult { started: true })
}

fn handle_sync_pause(
    state: &Arc<AppState>,
    params: SyncTargetIdParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    manager.set_paused(&params.target_id, true)?;
    Ok(json!({}))
}

fn handle_sync_resume(
    state: &Arc<AppState>,
    params: SyncTargetIdParams,
) -> Result<Value, DaemonError> {
    let _admin = lock_admin(state);
    let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    manager.set_paused(&params.target_id, false)?;
    Ok(json!({}))
}

fn handle_sync_status(
    state: &Arc<AppState>,
    params: SyncTargetIdParams,
) -> Result<Value, DaemonError> {
    let mut manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
    let status = manager.status(&params.target_id)?;
    to_json(&status)
}

fn handle_sync_conflicts_list(
    state: &Arc<AppState>,
    params: SyncTargetIdParams,
) -> Result<Value, DaemonError> {
    let vault_id = {
        let manager = state.sync.lock().unwrap_or_else(|e| e.into_inner());
        manager
            .target_vault_id(&params.target_id)
            .ok_or_else(|| DaemonError::business("NOT_FOUND", "sync target not found"))?
    };
    let conflicts = sync_manager::list_conflicts(state.paths(), &params.target_id, &vault_id)?;
    to_json(&conflicts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_parsing_and_serialization() {
        let params: MountParams = parse_params(Some(&json!({
            "vault_id": "v1", "mount_point": "X:"
        })))
        .unwrap();
        assert_eq!(params.vault_id, "v1");
        assert!(parse_params::<MountParams>(Some(&json!([]))).is_err());

        let empty: ShutdownParams = parse_params(None).unwrap();
        assert!(!empty.force);
        let json = to_json(&PingResult {
            version: "1.0".into(),
            pid: 1,
            uptime_secs: 2,
        })
        .unwrap();
        assert_eq!(json["pid"], 1);
    }

    #[test]
    fn config_update_applies_fields() {
        let mut config = AppConfig::default();
        apply_config_update(
            &mut config,
            &ConfigUpdateParams {
                language: Some("en-US".into()),
                log_level: Some("debug".into()),
                attr_ttl_ms: Some(250),
                mount_default_uid: Some(1001),
                mount_default_gid: Some(1002),
                web_enabled: Some(false),
                web_bind: Some("127.0.0.2".into()),
                web_port: Some(25000),
                trust_this_machine: Some(true),
            },
        );
        let view = config.to_get_result();
        assert_eq!(view.language, "en-US");
        assert_eq!(view.log_level, "debug");
        assert_eq!(view.attr_ttl_ms, 250);
        assert_eq!(view.mount_default_uid, 1001);
        assert_eq!(view.mount_default_gid, 1002);
        assert!(!view.web_enabled);
        assert_eq!(view.web_bind, "127.0.0.2");
        assert_eq!(view.web_port, 25000);
        assert!(view.trust_this_machine);
    }

    #[test]
    fn mount_id_and_timestamp_helpers() {
        let id = new_mount_id();
        assert_eq!(id.len(), 16);
        assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(id, new_mount_id());
        assert!(now_rfc3339().ends_with('Z'));
        assert!(absolute_path("   ").is_err());
        assert!(absolute_path("some/path").unwrap().is_absolute());
    }
}
