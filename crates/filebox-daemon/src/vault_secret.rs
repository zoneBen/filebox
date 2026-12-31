//! Persistent vault unlock password storage for "trust this machine".
//!
//! The daemon never stores master keys; only the user's unlock password is
//! kept so a vault can be unlocked again after a daemon restart. On Windows
//! production installs the password lives in the Windows Credential Manager
//! (service `filebox.vault`); on Unix and test/temporary homes it falls back
//! to a 0600 JSON file under `<data>/vault_secrets.json`. Secrets are only
//! written after a successful unlock (or explicit opt-in) and are removed
//! when the vault is removed, its password changes, or trust is revoked.

use std::collections::BTreeMap;
use std::path::PathBuf;

use filebox_core::config::AppPaths;
use filebox_core::repo::temp::write_atomic;
use serde::{Deserialize, Serialize};

const KEYRING_SERVICE: &str = "filebox.vault";

/// Whether vault passwords should be stored in the OS credential manager
/// instead of the fallback `data/vault_secrets.json` file.
///
/// Mirrors the sync credential policy: test/temporary homes stay on the
/// isolated file fallback so automated tests never touch the real user
/// keyring; production Windows installs use the Windows Credential Manager;
/// Unix services without an unlocked session use the 0600 fallback file.
pub(crate) fn keyring_enabled(paths: &AppPaths) -> bool {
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

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    secrets: BTreeMap<String, String>,
}

fn default_version() -> u32 {
    1
}

impl SecretsFile {
    fn path(paths: &AppPaths) -> PathBuf {
        paths.data_dir().join("vault_secrets.json")
    }

    fn load(paths: &AppPaths) -> Result<Self, String> {
        match std::fs::read_to_string(Self::path(paths)) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|err| format!("vault_secrets.json is malformed: {err}")),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                version: 1,
                secrets: BTreeMap::new(),
            }),
            Err(err) => Err(format!("failed to read vault_secrets.json: {err}")),
        }
    }

    fn save(&self, paths: &AppPaths) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| format!("failed to serialize vault secrets: {err}"))?;
        write_atomic(&Self::path(paths), text.as_bytes())
            .map_err(|err| format!("failed to write vault secrets: {err}"))
    }
}

fn file_get(paths: &AppPaths, vault_id: &str) -> Result<Option<String>, String> {
    Ok(SecretsFile::load(paths)?.secrets.get(vault_id).cloned())
}

fn file_set(paths: &AppPaths, vault_id: &str, password: Option<&str>) -> Result<(), String> {
    let mut file = SecretsFile::load(paths)?;
    match password {
        Some(password) => {
            file.secrets
                .insert(vault_id.to_string(), password.to_string());
        }
        None => {
            if file.secrets.remove(vault_id).is_none() {
                return Ok(());
            }
        }
    }
    file.save(paths)
}

#[cfg(windows)]
mod os_keyring {
    use super::KEYRING_SERVICE;

    fn entry(vault_id: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(KEYRING_SERVICE, vault_id)
            .map_err(|err| format!("keyring entry unavailable: {err}"))
    }

    pub fn get(vault_id: &str) -> Result<Option<String>, String> {
        match entry(vault_id)?.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(format!("keyring read failed: {err}")),
        }
    }

    pub fn set(vault_id: &str, password: &str) -> Result<(), String> {
        entry(vault_id)?
            .set_password(password)
            .map_err(|err| format!("keyring write failed: {err}"))
    }

    pub fn delete(vault_id: &str) -> Result<(), String> {
        match entry(vault_id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(format!("keyring delete failed: {err}")),
        }
    }
}

#[cfg(not(windows))]
mod os_keyring {
    pub fn get(_vault_id: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    pub fn set(_vault_id: &str, _password: &str) -> Result<(), String> {
        Err("system keyring is only available on Windows".to_string())
    }

    pub fn delete(_vault_id: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Persist a vault's unlock password for automatic unlock on daemon startup.
pub(crate) fn store_password(
    paths: &AppPaths,
    vault_id: &str,
    password: &str,
) -> Result<(), String> {
    if keyring_enabled(paths) {
        return os_keyring::set(vault_id, password);
    }
    file_set(paths, vault_id, Some(password))
}

/// Load a stored vault unlock password, if any.
pub(crate) fn load_password(paths: &AppPaths, vault_id: &str) -> Result<Option<String>, String> {
    if keyring_enabled(paths) {
        return os_keyring::get(vault_id);
    }
    file_get(paths, vault_id)
}

/// Remove a stored vault unlock password (no-op when nothing is stored).
pub(crate) fn delete_password(paths: &AppPaths, vault_id: &str) -> Result<(), String> {
    if keyring_enabled(paths) {
        return os_keyring::delete(vault_id);
    }
    file_set(paths, vault_id, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths() -> (tempfile::TempDir, AppPaths) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        paths.create_dirs().unwrap();
        (tmp, paths)
    }

    #[test]
    fn stores_loads_and_deletes_passwords() {
        let (_tmp, paths) = temp_paths();
        assert_eq!(load_password(&paths, "v1").unwrap(), None);

        store_password(&paths, "v1", "secret-one").unwrap();
        store_password(&paths, "v2", "secret-two").unwrap();
        assert_eq!(
            load_password(&paths, "v1").unwrap().as_deref(),
            Some("secret-one")
        );
        assert_eq!(
            load_password(&paths, "v2").unwrap().as_deref(),
            Some("secret-two")
        );
        assert!(SecretsFile::path(&paths).exists());

        // Overwrite keeps the latest password.
        store_password(&paths, "v1", "secret-new").unwrap();
        assert_eq!(
            load_password(&paths, "v1").unwrap().as_deref(),
            Some("secret-new")
        );

        delete_password(&paths, "v1").unwrap();
        assert_eq!(load_password(&paths, "v1").unwrap(), None);
        assert_eq!(
            load_password(&paths, "v2").unwrap().as_deref(),
            Some("secret-two")
        );
        // Deleting a missing secret is a no-op.
        delete_password(&paths, "missing").unwrap();
    }

    #[test]
    fn malformed_secret_file_is_reported() {
        let (_tmp, paths) = temp_paths();
        std::fs::write(SecretsFile::path(&paths), b"{not json").unwrap();
        assert!(load_password(&paths, "v1").is_err());
    }
}
