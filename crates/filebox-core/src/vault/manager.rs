//! Vault lifecycle: create, unlock, change password, export/import recovery key.

use std::fs;
use std::path::{Path, PathBuf};

use crate::constants::{DEFAULT_CHUNK_SIZE, DIR_META_FILE};
use crate::crypto::kdf::KdfParams;
use crate::crypto::key_export::{self, ImportedKey, KeyProtection};
use crate::crypto::master_key::MasterKey;
use crate::crypto::wrap::{unwrap_master_key, wrap_master_key};
use crate::error::{Error, Result};
use crate::format::dir_meta::{generate_dir_meta, parse_dir_meta};
use crate::util::now_rfc3339;
use crate::vault::config::VaultConfig;
use crate::vault::fsutil;
use crate::vault::id::VaultId;
use crate::vault::session::VaultSession;

/// Options controlling vault creation / import.
#[derive(Debug, Clone)]
pub struct CreateOptions {
    /// Explicit KDF parameters (tests may pass cheap parameters).
    /// `None` uses production Argon2id defaults with a random salt.
    pub kdf: Option<KdfParams>,
    /// Plaintext chunk size; must be 4096 in format v1.
    pub chunk_size: u32,
}

impl Default for CreateOptions {
    fn default() -> Self {
        Self {
            kdf: None,
            chunk_size: DEFAULT_CHUNK_SIZE as u32,
        }
    }
}

/// Minimum length for new vault passwords / recovery passphrases.
pub const MIN_NEW_PASSWORD_CHARS: usize = 8;
/// Maximum byte length accepted for a new password/passphrase.
pub const MAX_NEW_PASSWORD_BYTES: usize = 1024;

fn validate_new_password(password: &str) -> Result<()> {
    if password.is_empty() {
        return Err(Error::InvalidArgument("password must not be empty"));
    }
    if password.chars().count() < MIN_NEW_PASSWORD_CHARS {
        return Err(Error::InvalidArgument(
            "password must be at least 8 characters",
        ));
    }
    if password.len() > MAX_NEW_PASSWORD_BYTES {
        return Err(Error::InvalidArgument(
            "password must be at most 1024 bytes",
        ));
    }
    if password.chars().all(char::is_whitespace) {
        return Err(Error::InvalidArgument(
            "password must not consist only of whitespace",
        ));
    }
    Ok(())
}

/// Result of writing a recovery key file.
#[derive(Debug, Clone)]
pub struct ExportOutcome {
    /// Path where the `.fbkey` file was written.
    pub path: PathBuf,
    /// Public checksum field from the exported key file.
    pub checksum: String,
}

/// Stateless vault operations.
pub struct VaultManager;

impl VaultManager {
    /// Create a brand-new vault at `root` and return an unlocked session.
    pub fn create(root: &Path, password: &str, options: CreateOptions) -> Result<VaultSession> {
        validate_new_password(password)?;
        validate_options(&options)?;

        let config_path = VaultConfig::config_path(root);
        let dir_meta_path = VaultConfig::root_dir_meta_path(root);
        if config_path.exists() || dir_meta_path.exists() {
            return Err(Error::VaultAlreadyExists);
        }
        if root.exists() && !root.is_dir() {
            return Err(Error::InvalidArgument("storage path is not a directory"));
        }

        let vault_id = VaultId::generate();
        let master_key = MasterKey::generate();
        let subkeys = master_key.derive_subkeys(vault_id.as_bytes())?;
        let kdf = resolve_kdf(&options)?;
        let kek = kdf.derive_kek(password.as_bytes())?;
        let wrapped = wrap_master_key(&kek, &master_key, vault_id.as_bytes())?;
        let config = VaultConfig::new(vault_id, kdf, wrapped, now_rfc3339());
        config.validate()?;

        fs::create_dir_all(root)?;
        let vault_dir = VaultConfig::vault_dir(root);
        let created_vault_dir = !vault_dir.exists();
        fs::create_dir_all(&vault_dir)?;

        let (dir_meta_bytes, _meta) = generate_dir_meta(subkeys.mac_key());
        let init_result = (|| -> Result<()> {
            fsutil::create_new_file(&dir_meta_path, &dir_meta_bytes, 0o600)?;
            config.save_atomic(root)?;
            Ok(())
        })();
        if let Err(err) = init_result {
            let _ = fsutil::remove_if_exists(&dir_meta_path);
            let _ = fsutil::remove_if_exists(&config_path);
            if created_vault_dir {
                let _ = fs::remove_dir(&vault_dir);
            }
            return Err(err);
        }

        VaultSession::new(root.to_path_buf(), config, master_key)
    }

