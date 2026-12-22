//! Active mount tracking and platform mount/unmount dispatch.

use std::io;
use std::sync::Arc;

use filebox_ipc::methods::MountInfo;
use filebox_mount::Vfs;

use crate::error::DaemonError;

/// Platform-specific mounted volume handle.
pub(crate) enum MountRuntime {
    #[cfg(unix)]
    Fuse(filebox_mount_fuse::FuseMount),
    #[cfg(windows)]
    Dokan(filebox_mount_win::DokanMount),
    #[cfg(test)]
    Test,
}

impl MountRuntime {
    /// Unmount the platform volume.
    pub(crate) fn unmount(&self) -> Result<(), String> {
        #[cfg(unix)]
        {
            match self {
                MountRuntime::Fuse(mount) => mount.unmount().map_err(|err| err.to_string()),
                #[cfg(test)]
                MountRuntime::Test => Ok(()),
            }
        }
        #[cfg(windows)]
        {
            match self {
                MountRuntime::Dokan(mount) => mount.unmount().map_err(|err| err.to_string()),
                #[cfg(test)]
                MountRuntime::Test => Ok(()),
            }
        }
    }
}

pub(crate) struct MountEntry {
    pub(crate) info: MountInfo,
    pub(crate) runtime: MountRuntime,
}

/// Tracks active mounts in insertion order.
pub struct MountManager {
    entries: Vec<MountEntry>,
}

impl Default for MountManager {
    fn default() -> Self {
        Self::new()
    }
}

impl MountManager {
    /// Empty manager.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// All active mounts.
    pub fn list(&self) -> Vec<MountInfo> {
        self.entries
            .iter()
            .map(|entry| entry.info.clone())
            .collect()
    }

    /// Active mounts for one vault.
    pub fn list_for_vault(&self, vault_id: &str) -> Vec<MountInfo> {
        self.entries
            .iter()
            .filter(|entry| entry.info.vault_id == vault_id)
            .map(|entry| entry.info.clone())
            .collect()
    }

    /// Whether any active mount belongs to `vault_id`.
    pub fn has_mount_for_vault(&self, vault_id: &str) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.info.vault_id == vault_id)
    }

    /// Whether a mount point is already used by an active mount.
    pub fn is_mount_point_used(&self, mount_point: &str) -> bool {
        let normalized = normalize_mount_point(mount_point);
        self.entries
            .iter()
            .any(|entry| normalize_mount_point(&entry.info.mount_point) == normalized)
    }

    /// Register a newly mounted volume.
    pub(crate) fn insert(&mut self, info: MountInfo, runtime: MountRuntime) {
        self.entries.push(MountEntry { info, runtime });
    }

    /// Index of a mount by id.
    pub(crate) fn find_index(&self, mount_id: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.info.mount_id == mount_id)
    }

    /// Borrow an entry.
    pub(crate) fn get(&self, index: usize) -> Option<&MountEntry> {
        self.entries.get(index)
    }

    /// Mutably borrow an entry.
    pub(crate) fn get_mut(&mut self, index: usize) -> Option<&mut MountEntry> {
        self.entries.get_mut(index)
    }

    /// Remove and return an entry.
    pub(crate) fn remove(&mut self, index: usize) -> Option<MountEntry> {
        if index < self.entries.len() {
            Some(self.entries.remove(index))
        } else {
            None
        }
    }

    /// Remove and return all entries (used during shutdown).
    pub(crate) fn drain(&mut self) -> Vec<MountEntry> {
        std::mem::take(&mut self.entries)
    }
}

/// Normalize a mount point string for duplicate detection.
pub fn normalize_mount_point(mount_point: &str) -> String {
    let trimmed = mount_point.trim();
    #[cfg(windows)]
    {
        trimmed.trim_end_matches(['\\', '/']).to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        if trimmed == "/" {
            "/".to_string()
        } else {
            trimmed.trim_end_matches('/').to_string()
        }
    }
}

