//! Vault configuration `.filebox/vault.json`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::constants::{
    DEFAULT_CHUNK_SIZE, DIR_META_FILE, VAULT_CONFIG_FILE, VAULT_CONFIG_VERSION, VAULT_DIR,
    VAULT_FORMAT,
};
use crate::crypto::kdf::KdfParams;
use crate::crypto::wrap::WrappedKey;
use crate::error::{Error, Result};
use crate::util::is_valid_rfc3339;
use crate::vault::fsutil;
use crate::vault::id::VaultId;

/// Parsed `vault.json` document.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultConfig {
    /// Must equal [`VAULT_FORMAT`].
    pub format: String,
    /// Must equal [`VAULT_CONFIG_VERSION`].
    pub version: u8,
    /// Vault identifier (hex string in JSON).
    pub vault_id: VaultId,
    /// Creation timestamp (RFC 3339).
    pub created_at: String,
    /// Plaintext chunk size; must be 4096 in v1.
    pub chunk_size: u32,
    /// Argon2id parameters (including salt) protecting the master key wrap.
    pub kdf: KdfParams,
    /// AES-256-GCM wrapped master key.
    pub master_key_wrap: WrappedKey,
}

impl VaultConfig {
    /// Construct a config with current format defaults.
    pub fn new(
        vault_id: VaultId,
        kdf: KdfParams,
        master_key_wrap: WrappedKey,
        created_at: String,
    ) -> Self {
        Self {
            format: VAULT_FORMAT.to_string(),
            version: VAULT_CONFIG_VERSION,
            vault_id,
            created_at,
            chunk_size: DEFAULT_CHUNK_SIZE as u32,
            kdf,
            master_key_wrap,
        }
    }

    /// Validate schema, version, timestamp, chunk size, KDF and wrap fields.
    pub fn validate(&self) -> Result<()> {
        if self.format != VAULT_FORMAT {
            return Err(Error::InvalidConfig("unexpected format identifier"));
        }
        if self.version != VAULT_CONFIG_VERSION {
            return Err(Error::InvalidConfig("unsupported vault version"));
        }
        if !is_valid_rfc3339(&self.created_at) {
            return Err(Error::InvalidConfig("created_at must be RFC 3339"));
        }
        if self.chunk_size != DEFAULT_CHUNK_SIZE as u32 {
            return Err(Error::InvalidConfig("unsupported chunk_size"));
        }
        self.kdf.validate()?;
        self.master_key_wrap.validate()?;
        Ok(())
    }

    /// Directory holding vault bookkeeping files: `<root>/.filebox`.
    pub fn vault_dir(root: &Path) -> PathBuf {
        root.join(VAULT_DIR)
    }

    /// Path of `vault.json`: `<root>/.filebox/vault.json`.
    pub fn config_path(root: &Path) -> PathBuf {
        Self::vault_dir(root).join(VAULT_CONFIG_FILE)
    }

    /// Path of root directory metadata: `<root>/.filebox-dir`.
    pub fn root_dir_meta_path(root: &Path) -> PathBuf {
        root.join(DIR_META_FILE)
    }

    /// Load and validate `vault.json` from a vault root directory.
    pub fn load(root: &Path) -> Result<Self> {
        let path = Self::config_path(root);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(Error::VaultNotFound)
            }
            Err(err) => return Err(Error::Io(err)),
        };
        let config: Self = serde_json::from_str(&text)
            .map_err(|_| Error::InvalidConfig("vault.json is malformed"))?;
        config.validate()?;
        Ok(config)
    }

    /// Atomically write `vault.json` (mode 0600 on Unix).
    pub fn save_atomic(&self, root: &Path) -> Result<()> {
        self.validate()?;
        let dir = Self::vault_dir(root);
        std::fs::create_dir_all(&dir)?;
        let json = serde_json::to_vec_pretty(self)?;
        fsutil::write_atomic(&Self::config_path(root), &json, 0o600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constants::{KEY_LEN, WRAP_ALGORITHM};

    fn sample_config() -> VaultConfig {
        let kdf = KdfParams::from_salt(64, 1, 1, [0u8; 16]);
        let wrap = WrappedKey {
            algorithm: WRAP_ALGORITHM.to_string(),
            nonce: vec![0u8; 12],
            ciphertext: vec![0u8; 48],
        };
        VaultConfig::new(
            VaultId::from_bytes([1u8; 16]),
            kdf,
            wrap,
            "2026-12-22T08:00:00Z".to_string(),
        )
    }

    #[test]
    fn json_roundtrip_and_validation() {
        let config = sample_config();
        config.validate().unwrap();
        let json = serde_json::to_string_pretty(&config).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["format"], "filebox-vault");
        assert_eq!(value["version"], 1);
        assert_eq!(value["chunk_size"], 4096);
        assert_eq!(value["vault_id"], "01".repeat(16));
        let parsed: VaultConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.vault_id, config.vault_id);
        assert_eq!(parsed.kdf, config.kdf);
    }

    #[test]
    fn validation_rejects_bad_fields() {
        let mut c = sample_config();
        c.format = "other".into();
        assert!(c.validate().is_err());

        let mut c = sample_config();
        c.version = 2;
        assert!(c.validate().is_err());

        let mut c = sample_config();
        c.created_at = "yesterday".into();
        assert!(c.validate().is_err());

        let mut c = sample_config();
        c.chunk_size = 8192;
        assert!(c.validate().is_err());

        let mut c = sample_config();
        c.kdf.salt = vec![0u8; 8];
        assert!(c.validate().is_err());

        let mut c = sample_config();
        c.master_key_wrap.ciphertext = vec![0u8; KEY_LEN];
        assert!(c.validate().is_err());
    }

    #[test]
    fn save_load_and_missing() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(matches!(
            VaultConfig::load(tmp.path()),
            Err(Error::VaultNotFound)
        ));
        let config = sample_config();
        config.save_atomic(tmp.path()).unwrap();
        assert!(VaultConfig::config_path(tmp.path()).exists());
        let loaded = VaultConfig::load(tmp.path()).unwrap();
        assert_eq!(loaded.vault_id, config.vault_id);
    }
}