    /// Unlock an existing vault and verify the root directory metadata MAC.
    pub fn unlock(root: &Path, password: &str) -> Result<VaultSession> {
        if password.is_empty() {
            return Err(Error::InvalidPasswordOrCorruptConfig);
        }
        let config = VaultConfig::load(root)?;
        let kek = config.kdf.derive_kek(password.as_bytes())?;
        let master_key =
            unwrap_master_key(&kek, &config.master_key_wrap, config.vault_id.as_bytes())?;
        let session = VaultSession::new(root.to_path_buf(), config, master_key)?;
        let dir_meta_path = VaultConfig::root_dir_meta_path(root);
        let bytes = fs::read(&dir_meta_path).map_err(|_| Error::InvalidPasswordOrCorruptConfig)?;
        parse_dir_meta(session.subkeys().mac_key(), &bytes)
            .map_err(|_| Error::InvalidPasswordOrCorruptConfig)?;
        Ok(session)
    }

    /// Explicitly lock a session (consuming it, zeroizing keys on drop).
    pub fn lock(session: VaultSession) {
        session.lock();
    }

    /// Re-wrap the master key with a new password. Ciphertext files are not
    /// re-encrypted; only `vault.json` is atomically replaced.
    pub fn change_password(root: &Path, old_password: &str, new_password: &str) -> Result<()> {
        validate_new_password(new_password)?;
        let session = Self::unlock(root, old_password)?;
        let old_kdf = &session.config().kdf;
        let new_kdf =
            KdfParams::generate_with_costs(old_kdf.m_cost_kib, old_kdf.t_cost, old_kdf.p_cost)?;
        let kek = new_kdf.derive_kek(new_password.as_bytes())?;
        let wrapped = wrap_master_key(&kek, session.master_key(), session.vault_id().as_bytes())?;

        let mut new_config = session.config().clone();
        new_config.kdf = new_kdf;
        new_config.master_key_wrap = wrapped;
        new_config.validate()?;
        new_config.save_atomic(root)?;
        Ok(())
    }

    /// Export a recovery key file (`.fbkey`) using default KDF costs.
    pub fn export_key(
        session: &VaultSession,
        out_path: &Path,
        protection: KeyProtection,
        passphrase: Option<&str>,
    ) -> Result<ExportOutcome> {
        Self::export_key_with_kdf(session, out_path, protection, passphrase, None)
    }

