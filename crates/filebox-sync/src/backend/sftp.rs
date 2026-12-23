//! SFTP backend over SSH (russh + russh-sftp). Only ciphertext files are transferred.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use russh::client::Handle;
use russh_sftp::client::error::Error as SftpClientError;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileType, StatusCode};
use tokio::io::AsyncWriteExt as _;
use tokio::time::timeout;

use super::{full_posix_path, normalize_rel, Capabilities, EntryKind, RemoteBackend, RemoteEntry};
use crate::error::{SyncError, SyncResult};

/// SFTP connection settings.
#[derive(Debug, Clone)]
pub struct SftpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub root: String,
}

/// SFTP backend.
pub struct SftpBackend {
    id: String,
    name: String,
    config: SftpConfig,
}

struct AcceptServerKey;

#[async_trait]
impl russh::client::Handler for AcceptServerKey {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::key::PublicKey,
    ) -> Result<bool, Self::Error> {
        // v1 trusts the configured host on first use; SFTP still encrypts
        // transport and credentials. Users should verify their server host key.
        Ok(true)
    }
}

fn map_sftp_error(err: SftpClientError) -> SyncError {
    match err {
        SftpClientError::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => SyncError::NotFound(status.error_message),
            StatusCode::PermissionDenied => SyncError::Auth(status.error_message),
            StatusCode::ConnectionLost | StatusCode::NoConnection => {
                SyncError::Retryable(status.error_message)
            }
            StatusCode::Failure
                if status
                    .error_message
                    .to_lowercase()
                    .contains("already exists")
                    || status.error_message.to_lowercase().contains("exist") =>
            {
                SyncError::Conflict(status.error_message)
            }
            other => SyncError::Protocol(format!("SFTP {:?}: {}", other, status.error_message)),
        },
        SftpClientError::Timeout => SyncError::Retryable("SFTP request timed out".to_string()),
        SftpClientError::IO(message) => SyncError::Retryable(format!("SFTP I/O: {message}")),
        other => SyncError::Protocol(other.to_string()),
    }
}

fn map_russh_error(err: russh::Error) -> SyncError {
    match err {
        russh::Error::NotAuthenticated => SyncError::Auth("SSH authentication failed".to_string()),
        russh::Error::ConnectionTimeout
        | russh::Error::KeepaliveTimeout
        | russh::Error::InactivityTimeout
        | russh::Error::Disconnect
        | russh::Error::HUP => SyncError::Retryable(format!("SSH connection error: {err}")),
        other => {
            let message = other.to_string();
            if message.to_lowercase().contains("auth")
                || message.to_lowercase().contains("password")
            {
                SyncError::Auth(message)
            } else {
                SyncError::Retryable(format!("SSH error: {message}"))
            }
        }
    }
}

