//! Dokan mount lifecycle management.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, Once};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use dokan::{FileSystemMounter, MountFlags, MountOptions};
use filebox_mount::Vfs;
use widestring::U16CString;

use crate::fs::MountHandler;

static DOKAN_INIT: Once = Once::new();

/// Initialize the Dokan library once per process.
fn ensure_dokan_init() {
    DOKAN_INIT.call_once(dokan::init);
}

/// Configuration for a Dokan mount.
#[derive(Debug, Clone)]
pub struct MountConfig {
    /// Mount point: drive letter (`X:`, `X:\`) or an existing NTFS folder.
    pub mount_point: String,
    /// Mount read-only (kernel write protection and VFS read-only checks).
    pub read_only: bool,
    /// Volume label shown to Windows.
    pub volume_name: String,
    /// Volume serial number.
    pub serial_number: u32,
    /// Enable Dokan debug/stderr logging.
    pub debug: bool,
}

impl MountConfig {
    /// Create a default configuration for `mount_point`.
    pub fn new(mount_point: impl Into<String>) -> Self {
        Self {
            mount_point: mount_point.into(),
            read_only: false,
            volume_name: "FileBox".to_string(),
            serial_number: 0,
            debug: false,
        }
    }
}

/// A mounted Dokan volume.
pub struct DokanMount {
    mount_point: String,
    thread: Mutex<Option<JoinHandle<()>>>,
    unmounted: AtomicBool,
}

impl DokanMount {
    /// Spawn a Dokan mount for `vfs` at `config.mount_point`.
    ///
    /// Blocks until Dokan reports the volume as mounted (or fails).
    pub fn mount(vfs: Arc<Vfs>, config: MountConfig) -> io::Result<Self> {
        let mount_point = config.mount_point.trim().to_string();
        if mount_point.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty Dokan mount point",
            ));
        }
        if !driver_available() {
            // Guard before touching the delay-loaded `dokan2.dll`: calling into
            // DoKAN when the driver/DLL files are absent would trigger a
            // delay-load failure exception instead of a clean error.
            return Err(io::Error::other(
                "Dokan2 driver is not installed (install Dokan2 2.x)",
            ));
        }
        ensure_dokan_init();

        let (setup_tx, setup_rx) = mpsc::channel::<Result<(), String>>();
        let error_tx = setup_tx.clone();
        let mount_point_thread = mount_point.clone();
        let other_mount_point = mount_point.clone();
        let read_only = config.read_only;
        let volume_name = config.volume_name.clone();
        let serial_number = config.serial_number;
        let debug = config.debug;

        let handle = thread::Builder::new()
            .name("filebox-dokan-mount".to_string())
            .spawn(move || {
                let wide_mount_point = match U16CString::from_str(&mount_point_thread) {
                    Ok(value) => value,
                    Err(_) => {
                        let _ = error_tx.send(Err("invalid Dokan mount point".to_string()));
                        return;
                    }
                };
                let handler =
                    MountHandler::new(vfs, read_only, volume_name, serial_number, setup_tx);
                let mut flags = MountFlags::CASE_SENSITIVE;
                if read_only {
                    flags |= MountFlags::WRITE_PROTECT;
                }
                if debug {
                    flags |= MountFlags::DEBUG | MountFlags::STDERR;
                }
                let options = MountOptions {
                    single_thread: false,
                    flags,
                    timeout: Duration::from_secs(60),
                    allocation_unit_size: 4096,
                    sector_size: 512,
                    ..MountOptions::default()
                };
                let mut mounter = FileSystemMounter::new(&handler, &wide_mount_point, &options);
                let mount_result = mounter.mount();
                match mount_result {
                    Ok(filesystem) => {
                        // Dropping the FileSystem handle blocks until the
                        // volume is unmounted.
                        drop(filesystem);
                    }
                    Err(err) => {
                        let _ = error_tx.send(Err(format!("Dokan mount failed: {err}")));
                    }
                }
            })
            .map_err(|err| {
                io::Error::other(format!("failed to spawn Dokan mount thread: {err}"))
            })?;

        match setup_rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(())) => Ok(Self {
                mount_point,
                thread: Mutex::new(Some(handle)),
                unmounted: AtomicBool::new(false),
            }),
            Ok(Err(message)) => {
                let _ = handle.join();
                Err(io::Error::other(message))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let _ = unmount_dokan(&other_mount_point);
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "timed out waiting for Dokan mount",
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = handle.join();
                Err(io::Error::other(
                    "Dokan mount thread exited before reporting status",
                ))
            }
        }
    }

    /// Mount point string passed to Dokan.
    pub fn mount_point(&self) -> &str {
        &self.mount_point
    }

    /// Whether this handle still considers the mount active.
    pub fn is_mounted(&self) -> bool {
        !self.unmounted.load(Ordering::SeqCst)
    }

    /// Unmount the volume and join the mount thread.
    pub fn unmount(&self) -> io::Result<()> {
        if self.unmounted.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        if !unmount_dokan(&self.mount_point) {
            self.unmounted.store(false, Ordering::SeqCst);
            return Err(io::Error::other("Dokan unmount failed"));
        }
        let handle = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
        Ok(())
    }
}

impl Drop for DokanMount {
    fn drop(&mut self) {
        if !self.unmounted.load(Ordering::SeqCst) {
            if let Err(err) = self.unmount() {
                log::warn!("Dokan unmount during drop failed: {err}");
            }
        }
    }
}

fn unmount_dokan(mount_point: &str) -> bool {
    match U16CString::from_str(mount_point) {
        Ok(wide) => dokan::unmount(&wide),
        Err(_) => false,
    }
}

/// Check whether the Dokan2 driver file and library appear to be installed.
pub fn driver_available() -> bool {
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    system_root
        .join("System32")
        .join("drivers")
        .join("dokan2.sys")
        .is_file()
        && system_root.join("System32").join("dokan2.dll").is_file()
}

/// Query loaded Dokan library and driver versions (e.g. `206` for 2.0.6).
pub fn dokan_versions() -> (u32, u32) {
    ensure_dokan_init();
    (dokan::get_lib_version(), dokan::get_driver_version())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults() {
        let config = MountConfig::new("X:");
        assert_eq!(config.mount_point, "X:");
        assert!(!config.read_only);
        assert_eq!(config.volume_name, "FileBox");
        assert_eq!(config.serial_number, 0);
    }

    #[test]
    fn driver_check_reports_environment() {
        // Informational on developer machines; must not panic even if absent.
        // `dokan_versions` calls into the delay-loaded `dokan2.dll`, so only
        // invoke it when the driver files are actually present.
        if driver_available() {
            let (library, driver) = dokan_versions();
            assert!(library > 0);
            assert!(driver > 0);
        }
    }
}