    /// Export a recovery key file with injectable export KDF parameters.
    pub fn export_key_with_kdf(
        session: &VaultSession,
        out_path: &Path,
        protection: KeyProtection,
        passphrase: Option<&str>,
        kdf_override: Option<KdfParams>,
    ) -> Result<ExportOutcome> {
        let json = key_export::export_key_with_kdf(
            session.master_key(),
            session.vault_id().as_bytes(),
            protection,
            passphrase,
            kdf_override,
            &now_rfc3339(),
        )?;
        let checksum = serde_json::from_str::<serde_json::Value>(&json)
            .ok()
            .and_then(|v| {
                v.get("checksum")
                    .and_then(|c| c.as_str())
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        fsutil::write_atomic(out_path, json.as_bytes(), 0o600)?;
        Ok(ExportOutcome {
            path: out_path.to_path_buf(),
            checksum,
        })
    }

    /// Import a recovery key JSON into `root`, setting `new_password`.
    ///
    /// Handles three target states:
    /// - existing `vault.json` with matching `vault_id` -> rewrap master key;
    /// - no `vault.json` but existing `.filebox-dir` -> verify MAC, create config;
    /// - fresh/empty root -> create `.filebox-dir` + config.
    pub fn import_key(
        root: &Path,
        key_json: &str,
        key_passphrase: Option<&str>,
        new_password: &str,
        options: CreateOptions,
    ) -> Result<VaultSession> {
        validate_new_password(new_password)?;
        validate_options(&options)?;
        let ImportedKey {
            vault_id: raw_vault_id,
            master_key,
        } = key_export::import_key(key_json, key_passphrase)?;
        let vault_id = VaultId::from_bytes(raw_vault_id);
        let subkeys = master_key.derive_subkeys(vault_id.as_bytes())?;
        let mac_key = *subkeys.mac_key();

        let config_path = VaultConfig::config_path(root);
        let dir_meta_path = VaultConfig::root_dir_meta_path(root);

        if config_path.exists() {
            // Existing vault: vault_id must match and root metadata must authenticate.
            let existing = VaultConfig::load(root)?;
            if existing.vault_id != vault_id {
                return Err(Error::KeyFileVaultMismatch);
            }
            let meta_bytes = fs::read(&dir_meta_path).map_err(|_| Error::KeyFileVaultMismatch)?;
            parse_dir_meta(&mac_key, &meta_bytes).map_err(|_| Error::KeyFileVaultMismatch)?;

            let kdf = resolve_kdf(&options)?;
            let kek = kdf.derive_kek(new_password.as_bytes())?;
            let wrapped = wrap_master_key(&kek, &master_key, vault_id.as_bytes())?;
            let mut new_config = existing;
            new_config.kdf = kdf;
            new_config.master_key_wrap = wrapped;
            new_config.validate()?;
            new_config.save_atomic(root)?;
            return VaultSession::new(root.to_path_buf(), new_config, master_key);
        }

        if dir_meta_path.exists() {
            // Existing encrypted tree but missing config: verify key matches dir meta.
            let meta_bytes = fs::read(&dir_meta_path).map_err(|_| Error::KeyFileVaultMismatch)?;
            parse_dir_meta(&mac_key, &meta_bytes).map_err(|_| Error::KeyFileVaultMismatch)?;

            let config = build_config(&vault_id, &master_key, &options, new_password)?;
            config.save_atomic(root)?;
            return VaultSession::new(root.to_path_buf(), config, master_key);
        }

        // Fresh root: must not exist or be an empty directory.
        ensure_fresh_root(root)?;
        let config = build_config(&vault_id, &master_key, &options, new_password)?;
        fs::create_dir_all(root)?;
        let vault_dir = VaultConfig::vault_dir(root);
        let created_vault_dir = !vault_dir.exists();
        fs::create_dir_all(&vault_dir)?;

        let (dir_meta_bytes, _meta) = generate_dir_meta(&mac_key);
        let init_result = (|| -> Result<()> {
            fsutil::create_new_file(&dir_meta_path, &dir_meta_bytes, 0o600)?;
            config.save_atomic(root)?;
            Ok(())
        })();
        if let Err(err) = init_result {
            let _ = fsutil::remove_if_exists(&dir_meta_path);
            let _ = fsutil::remove_if_exists(&config_path);
            if created_vault_dir {
                let _ = fs::remove_dir(&vault_dir);
            }
            return Err(err);
        }
        VaultSession::new(root.to_path_buf(), config, master_key)
    }

    /// Read a `.fbkey` file from disk and import it.
    pub fn import_key_file(
        root: &Path,
        key_file_path: &Path,
        key_passphrase: Option<&str>,
        new_password: &str,
        options: CreateOptions,
    ) -> Result<VaultSession> {
        let json = fs::read_to_string(key_file_path)?;
        Self::import_key(root, &json, key_passphrase, new_password, options)
    }
}

fn validate_options(options: &CreateOptions) -> Result<()> {
    if options.chunk_size != DEFAULT_CHUNK_SIZE as u32 {
        return Err(Error::InvalidConfig("unsupported chunk_size"));
    }
    if let Some(kdf) = &options.kdf {
        kdf.validate()?;
    }
    Ok(())
}

fn resolve_kdf(options: &CreateOptions) -> Result<KdfParams> {
    match &options.kdf {
        Some(kdf) => {
            kdf.validate()?;
            Ok(kdf.clone())
        }
        None => Ok(KdfParams::generate_default()),
    }
}

fn build_config(
    vault_id: &VaultId,
    master_key: &MasterKey,
    options: &CreateOptions,
    password: &str,
) -> Result<VaultConfig> {
    let kdf = resolve_kdf(options)?;
    let kek = kdf.derive_kek(password.as_bytes())?;
    let wrapped = wrap_master_key(&kek, master_key, vault_id.as_bytes())?;
    let config = VaultConfig::new(*vault_id, kdf, wrapped, now_rfc3339());
    config.validate()?;
    Ok(config)
}

fn ensure_fresh_root(root: &Path) -> Result<()> {
    if root.exists() {
        if !root.is_dir() {
            return Err(Error::InvalidArgument("storage path is not a directory"));
        }
        if fs::read_dir(root)?.next().is_some() {
            return Err(Error::InvalidConfig("target directory is not empty"));
        }
    }
    Ok(())
}

// Keep DIR_META_FILE import used for documentation cross-reference tests.
#[allow(dead_code)]
const _: &str = DIR_META_FILE;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::kdf::KdfParams;
    use crate::crypto::key_export::{export_key_with_kdf, import_key as parse_key};

    fn fast_options() -> CreateOptions {
        CreateOptions {
            kdf: Some(KdfParams::from_salt(64, 1, 1, [0xAAu8; 16])),
            chunk_size: 4096,
        }
    }

    fn new_root() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn create_unlock_lock_and_files() {
        let tmp = new_root();
        let root = tmp.path().join("vault");
        let session = VaultManager::create(&root, "test-pass-1", fast_options()).unwrap();
        let vault_id = session.vault_id();
        assert_eq!(session.root(), root.as_path());
        assert!(VaultConfig::config_path(&root).exists());
        let meta = fs::read(VaultConfig::root_dir_meta_path(&root)).unwrap();
        assert_eq!(meta.len(), 40);
        // Key material is derived and size-correct.
        assert_eq!(session.subkeys().content_key().len(), 32);
        assert_eq!(session.subkeys().name_key().len(), 64);
        assert_eq!(session.subkeys().mac_key().len(), 32);
        assert_eq!(session.subkeys().meta_key().len(), 32);

        VaultManager::lock(session);

        let unlocked = VaultManager::unlock(&root, "test-pass-1").unwrap();
        assert_eq!(unlocked.vault_id(), vault_id);
        assert_eq!(unlocked.root(), root.as_path());
    }

    #[test]
    fn create_rejects_existing_vault_and_bad_inputs() {
        let tmp = new_root();
        let root = tmp.path().join("vault");
        let _ = VaultManager::create(&root, "test-pass", fast_options()).unwrap();
        assert!(matches!(
            VaultManager::create(&root, "test-pass", fast_options()),
            Err(Error::VaultAlreadyExists)
        ));

        // Directory containing only .filebox-dir also blocks creation.
        let other = tmp.path().join("other");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join(".filebox-dir"), [0u8; 40]).unwrap();
        assert!(matches!(
            VaultManager::create(&other, "test-pass", fast_options()),
            Err(Error::VaultAlreadyExists)
        ));

        let fresh = tmp.path().join("fresh");
        assert!(matches!(
            VaultManager::create(&fresh, "", fast_options()),
            Err(Error::InvalidArgument(_))
        ));
        let mut bad = fast_options();
        bad.chunk_size = 8192;
        assert!(matches!(
            VaultManager::create(&fresh, "test-pass", bad),
            Err(Error::InvalidConfig(_))
        ));
        let file = tmp.path().join("afile");
        fs::write(&file, b"x").unwrap();
        assert!(matches!(
            VaultManager::create(&file, "test-pass", fast_options()),
            Err(Error::InvalidArgument(_))
        ));
    }

