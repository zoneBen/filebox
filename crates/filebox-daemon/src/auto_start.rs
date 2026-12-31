//! Startup auto unlock and remount for trusted machines.
//!
//! When `general.trust_this_machine` is enabled (or a vault was explicitly
//! remembered), the daemon unlocks matching vaults with their stored unlock
//! password and remounts them at the last successful mount point. Failures are
//! logged and never block the daemon or other vaults.

use std::path::Path;
use std::sync::Arc;

use filebox_core::vault::VaultManager;
use filebox_ipc::events::{VaultEvent, EVENT_VAULT};
use filebox_ipc::methods::MountParams;

use crate::config::VaultRecord;
use crate::handlers::mount_vault;
use crate::state::AppState;
use crate::vault_secret;

/// Unlock vaults that have a stored credential and remount their last mount
/// point. Intended to run once right after the daemon has bound its endpoint.
pub fn auto_unlock_and_mount(state: &Arc<AppState>) {
    let trust = state.config_snapshot().general.trust_this_machine;
    let records: Vec<VaultRecord> = {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        vaults
            .records
            .iter()
            .filter(|record| trust || record.remember_in_keyring)
            .cloned()
            .collect()
    };
    for record in records {
        if state.is_shutdown_requested() {
            break;
        }
        if let Err(err) = auto_process_vault(state, &record) {
            tracing::warn!(
                vault_id = %record.id,
                error = %err,
                "startup auto unlock skipped for vault"
            );
        }
    }
}

fn auto_process_vault(state: &Arc<AppState>, record: &VaultRecord) -> Result<(), String> {
    {
        let vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        if vaults.is_unlocked(&record.id) {
            return Ok(());
        }
    }
    let password = match vault_secret::load_password(&state.paths, &record.id)? {
        Some(password) => password,
        None => return Ok(()),
    };
    let session = VaultManager::unlock(Path::new(&record.storage_path), &password)
        .map_err(|err| format!("unlock failed: {err}"))?;
    if session.vault_id().to_string() != record.id {
        return Err("vault id does not match storage".to_string());
    }
    {
        let mut vaults = state.vaults.lock().unwrap_or_else(|e| e.into_inner());
        if vaults.record(&record.id).is_none() {
            return Err("vault is no longer registered".to_string());
        }
        if vaults.is_unlocked(&record.id) {
            return Ok(());
        }
        vaults.insert_session(record.id.clone(), Arc::new(session));
    }
    state.events.publish(
        EVENT_VAULT,
        &VaultEvent {
            vault_id: record.id.clone(),
            state: "unlocked".to_string(),
            error: None,
        },
    );
    tracing::info!(vault_id = %record.id, "auto-unlocked vault on startup");

    let mount_point = record.last_mount_point.clone().unwrap_or_default();
    let mount_point = mount_point.trim().to_string();
    if mount_point.is_empty() {
        return Ok(());
    }
    let params = MountParams {
        vault_id: record.id.clone(),
        mount_point: mount_point.clone(),
        read_only: false,
        allow_other: false,
    };
    match mount_vault(state, params) {
        Ok(info) => tracing::info!(
            vault_id = %record.id,
            mount_id = %info.mount_id,
            mount_point = %info.mount_point,
            "auto-mounted vault on startup"
        ),
        Err(err) => tracing::warn!(
            vault_id = %record.id,
            mount_point = %mount_point,
            error = %err,
            "auto-mount failed on startup"
        ),
    }
    Ok(())
}
