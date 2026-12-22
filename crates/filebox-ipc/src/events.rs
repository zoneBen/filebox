//! Server-pushed event notification method names and payloads.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::methods::MountStatus;

pub const EVENT_VAULT: &str = "event.vault";
pub const EVENT_MOUNT: &str = "event.mount";
pub const EVENT_SYNC: &str = "event.sync";
pub const EVENT_CONFLICT: &str = "event.conflict";
pub const EVENT_TOAST: &str = "event.toast";

/// Vault lock/unlock/registration event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultEvent {
    pub vault_id: String,
    /// e.g. `"locked"` or `"unlocked"`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Mount status change event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountEvent {
    pub mount_id: String,
    pub vault_id: String,
    pub status: MountStatus,
    pub mount_point: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Sync progress/result event (reserved for M5).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncEvent {
    pub target_id: String,
    pub phase: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Conflict detected event (reserved for M5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictEvent {
    pub target_id: String,
    pub rel_path: String,
    pub conflict_path: String,
}

/// User-facing toast event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToastEvent {
    pub level: String,
    pub title: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_payloads_roundtrip() {
        let vault = VaultEvent {
            vault_id: "v1".into(),
            state: "locked".into(),
            error: None,
        };
        let value = serde_json::to_value(&vault).unwrap();
        assert!(value.get("error").is_none());
        assert_eq!(serde_json::from_value::<VaultEvent>(value).unwrap(), vault);

        let mount = MountEvent {
            mount_id: "m1".into(),
            vault_id: "v1".into(),
            status: MountStatus::Mounted,
            mount_point: "X:".into(),
            error: None,
        };
        let value = serde_json::to_value(&mount).unwrap();
        assert_eq!(value["status"], "mounted");
        assert_eq!(serde_json::from_value::<MountEvent>(value).unwrap(), mount);

        let toast = ToastEvent {
            level: "info".into(),
            title: "Mounted".into(),
            message: "done".into(),
        };
        assert_eq!(serde_json::to_value(&toast).unwrap()["level"], "info");
    }
}