    #[test]
    fn unlock_rejects_wrong_password_and_tampering() {
        let tmp = new_root();
        let root = tmp.path().join("vault");
        let _ = VaultManager::create(&root, "correct-pass", fast_options()).unwrap();

        assert!(matches!(
            VaultManager::unlock(&root, "wrong"),
            Err(Error::InvalidPasswordOrCorruptConfig)
        ));
        assert!(matches!(
            VaultManager::unlock(&root, ""),
            Err(Error::InvalidPasswordOrCorruptConfig)
        ));

        // Tampered dir metadata -> indistinguishable invalid password error.
        let meta_path = VaultConfig::root_dir_meta_path(&root);
        let mut meta = fs::read(&meta_path).unwrap();
        meta[10] ^= 1;
        fs::write(&meta_path, &meta).unwrap();
        assert!(matches!(
            VaultManager::unlock(&root, "correct-pass"),
            Err(Error::InvalidPasswordOrCorruptConfig)
        ));
        meta[10] ^= 1;
        fs::write(&meta_path, &meta).unwrap();
        assert!(VaultManager::unlock(&root, "correct-pass").is_ok());

        // Missing dir metadata.
        fs::remove_file(&meta_path).unwrap();
        assert!(matches!(
            VaultManager::unlock(&root, "correct-pass"),
            Err(Error::InvalidPasswordOrCorruptConfig)
        ));

        // Malformed config JSON is a config error.
        fs::write(VaultConfig::config_path(&root), b"{not json").unwrap();
        assert!(matches!(
            VaultManager::unlock(&root, "correct-pass"),
            Err(Error::InvalidConfig(_))
        ));

        // Missing vault.
        let missing = tmp.path().join("missing");
        assert!(matches!(
            VaultManager::unlock(&missing, "x"),
            Err(Error::VaultNotFound)
        ));
    }

