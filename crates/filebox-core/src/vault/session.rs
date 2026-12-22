//! Unlocked vault session holding master key and derived subkeys.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::crypto::master_key::{MasterKey, Subkeys};
use crate::error::Result;
use crate::vault::config::VaultConfig;
use crate::vault::id::VaultId;

/// An unlocked vault. Dropping the session releases (and zeroizes) key material.
pub struct VaultSession {
    root: PathBuf,
    config: VaultConfig,
    master_key: MasterKey,
    subkeys: Subkeys,
}

impl VaultSession {
    /// Build a session from a validated config and unlocked master key.
    pub fn new(root: PathBuf, config: VaultConfig, master_key: MasterKey) -> Result<Self> {
        let subkeys = master_key.derive_subkeys(config.vault_id.as_bytes())?;
        Ok(Self {
            root,
            config,
            master_key,
            subkeys,
        })
    }

    /// Vault identifier.
    pub fn vault_id(&self) -> VaultId {
        self.config.vault_id
    }

    /// Vault storage root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Validated vault configuration.
    pub fn config(&self) -> &VaultConfig {
        &self.config
    }

    /// Derived purpose-specific subkeys.
    pub fn subkeys(&self) -> &Subkeys {
        &self.subkeys
    }

    /// Borrow the master key (crate-internal: key export / password change).
    pub(crate) fn master_key(&self) -> &MasterKey {
        &self.master_key
    }

    /// Explicitly lock the vault by consuming the session.
    pub fn lock(self) {
        drop(self);
    }
}

impl fmt::Debug for VaultSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultSession")
            .field("vault_id", &self.config.vault_id)
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}
