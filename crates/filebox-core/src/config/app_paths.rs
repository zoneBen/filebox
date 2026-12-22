//! Default application directories.
//!
//! Linux installs keep all default runtime/logging/config/data directories
//! under `/opt/apps/filebox/`. `FILEBOX_HOME` (or [`AppPaths::with_root`])
//! overrides the root for development and tests. Windows uses
//! `%LOCALAPPDATA%\FileBox\`.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Default Linux install/runtime root.
pub const LINUX_DEFAULT_ROOT: &str = "/opt/apps/filebox";

/// Resolved application directory layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    root: PathBuf,
}

impl AppPaths {
    /// Resolve paths from the environment (`FILEBOX_HOME` or platform default).
    pub fn resolve() -> Self {
        if let Some(home) = env::var_os("FILEBOX_HOME") {
            if !home.is_empty() {
                return Self::with_root(PathBuf::from(home));
            }
        }
        Self::with_root(default_root())
    }

    /// Construct a layout rooted at an explicit directory.
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Root directory (`FILEBOX_HOME`, default `/opt/apps/filebox` on Linux,
    /// `%LOCALAPPDATA%\FileBox` on Windows).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `bin/` (Linux packages; informational on Windows).
    pub fn bin_dir(&self) -> PathBuf {
        self.root.join("bin")
    }

    /// `config/` — `config.toml`, `vaults.json`, `web.token`.
    pub fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }

    /// `logs/` — rolling daemon logs.
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// `run/` — daemon socket, PID file, `web.port`.
    pub fn run_dir(&self) -> PathBuf {
        self.root.join("run")
    }

    /// `data/` — sync state DBs, credential fallback, export cache.
    pub fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    /// Create the standard directories if missing.
    ///
    /// On Unix: `config/` and `data/` are 0700; root/logs/run are 0750.
    pub fn create_dirs(&self) -> io::Result<()> {
        for dir in [
            self.root.clone(),
            self.config_dir(),
            self.logs_dir(),
            self.run_dir(),
            self.data_dir(),
        ] {
            fs::create_dir_all(&dir)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(self.root(), fs::Permissions::from_mode(0o750))?;
            fs::set_permissions(self.config_dir(), fs::Permissions::from_mode(0o700))?;
            fs::set_permissions(self.data_dir(), fs::Permissions::from_mode(0o700))?;
            fs::set_permissions(self.logs_dir(), fs::Permissions::from_mode(0o750))?;
            fs::set_permissions(self.run_dir(), fs::Permissions::from_mode(0o750))?;
        }
        Ok(())
    }
}

#[cfg(windows)]
fn default_root() -> PathBuf {
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("FileBox");
    }
    if let Some(profile) = env::var_os("USERPROFILE") {
        return PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join("FileBox");
    }
    PathBuf::from("FileBox")
}

#[cfg(not(windows))]
fn default_root() -> PathBuf {
    PathBuf::from(LINUX_DEFAULT_ROOT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_under_custom_root() {
        let paths = AppPaths::with_root("/tmp/filebox-test");
        assert_eq!(paths.root(), Path::new("/tmp/filebox-test"));
        assert_eq!(paths.bin_dir(), Path::new("/tmp/filebox-test/bin"));
        assert_eq!(paths.config_dir(), Path::new("/tmp/filebox-test/config"));
        assert_eq!(paths.logs_dir(), Path::new("/tmp/filebox-test/logs"));
        assert_eq!(paths.run_dir(), Path::new("/tmp/filebox-test/run"));
        assert_eq!(paths.data_dir(), Path::new("/tmp/filebox-test/data"));
    }

    #[test]
    fn create_dirs_creates_all() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("home");
        let paths = AppPaths::with_root(&root);
        paths.create_dirs().unwrap();
        assert!(paths.config_dir().is_dir());
        assert!(paths.logs_dir().is_dir());
        assert!(paths.run_dir().is_dir());
        assert!(paths.data_dir().is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(paths.config_dir()), 0o700);
            assert_eq!(mode(paths.data_dir()), 0o700);
            assert_eq!(mode(paths.logs_dir()), 0o750);
            assert_eq!(mode(paths.run_dir()), 0o750);
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn linux_default_root_constant() {
        assert_eq!(LINUX_DEFAULT_ROOT, "/opt/apps/filebox");
        assert_eq!(default_root(), PathBuf::from("/opt/apps/filebox"));
    }
}