    #[test]
    fn change_password_rewraps_master_key() {
        let tmp = new_root();
        let root = tmp.path().join("vault");
        let session = VaultManager::create(&root, "old-pass-word", fast_options()).unwrap();
        let original_meta = fs::read(VaultConfig::root_dir_meta_path(&root)).unwrap();
        let export_path = tmp.path().join("before.fbkey");
        VaultManager::export_key(&session, &export_path, KeyProtection::None, None).unwrap();
        let before_checksum = fs::read_to_string(&export_path).unwrap();
        drop(session);

        assert!(matches!(
            VaultManager::change_password(&root, "wrong", "new-pass-word"),
            Err(Error::InvalidPasswordOrCorruptConfig)
        ));
        assert!(matches!(
            VaultManager::change_password(&root, "old-pass-word", ""),
            Err(Error::InvalidArgument(_))
        ));

        VaultManager::change_password(&root, "old-pass-word", "new-pass-word").unwrap();
        assert!(matches!(
            VaultManager::unlock(&root, "old-pass-word"),
            Err(Error::InvalidPasswordOrCorruptConfig)
        ));
        let unlocked = VaultManager::unlock(&root, "new-pass-word").unwrap();
        // Root dir metadata unchanged, master key unchanged (same exported checksum).
        assert_eq!(
            fs::read(VaultConfig::root_dir_meta_path(&root)).unwrap(),
            original_meta
        );
        let after_path = tmp.path().join("after.fbkey");
        VaultManager::export_key(&unlocked, &after_path, KeyProtection::None, None).unwrap();
        let before_value: serde_json::Value = serde_json::from_str(&before_checksum).unwrap();
        let after_value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&after_path).unwrap()).unwrap();
        assert_eq!(before_value["checksum"], after_value["checksum"]);
        assert_eq!(before_value["vault_id"], after_value["vault_id"]);
    }

    #[test]
    fn export_import_into_fresh_directory() {
        let tmp = new_root();
        let root = tmp.path().join("vault");
        let session = VaultManager::create(&root, "test-pass-a", fast_options()).unwrap();
        let vault_id = session.vault_id();
        let export_path = tmp.path().join("recovery.fbkey");

        let outcome = VaultManager::export_key_with_kdf(
            &session,
            &export_path,
            KeyProtection::Passphrase,
            Some("recovery-pass"),
            Some(KdfParams::from_salt(64, 1, 1, [0xBBu8; 16])),
        )
        .unwrap();
        assert_eq!(outcome.path, export_path);
        assert!(!outcome.checksum.is_empty());
        assert!(export_path.exists());

        // Export file must not be an unencrypted leak when protected.
        let json = fs::read_to_string(&export_path).unwrap();
        assert!(!json.contains("test-pass-a"));
        assert!(parse_key(&json, Some("recovery-pass")).is_ok());

        // Wrong passphrase rejected.
        let target = tmp.path().join("imported-bad");
        assert!(matches!(
            VaultManager::import_key_file(
                &target,
                &export_path,
                Some("wrong-pass"),
                "new-pass-word",
                fast_options()
            ),
            Err(Error::KeyFileDecryptFailed)
        ));
        assert!(!target.exists());

        // Correct passphrase imports into a new directory with a new password.
        let imported = VaultManager::import_key_file(
            &target,
            &export_path,
            Some("recovery-pass"),
            "new-pass-word",
            fast_options(),
        )
        .unwrap();
        assert_eq!(imported.vault_id(), vault_id);
        assert!(VaultConfig::config_path(&target).exists());
        assert_eq!(
            fs::read(VaultConfig::root_dir_meta_path(&target))
                .unwrap()
                .len(),
            40
        );

        // Wrong new password fails; correct new password unlocks.
        assert!(VaultManager::unlock(&target, "test-pass-a").is_err());
        let unlocked = VaultManager::unlock(&target, "new-pass-word").unwrap();
        assert_eq!(unlocked.vault_id(), vault_id);
    }

    #[test]
    fn export_none_and_import_roundtrip() {
        let tmp = new_root();
        let root = tmp.path().join("vault");
        let session = VaultManager::create(&root, "test-pass-a", fast_options()).unwrap();
        let export_path = tmp.path().join("plain.fbkey");
        VaultManager::export_key(&session, &export_path, KeyProtection::None, None).unwrap();
        let json = fs::read_to_string(&export_path).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap()["protection"],
            "none"
        );

        let target = tmp.path().join("target");
        let imported = VaultManager::import_key_file(
            &target,
            &export_path,
            None,
            "another-pass",
            fast_options(),
        )
        .unwrap();
        assert_eq!(imported.vault_id(), session.vault_id());
        assert_eq!(
            imported.master_key().expose(),
            session.master_key().expose()
        );
        assert!(VaultManager::unlock(&target, "another-pass").is_ok());
    }

    #[test]
    fn import_into_existing_vault_matching_id_resets_password() {
        let tmp = new_root();
        let root = tmp.path().join("vault");
        let session = VaultManager::create(&root, "old-pass-word", fast_options()).unwrap();
        let vault_id = session.vault_id();
        let master_copy = *session.master_key().expose();
        let export_path = tmp.path().join("key.fbkey");
        VaultManager::export_key(&session, &export_path, KeyProtection::None, None).unwrap();
        drop(session);

        let imported = VaultManager::import_key_file(
            &root,
            &export_path,
            None,
            "reset-pass-word",
            fast_options(),
        )
        .unwrap();
        assert_eq!(imported.vault_id(), vault_id);
        assert_eq!(imported.master_key().expose(), &master_copy);
        assert!(VaultManager::unlock(&root, "old-pass-word").is_err());
        assert!(VaultManager::unlock(&root, "reset-pass-word").is_ok());
    }

    #[test]
    fn import_rejects_mismatched_vault_id_or_wrong_key() {
        let tmp = new_root();
        let root_a = tmp.path().join("a");
        let root_b = tmp.path().join("b");
        let session_a = VaultManager::create(&root_a, "pass-word-a", fast_options()).unwrap();
        let _session_b = VaultManager::create(&root_b, "pass-word-b", fast_options()).unwrap();
        let key_path = tmp.path().join("key-a.fbkey");
        VaultManager::export_key(&session_a, &key_path, KeyProtection::None, None).unwrap();

        // Existing vault B with different vault_id.
        assert!(matches!(
            VaultManager::import_key_file(
                &root_b,
                &key_path,
                None,
                "new-pass-word",
                fast_options()
            ),
            Err(Error::KeyFileVaultMismatch)
        ));
        // Root B still unlockable with its original password.
        assert!(VaultManager::unlock(&root_b, "pass-word-b").is_ok());

        // Existing encrypted tree without vault.json but with mismatched key.
        let root_c = tmp.path().join("c");
        let session_c = VaultManager::create(&root_c, "pass-word-c", fast_options()).unwrap();
        let key_c_path = tmp.path().join("key-c.fbkey");
        VaultManager::export_key(&session_c, &key_c_path, KeyProtection::None, None).unwrap();
        let vault_c_id = session_c.vault_id();
        drop(session_c);
        fs::remove_file(VaultConfig::config_path(&root_c)).unwrap();
        assert!(matches!(
            VaultManager::import_key_file(
                &root_c,
                &key_path,
                None,
                "new-pass-word",
                fast_options()
            ),
            Err(Error::KeyFileVaultMismatch)
        ));

        // Existing encrypted tree without vault.json and with matching key.
        let before_meta = fs::read(VaultConfig::root_dir_meta_path(&root_c)).unwrap();
        let imported = VaultManager::import_key_file(
            &root_c,
            &key_c_path,
            None,
            "new-pc-word",
            fast_options(),
        )
        .unwrap();
        assert_eq!(imported.vault_id(), vault_c_id);
        assert_eq!(
            fs::read(VaultConfig::root_dir_meta_path(&root_c)).unwrap(),
            before_meta
        );
        assert!(VaultManager::unlock(&root_c, "new-pc-word").is_ok());
        assert!(VaultManager::unlock(&root_c, "pass-word-c").is_err());
    }

    #[test]
    fn import_rejects_non_empty_fresh_directory_and_bad_passwords() {
        let tmp = new_root();
        let source = tmp.path().join("source");
        let session = VaultManager::create(&source, "test-pass", fast_options()).unwrap();
        let key_path = tmp.path().join("key.fbkey");
        VaultManager::export_key(&session, &key_path, KeyProtection::None, None).unwrap();

        let non_empty = tmp.path().join("nonempty");
        fs::create_dir_all(&non_empty).unwrap();
        fs::write(non_empty.join("random.txt"), b"data").unwrap();
        assert!(matches!(
            VaultManager::import_key_file(
                &non_empty,
                &key_path,
                None,
                "new-pass-word",
                fast_options()
            ),
            Err(Error::InvalidConfig(_))
        ));
        assert!(matches!(
            VaultManager::import_key_file(
                &tmp.path().join("empty"),
                &key_path,
                None,
                "",
                fast_options()
            ),
            Err(Error::InvalidArgument(_))
        ));

        // Empty existing directory is accepted.
        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        let imported =
            VaultManager::import_key_file(&empty, &key_path, None, "new-pass-word", fast_options())
                .unwrap();
        assert_eq!(imported.vault_id(), session.vault_id());
    }

    #[test]
    fn export_file_is_valid_key_json() {
        let tmp = new_root();
        let root = tmp.path().join("vault");
        let session = VaultManager::create(&root, "test-pass", fast_options()).unwrap();
        let path = tmp.path().join("out.fbkey");
        let outcome = VaultManager::export_key(&session, &path, KeyProtection::None, None).unwrap();
        let json = fs::read_to_string(&path).unwrap();
        let imported = export_key_with_kdf_and_assert(&json);
        assert_eq!(imported, outcome.checksum);
    }

    fn export_key_with_kdf_and_assert(json: &str) -> String {
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(value["format"], "filebox-key");
        assert_eq!(value["version"], 1);
        value["checksum"].as_str().unwrap().to_string()
    }

    #[test]
    fn explicit_export_kdf_helpers_work() {
        let master = MasterKey::from_bytes([0x99u8; 32]);
        let json = export_key_with_kdf(
            &master,
            &[1u8; 16],
            KeyProtection::Passphrase,
            Some("passphrase-pw"),
            Some(KdfParams::from_salt(64, 1, 1, [0u8; 16])),
            "2026-12-22T08:00:00Z",
        )
        .unwrap();
        assert!(parse_key(&json, Some("passphrase-pw")).is_ok());
    }

    #[test]
    fn rejects_weak_new_passwords() {
        assert!(validate_new_password("").is_err());
        assert!(validate_new_password("short").is_err());
        assert!(validate_new_password("        ").is_err());
        assert!(validate_new_password(&"x".repeat(1025)).is_err());
        assert!(validate_new_password("new-password").is_ok());
    }
}
