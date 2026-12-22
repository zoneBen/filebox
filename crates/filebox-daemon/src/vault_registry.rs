//! Runtime vault registry: persisted records plus unlocked sessions.

use std::collections::HashMap;
use std::sync::Arc;

use filebox_core::config::AppPaths;
use filebox_core::vault::VaultSession;

use crate::config::{VaultRecord, VaultRegistryFile};
use crate::error::DaemonError;

/// In-memory vault state (records are persisted, sessions are not).
#[derive(Default)]
pub struct VaultRuntime {
    pub records: Vec<VaultRecord>,
    pub sessions: HashMap<String, Arc<VaultSession>>,
}

impl VaultRuntime {
    /// Build runtime state from persisted records (all vaults start locked).
    pub fn new(records: Vec<VaultRecord>) -> Self {
        Self {
            records,
            sessions: HashMap::new(),
        }
    }

    /// Find a record by vault id.
    pub fn record(&self, vault_id: &str) -> Option<&VaultRecord> {
        self.records.iter().find(|record| record.id == vault_id)
    }

    /// Find a mutable record by vault id.
    pub fn record_mut(&mut self, vault_id: &str) -> Option<&mut VaultRecord> {
        self.records.iter_mut().find(|record| record.id == vault_id)
    }

    /// Unlocked session for a vault, if any.
    pub fn session(&self, vault_id: &str) -> Option<Arc<VaultSession>> {
        self.sessions.get(vault_id).cloned()
    }

    /// Whether a vault is currently unlocked.
    pub fn is_unlocked(&self, vault_id: &str) -> bool {
        self.sessions.contains_key(vault_id)
    }

    /// Insert/replace an unlocked session.
    pub fn insert_session(&mut self, vault_id: String, session: Arc<VaultSession>) {
        self.sessions.insert(vault_id, session);
    }

    /// Remove an unlocked session (returns it if present).
    pub fn remove_session(&mut self, vault_id: &str) -> Option<Arc<VaultSession>> {
        self.sessions.remove(vault_id)
    }

    /// Persist records to `vaults.json`.
    pub fn save(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        let file = VaultRegistryFile {
            version: 1,
            vaults: self.records.clone(),
        };
        file.save(paths)
    }
}
