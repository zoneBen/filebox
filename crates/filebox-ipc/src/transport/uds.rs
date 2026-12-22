//! Unix domain socket listener.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use tokio::net::UnixListener;

use super::IpcStream;

/// Unix domain socket listener with current-user peer verification.
pub struct UdsListener {
    listener: UnixListener,
    path: PathBuf,
}

impl UdsListener {
    /// Bind `path`, replacing a stale socket file if present.
    pub fn bind(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            listener,
            path: path.to_path_buf(),
        })
    }

    /// Accept a connection from the same effective user.
    pub async fn accept(&self) -> io::Result<IpcStream> {
        let (stream, _addr) = self.listener.accept().await?;
        if let Ok(cred) = stream.peer_cred() {
            let my_uid = rustix::process::geteuid().as_raw();
            if cred.uid() != my_uid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "IPC peer uid does not match daemon uid",
                ));
            }
        }
        Ok(IpcStream::new(stream))
    }
}

impl Drop for UdsListener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