/// Mount `vfs` using the platform adapter.
pub(crate) fn mount_platform(
    vfs: Arc<Vfs>,
    mount_point: &str,
    read_only: bool,
    allow_other: bool,
    volume_name: &str,
    serial_number: u32,
) -> Result<MountRuntime, DaemonError> {
    #[cfg(unix)]
    {
        let _ = (volume_name, serial_number);
        if !command_in_path("fusermount3") {
            return Err(DaemonError::business(
                "MOUNT_DRIVER_MISSING",
                "fusermount3 (fuse3) is not installed",
            ));
        }
        let mut config = filebox_mount_fuse::MountConfig::new(mount_point);
        config.read_only = read_only;
        config.allow_other = allow_other;
        match filebox_mount_fuse::FuseMount::mount(vfs, config) {
            Ok(mount) => Ok(MountRuntime::Fuse(mount)),
            Err(err) => Err(classify_mount_io_error(err)),
        }
    }
    #[cfg(windows)]
    {
        let _ = allow_other;
        if !filebox_mount_win::driver_available() {
            return Err(DaemonError::business(
                "MOUNT_DRIVER_MISSING",
                "Dokan2 driver is not installed",
            ));
        }
        let mut config = filebox_mount_win::MountConfig::new(mount_point);
        config.read_only = read_only;
        config.volume_name = volume_name.to_string();
        config.serial_number = serial_number;
        match filebox_mount_win::DokanMount::mount(vfs, config) {
            Ok(mount) => Ok(MountRuntime::Dokan(mount)),
            Err(err) => Err(classify_mount_io_error(err)),
        }
    }
}

fn classify_mount_io_error(err: io::Error) -> DaemonError {
    let message = err.to_string();
    let lower = message.to_lowercase();
    if lower.contains("already") || lower.contains("busy") || lower.contains("in use") {
        DaemonError::business(
            "MOUNT_POINT_BUSY",
            format!("mount point is busy: {message}"),
        )
    } else if lower.contains("driver") || lower.contains("fusermount") {
        DaemonError::business(
            "MOUNT_DRIVER_MISSING",
            format!("mount driver/helper unavailable: {message}"),
        )
    } else {
        DaemonError::business("MOUNT_FAILED", format!("failed to mount: {message}"))
    }
}

#[cfg(unix)]
fn command_in_path(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(name);
        std::fs::metadata(&candidate)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    })
}

/// Derive a stable 32-bit volume serial number from a vault id hex string.
pub(crate) fn serial_from_vault_id(vault_id: &str) -> u32 {
    if vault_id.len() >= 8 {
        u32::from_str_radix(&vault_id[..8], 16).unwrap_or(0)
    } else {
        let mut hash = 0u32;
        for byte in vault_id.bytes() {
            hash = hash.wrapping_mul(33).wrapping_add(u32::from(byte));
        }
        hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filebox_ipc::methods::MountStatus;

    #[test]
    fn mount_point_normalization_and_serial() {
        #[cfg(unix)]
        {
            assert_eq!(normalize_mount_point("/mnt/vault/"), "/mnt/vault");
            assert_eq!(normalize_mount_point("/"), "/");
        }
        #[cfg(windows)]
        {
            assert_eq!(normalize_mount_point(" X:\\ "), "x:");
            assert_eq!(normalize_mount_point("X:"), "x:");
            assert_eq!(normalize_mount_point(r" C:\Mount\ "), r"c:\mount");
        }
        assert_eq!(serial_from_vault_id("01234567abcdef"), 0x0123_4567);
        assert_eq!(serial_from_vault_id("zz"), 122 * 33 + 122);
    }

    #[test]
    fn manager_tracks_mounts_and_duplicates() {
        let mut manager = MountManager::new();
        assert!(manager.list().is_empty());
        let info = MountInfo {
            mount_id: "m1".into(),
            vault_id: "v1".into(),
            mount_point: "/mnt/a".into(),
            read_only: false,
            status: MountStatus::Mounted,
            started_at: "2026-12-22T08:00:00Z".into(),
            error: None,
        };
        assert!(manager.find_index("m1").is_none());
        manager.insert(info, MountRuntime::Test);
        assert_eq!(manager.list_for_vault("v1").len(), 1);
        assert!(manager.has_mount_for_vault("v1"));
        assert!(!manager.has_mount_for_vault("v2"));
        assert_eq!(manager.find_index("m1"), Some(0));
        assert!(manager.find_index("missing").is_none());
        let normalized = normalize_mount_point("/mnt/a");
        assert!(manager.is_mount_point_used(&normalized));
        assert_eq!(manager.get(0).unwrap().info.mount_id, "m1");
        assert!(manager.get(1).is_none());
        let removed = manager.remove(0).unwrap();
        assert_eq!(removed.info.mount_id, "m1");
        assert!(manager.list().is_empty());
        let info2 = MountInfo {
            mount_id: "m2".into(),
            vault_id: "v1".into(),
            mount_point: "/mnt/b".into(),
            read_only: false,
            status: MountStatus::Mounted,
            started_at: "2026-12-22T08:00:00Z".into(),
            error: None,
        };
        manager.insert(info2, MountRuntime::Test);
        assert_eq!(manager.drain().len(), 1);
    }
}
