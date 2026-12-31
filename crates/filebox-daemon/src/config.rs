//! Global configuration (`config.toml`) and vault registry (`vaults.json`).

use std::path::Path;

use filebox_core::config::AppPaths;
use filebox_core::repo::temp::write_atomic;
use filebox_ipc::methods::ConfigGetResult;
use serde::{Deserialize, Serialize};

use crate::error::DaemonError;

fn default_version() -> u32 {
    1
}

/// Global daemon configuration (`<home>/config/config.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub web: WebConfig,
    #[serde(default)]
    pub mount: MountSection,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: 1,
            general: GeneralConfig::default(),
            web: WebConfig::default(),
            mount: MountSection::default(),
        }
    }
}

/// General preferences and logging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub language: String,
    pub start_on_login: bool,
    pub minimize_to_tray: bool,
    pub log_level: String,
    pub attr_ttl_ms: u64,
    /// Trust this machine: persist vault passwords in the local credential
    /// store and auto-unlock/remount vaults when the daemon starts.
    pub trust_this_machine: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            language: "zh-CN".to_string(),
            start_on_login: false,
            minimize_to_tray: true,
            log_level: "info".to_string(),
            attr_ttl_ms: 1000,
            trust_this_machine: false,
        }
    }
}

/// Built-in Web UI settings (served by `filebox-web` inside the daemon).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebConfig {
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    pub token_file: String,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bind: "127.0.0.1".to_string(),
            port: 24119,
            token_file: "config/web.token".to_string(),
        }
    }
}

/// Mount defaults applied to new VFS instances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MountSection {
    pub default_uid: u32,
    pub default_gid: u32,
}

impl Default for MountSection {
    fn default() -> Self {
        Self {
            default_uid: 1000,
            default_gid: 1000,
        }
    }
}

impl AppConfig {
    /// Path of `config.toml`.
    pub fn path(paths: &AppPaths) -> std::path::PathBuf {
        paths.config_dir().join("config.toml")
    }

    /// Load configuration or create a default file if missing.
    pub fn load_or_create(paths: &AppPaths) -> Result<Self, DaemonError> {
        let path = Self::path(paths);
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|err| DaemonError::Config(format!("config.toml is malformed: {err}"))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let config = Self::default();
                config.save(paths)?;
                Ok(config)
            }
            Err(err) => Err(DaemonError::Io(err)),
        }
    }

    /// Atomically write `config.toml`.
    pub fn save(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        let text = toml::to_string_pretty(self)
            .map_err(|err| DaemonError::Config(format!("failed to serialize config: {err}")))?;
        write_atomic(&Self::path(paths), text.as_bytes())?;
        Ok(())
    }

    /// Build the `config.get` result view.
    pub fn to_get_result(&self) -> ConfigGetResult {
        ConfigGetResult {
            version: self.version,
            language: self.general.language.clone(),
            log_level: self.general.log_level.clone(),
            attr_ttl_ms: self.general.attr_ttl_ms,
            mount_default_uid: self.mount.default_uid,
            mount_default_gid: self.mount.default_gid,
            web_enabled: self.web.enabled,
            web_bind: self.web.bind.clone(),
            web_port: self.web.port,
            trust_this_machine: self.general.trust_this_machine,
        }
    }
}

/// A registered vault (never contains passwords or key material).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultRecord {
    pub id: String,
    pub name: String,
    pub storage_path: String,
    pub created_at: String,
    #[serde(default)]
    pub last_mounted_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_mount_point: Option<String>,
    #[serde(default)]
    pub remember_in_keyring: bool,
}

/// On-disk format of `vaults.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultRegistryFile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub vaults: Vec<VaultRecord>,
}

impl Default for VaultRegistryFile {
    fn default() -> Self {
        Self {
            version: 1,
            vaults: Vec::new(),
        }
    }
}

impl VaultRegistryFile {
    /// Path of `vaults.json`.
    pub fn path(paths: &AppPaths) -> std::path::PathBuf {
        paths.config_dir().join("vaults.json")
    }

    /// Load registry file, returning an empty registry if missing.
    pub fn load_or_default(paths: &AppPaths) -> Result<Self, DaemonError> {
        let path = Self::path(paths);
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|err| DaemonError::Config(format!("vaults.json is malformed: {err}"))),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(DaemonError::Io(err)),
        }
    }

    /// Atomically write `vaults.json`.
    pub fn save(&self, paths: &AppPaths) -> Result<(), DaemonError> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| DaemonError::Config(format!("failed to serialize registry: {err}")))?;
        write_atomic(&Self::path(paths), text.as_bytes())?;
        Ok(())
    }
}

/// Write a file only if `path`'s parent exists; helper for `doctor`.
pub fn config_exists(paths: &AppPaths) -> bool {
    Path::new(&AppConfig::path(paths)).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_reloads_config() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        paths.create_dirs().unwrap();
        let config = AppConfig::load_or_create(&paths).unwrap();
        assert_eq!(config.version, 1);
        assert_eq!(config.general.attr_ttl_ms, 1000);
        assert_eq!(config.web.port, 24119);
        assert!(AppConfig::path(&paths).exists());

        let mut updated = config.clone();
        updated.general.language = "en-US".into();
        updated.general.attr_ttl_ms = 250;
        updated.web.port = 30000;
        updated.save(&paths).unwrap();
        let loaded = AppConfig::load_or_create(&paths).unwrap();
        assert_eq!(loaded, updated);
        let view = loaded.to_get_result();
        assert_eq!(view.language, "en-US");
        assert_eq!(view.attr_ttl_ms, 250);
        assert_eq!(view.web_port, 30000);
    }

    #[test]
    fn malformed_config_and_registry_are_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        paths.create_dirs().unwrap();
        std::fs::write(AppConfig::path(&paths), b"not = [valid").unwrap();
        assert!(matches!(
            AppConfig::load_or_create(&paths),
            Err(DaemonError::Config(_))
        ));
        std::fs::write(VaultRegistryFile::path(&paths), b"{bad").unwrap();
        assert!(matches!(
            VaultRegistryFile::load_or_default(&paths),
            Err(DaemonError::Config(_))
        ));
    }

    #[test]
    fn registry_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::with_root(tmp.path().join("home"));
        paths.create_dirs().unwrap();
        let empty = VaultRegistryFile::load_or_default(&paths).unwrap();
        assert!(empty.vaults.is_empty());
        assert_eq!(empty.version, 1);

        let registry = VaultRegistryFile {
            version: 1,
            vaults: vec![VaultRecord {
                id: "0123456789abcdef0123456789abcdef".into(),
                name: "Work".into(),
                storage_path: "/tmp/work".into(),
                created_at: "2026-12-22T08:00:00Z".into(),
                last_mounted_at: None,
                last_mount_point: None,
                remember_in_keyring: false,
            }],
        };
        registry.save(&paths).unwrap();
        let loaded = VaultRegistryFile::load_or_default(&paths).unwrap();
        assert_eq!(loaded.vaults.len(), 1);
        assert_eq!(loaded.vaults[0].name, "Work");
    }
}