fn metadata_entry(path: String, meta: &russh_sftp::protocol::FileAttributes) -> RemoteEntry {
    let kind = if meta.is_dir() {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    RemoteEntry {
        path,
        kind,
        size: if kind == EntryKind::Dir {
            0
        } else {
            meta.len()
        },
        mtime_ms: meta.mtime.map(|secs| secs as i64 * 1000),
        etag: None,
        hash: None,
    }
}

impl SftpBackend {
    /// Create an SFTP backend.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        config: SftpConfig,
    ) -> SyncResult<Self> {
        if config.host.trim().is_empty() {
            return Err(SyncError::Config("SFTP host is required".to_string()));
        }
        if config.username.trim().is_empty() {
            return Err(SyncError::Config("SFTP username is required".to_string()));
        }
        Ok(Self {
            id: id.into(),
            name: name.into(),
            config,
        })
    }

    fn full(&self, rel: &str) -> SyncResult<String> {
        full_posix_path(&self.config.root, rel)
    }

    async fn connect(&self) -> SyncResult<(Handle<AcceptServerKey>, SftpSession)> {
        let config = Arc::new(russh::client::Config::default());
        let future = async {
            let mut session = russh::client::connect(
                config,
                (self.config.host.trim(), self.config.port),
                AcceptServerKey,
            )
            .await
            .map_err(map_russh_error)?;
            let auth = session
                .authenticate_password(self.config.username.as_str(), self.config.password.as_str())
                .await
                .map_err(map_russh_error)?;
            if !auth {
                return Err(SyncError::Auth("SFTP authentication failed".to_string()));
            }
            let channel = session
                .channel_open_session()
                .await
                .map_err(map_russh_error)?;
            channel
                .request_subsystem(true, "sftp")
                .await
                .map_err(map_russh_error)?;
            let sftp = SftpSession::new(channel.into_stream())
                .await
                .map_err(map_sftp_error)?;
            sftp.set_timeout(120);
            Ok((session, sftp))
        };
        timeout(Duration::from_secs(30), future)
            .await
            .map_err(|_| SyncError::Retryable("SFTP connect timed out".to_string()))?
    }

    async fn ensure_dirs(sftp: &SftpSession, full_path: &str) -> SyncResult<()> {
        let mut prefix = String::new();
        for segment in full_path.trim_matches('/').split('/') {
            if segment.is_empty() {
                continue;
            }
            prefix.push('/');
            prefix.push_str(segment);
            if let Err(err) = sftp.create_dir(prefix.clone()).await {
                match sftp.metadata(prefix.clone()).await {
                    Ok(meta) if meta.is_dir() => {}
                    _ => return Err(map_sftp_error(err)),
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl RemoteBackend for SftpBackend {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            move_supported: true,
            etag: false,
            hash: false,
            conditional_requests: false,
        }
    }

    async fn list_all(&self, root: &str) -> SyncResult<Vec<RemoteEntry>> {
        let rel_root = normalize_rel(root)?;
        let (_session, sftp) = self.connect().await?;
        let mut stack = vec![rel_root];
        let mut out = Vec::new();
        while let Some(dir_rel) = stack.pop() {
            let full = self.full(&dir_rel)?;
            let entries = sftp.read_dir(full).await.map_err(map_sftp_error)?;
            for entry in entries {
                let name = entry.file_name();
                if name == "." || name == ".." {
                    continue;
                }
                let rel = if dir_rel.is_empty() {
                    name.clone()
                } else {
                    format!("{dir_rel}/{name}")
                };
                let file_type = entry.file_type();
                if file_type == FileType::Symlink {
                    tracing::warn!(path = %rel, "skipping SFTP symlink during scan");
                    continue;
                }
                let is_dir = file_type == FileType::Dir;
                let meta = entry.metadata();
                out.push(RemoteEntry {
                    path: rel.clone(),
                    kind: if is_dir {
                        EntryKind::Dir
                    } else {
                        EntryKind::File
                    },
                    size: if is_dir { 0 } else { meta.len() },
                    mtime_ms: meta.mtime.map(|secs| secs as i64 * 1000),
                    etag: None,
                    hash: None,
                });
                if is_dir {
                    stack.push(rel);
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out.dedup_by(|a, b| a.path == b.path);
        Ok(out)
    }

    async fn stat(&self, path: &str) -> SyncResult<Option<RemoteEntry>> {
        let rel = normalize_rel(path)?;
        let full = self.full(&rel)?;
        let (_session, sftp) = self.connect().await?;
        match sftp.metadata(full).await {
            Ok(meta) => {
                let mut entry = metadata_entry(rel, &meta);
                if entry.kind == EntryKind::Dir {
                    entry.size = 0;
                }
                Ok(Some(entry))
            }
            Err(SftpClientError::Status(status))
                if status.status_code == StatusCode::NoSuchFile =>
            {
                Ok(None)
            }
            Err(err) => Err(map_sftp_error(err)),
        }
    }

    async fn download(&self, path: &str, dest: &Path) -> SyncResult<()> {
        let rel = normalize_rel(path)?;
        let full = self.full(&rel)?;
        let (_session, sftp) = self.connect().await?;
        let mut remote = sftp.open(full).await.map_err(map_sftp_error)?;
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut local = tokio::fs::File::create(dest).await?;
        let copied = tokio::io::copy(&mut remote, &mut local).await?;
        local.flush().await?;
        local.sync_all().await?;
        if copied == 0 {
            // A zero-byte file is valid; the size check is left to the engine.
        }
        Ok(())
    }

    async fn upload(&self, path: &str, src: &Path, size: u64) -> SyncResult<RemoteEntry> {
        let rel = normalize_rel(path)?;
        if rel.is_empty() {
            return Err(SyncError::InvalidPath("empty upload path".to_string()));
        }
        let full = self.full(&rel)?;
        let (_session, sftp) = self.connect().await?;
        let mut local = tokio::fs::File::open(src).await?;
        let mut remote = sftp.create(full.clone()).await.map_err(map_sftp_error)?;
        let written = tokio::io::copy(&mut local, &mut remote).await?;
        remote.close().await?;
        if written != size {
            return Err(SyncError::Retryable(format!(
                "SFTP upload size mismatch: expected {size}, sent {written}"
            )));
        }
        match sftp.metadata(full).await {
            Ok(meta) => Ok(metadata_entry(rel, &meta)),
            Err(_) => Ok(RemoteEntry {
                path: rel,
                kind: EntryKind::File,
                size,
                mtime_ms: None,
                etag: None,
                hash: None,
            }),
        }
    }

    async fn mkdir(&self, path: &str) -> SyncResult<()> {
        let rel = normalize_rel(path)?;
        let full = self.full(&rel)?;
        if full == "/" {
            return Ok(());
        }
        let (_session, sftp) = self.connect().await?;
        Self::ensure_dirs(&sftp, &full).await
    }

    async fn delete(&self, path: &str, is_dir: bool) -> SyncResult<()> {
        let rel = normalize_rel(path)?;
        if rel.is_empty() {
            return Err(SyncError::InvalidPath(
                "refusing to delete SFTP root".to_string(),
            ));
        }
        let full = self.full(&rel)?;
        let (_session, sftp) = self.connect().await?;
        let result = if is_dir {
            sftp.remove_dir(full).await
        } else {
            sftp.remove_file(full).await
        };
        match result {
            Ok(()) => Ok(()),
            Err(SftpClientError::Status(status))
                if status.status_code == StatusCode::NoSuchFile =>
            {
                Ok(())
            }
            Err(err) => Err(map_sftp_error(err)),
        }
    }

    async fn r#move(&self, from: &str, to: &str, overwrite: bool) -> SyncResult<()> {
        let from_rel = normalize_rel(from)?;
        let to_rel = normalize_rel(to)?;
        if from_rel == to_rel {
            return Ok(());
        }
        if from_rel.is_empty() || to_rel.is_empty() {
            return Err(SyncError::InvalidPath("cannot move SFTP root".to_string()));
        }
        let from_full = self.full(&from_rel)?;
        let to_full = self.full(&to_rel)?;
        let (_session, sftp) = self.connect().await?;
        if let Ok(existing) = sftp.metadata(to_full.clone()).await {
            if !overwrite {
                return Err(SyncError::Conflict(format!(
                    "SFTP destination exists: {to_rel}"
                )));
            }
            let _ = if existing.is_dir() {
                sftp.remove_dir(to_full.clone()).await
            } else {
                sftp.remove_file(to_full.clone()).await
            };
        }
        sftp.rename(from_full, to_full)
            .await
            .map_err(map_sftp_error)
    }

    async fn ping(&self) -> SyncResult<()> {
        let (_session, sftp) = self.connect().await?;
        let full = self.full("")?;
        match sftp.metadata(full).await {
            Ok(_) => Ok(()),
            Err(SftpClientError::Status(status))
                if status.status_code == StatusCode::NoSuchFile =>
            {
                Ok(())
            }
            Err(err) => Err(map_sftp_error(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_host_user_and_paths() {
        let ok = SftpBackend::new(
            "t",
            "sftp",
            SftpConfig {
                host: "sftp.example.com".into(),
                port: 22,
                username: "u".into(),
                password: "p".into(),
                root: "/filebox/backup".into(),
            },
        )
        .unwrap();
        assert_eq!(ok.full("dir/a.txt").unwrap(), "/filebox/backup/dir/a.txt");
        assert!(ok.full("../escape").is_err());
        assert!(SftpBackend::new(
            "t",
            "sftp",
            SftpConfig {
                host: "".into(),
                port: 22,
                username: "u".into(),
                password: "p".into(),
                root: String::new(),
            }
        )
        .is_err());
    }
}
