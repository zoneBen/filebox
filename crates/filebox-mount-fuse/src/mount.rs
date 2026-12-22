//! FUSE mount lifecycle management (`mount` / `unmount`).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use filebox_mount::Vfs;
use fuser::{BackgroundSession, Config, MountOption, SessionACL};

use crate::fs::FuseFilesystem;

/// Mount configuration for a Linux FUSE mount.
#[derive(Debug, Clone)]
pub struct MountConfig {
    /// Existing directory where the vault is mounted.
    pub mount_point: PathBuf,
    /// Mount read-only and reject writes at the FUSE access layer.
    pub read_only: bool,
    /// Allow access by users other than the mounting user (`allow_other`).
    pub allow_other: bool,
    /// Filesystem name shown in mtab (default `filebox`).
    pub fs_name: String,
    /// Filesystem subtype shown in mtab (default `filebox`).
    pub subtype: String,
    /// Automatically unmount when the process exits (default true).
    pub auto_unmount: bool,
    /// Number of FUSE session worker threads (default 4).
    pub n_threads: Option<usize>,
}

impl MountConfig {
    /// Create a default configuration for the given mount point.
    pub fn new(mount_point: impl Into<PathBuf>) -> Self {
        Self {
            mount_point: mount_point.into(),
            read_only: false,
            allow_other: false,
            fs_name: "filebox".to_string(),
            subtype: "filebox".to_string(),
            auto_unmount: true,
            n_threads: Some(4),
        }
    }
}

/// Handle to a running FUSE mount.
pub struct FuseMount {
    session: Mutex<Option<BackgroundSession>>,
    mount_point: PathBuf,
    read_only: bool,
}

impl FuseMount {
    /// Spawn a FUSE mount for `vfs` at `config.mount_point`.
    pub fn mount(vfs: Arc<Vfs>, config: MountConfig) -> io::Result<Self> {
        let metadata = std::fs::metadata(&config.mount_point)?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "FUSE mount point is not a directory",
            ));
        }

        let mut mount_options = vec![
            MountOption::FSName(config.fs_name.clone()),
            MountOption::Subtype(config.subtype.clone()),
        ];
        if config.read_only {
            mount_options.push(MountOption::RO);
        }
        if config.auto_unmount {
            mount_options.push(MountOption::AutoUnmount);
        }

        let mut options = Config::default();
        options.mount_options = mount_options;
        options.acl = if config.allow_other {
            SessionACL::All
        } else {
            SessionACL::Owner
        };
        options.n_threads = Some(config.n_threads.unwrap_or(4).max(1));

        let fs = FuseFilesystem::new(vfs, config.read_only);
        let session = fuser::spawn_mount(fs, &config.mount_point, &options)?;
        log::info!(
            "mounted FileBox FUSE filesystem at {} (read_only={})",
            config.mount_point.display(),
            config.read_only
        );
        Ok(Self {
            session: Mutex::new(Some(session)),
            mount_point: config.mount_point,
            read_only: config.read_only,
        })
    }

    /// Mount point directory.
    pub fn mount_point(&self) -> &Path {
        &self.mount_point
    }

    /// Whether the mount is still active (not yet unmounted through this handle).
    pub fn is_mounted(&self) -> bool {
        self.session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Whether the mount was configured read-only.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Unmount and wait for the FUSE session thread to finish.
    ///
    /// Calling this more than once is harmless.
    pub fn unmount(&self) -> io::Result<()> {
        let session = self
            .session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        match session {
            Some(session) => {
                log::info!("unmounting FileBox FUSE at {}", self.mount_point.display());
                session.umount_and_join()
            }
            None => Ok(()),
        }
    }
}

impl Drop for FuseMount {
    fn drop(&mut self) {
        let session = self
            .session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(session) = session {
            if let Err(err) = session.umount_and_join() {
                log::warn!("FUSE unmount failed during drop: {err}");
            }
        }
    }
}
