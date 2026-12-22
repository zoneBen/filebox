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
        // Group access is required so users added to the `filebox` group can
        // use fileboxctl; peer credentials are still verified in accept().
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))?;
        Ok(Self {
            listener,
            path: path.to_path_buf(),
        })
    }

    /// Accept a connection from the daemon user, root, or a member of the
    /// daemon's primary group (e.g. users added to the `filebox` group).
    pub async fn accept(&self) -> io::Result<IpcStream> {
        let (stream, _addr) = self.listener.accept().await?;
        let cred = stream.peer_cred()?;
        let my_uid = rustix::process::geteuid().as_raw();
        let my_gid = rustix::process::getegid().as_raw();
        let peer_uid = cred.uid() as u32;
        let peer_gid = cred.gid() as u32;
        let peer_pid = cred.pid().unwrap_or(0);
        if !peer_is_authorized(my_uid, my_gid, peer_uid, peer_gid, peer_pid) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC peer is not the daemon user or a member of its group",
            ));
        }
        Ok(IpcStream::new(stream))
    }
}

impl Drop for UdsListener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Authorization predicate for local IPC peers.
///
/// Allows the daemon user, root (daemon administration), and processes whose
/// primary or supplementary groups include the daemon's primary group. The
/// socket itself is mode 0660 so the kernel enforces the same boundary.
fn peer_is_authorized(
    my_uid: u32,
    my_gid: u32,
    peer_uid: u32,
    peer_gid: u32,
    peer_pid: i32,
) -> bool {
    if peer_uid == my_uid || peer_uid == 0 || peer_gid == my_gid {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        if peer_pid > 0 {
            if let Ok(status) = std::fs::read_to_string(format!("/proc/{peer_pid}/status")) {
                for line in status.lines() {
                    if let Some(rest) = line.strip_prefix("Groups:") {
                        if rest
                            .split_whitespace()
                            .filter_map(|value| value.parse::<u32>().ok())
                            .any(|gid| gid == my_gid)
                        {
                            return true;
                        }
                    }
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = peer_pid;
    false
}

#[cfg(test)]
mod tests {
    use super::peer_is_authorized;

    #[test]
    fn peer_authorization_allows_owner_root_and_group() {
        assert!(peer_is_authorized(1000, 1000, 1000, 2000, 0));
        assert!(peer_is_authorized(1000, 1000, 0, 0, 0));
        assert!(peer_is_authorized(1000, 1000, 2000, 1000, 0));
        assert!(!peer_is_authorized(1000, 1000, 2000, 2000, 0));
    }
}
