//! Plain FTP backend (suppaftp/tokio). Only ciphertext files are transferred.
//!
//! FTP sends credentials and data in plaintext; prefer SFTP when possible.

use std::path::Path;
use std::time::Duration;

use async_trait::async_trait;
use suppaftp::tokio::AsyncFtpStream;
use suppaftp::types::FileType;
use suppaftp::FtpError;
use tokio::time::timeout;

use super::{full_posix_path, normalize_rel, Capabilities, EntryKind, RemoteBackend, RemoteEntry};
use crate::error::{SyncError, SyncResult};

/// FTP connection settings.
#[derive(Debug, Clone)]
pub struct FtpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub root: String,
}

/// FTP backend.
pub struct FtpBackend {
    id: String,
    name: String,
    config: FtpConfig,
}

fn ftp_error_code(err: &FtpError) -> Option<u32> {
    match err {
        FtpError::UnexpectedResponse(response) => Some(response.status.code()),
        _ => None,
    }
}

fn ftp_error_message(err: &FtpError) -> String {
    match err {
        FtpError::UnexpectedResponse(response) => {
            response.as_string().unwrap_or_else(|_| err.to_string())
        }
        _ => err.to_string(),
    }
}

fn is_not_found_ftp(err: &FtpError) -> bool {
    if ftp_error_code(err) != Some(550) {
        return false;
    }
    let lower = ftp_error_message(err).to_lowercase();
    lower.contains("no such")
        || lower.contains("not found")
        || lower.contains("does not exist")
        || lower.contains("not exist")
        || lower.contains("cannot find")
        || lower.contains("no file")
}

fn map_ftp_error(err: FtpError) -> SyncError {
    let code = ftp_error_code(&err);
    let message = ftp_error_message(&err);
    if is_not_found_ftp(&err) {
        return SyncError::NotFound(message);
    }
    match code {
        Some(530) | Some(421) if message.to_lowercase().contains("login") => {
            SyncError::Auth(message)
        }
        Some(530) => SyncError::Auth(message),
        Some(530..=532) => SyncError::Auth(message),
        Some(425) | Some(426) | Some(450) | Some(451) | Some(452) => SyncError::Retryable(message),
        Some(500..=599) => SyncError::Protocol(message),
        _ => match err {
            FtpError::ConnectionError(io_err) => SyncError::Retryable(format!("FTP I/O: {io_err}")),
            FtpError::BadResponse => SyncError::Protocol("invalid FTP response".to_string()),
            FtpError::InvalidAddress(err) => {
                SyncError::Config(format!("invalid FTP address: {err}"))
            }
            FtpError::DataConnectionAlreadyOpen => {
                SyncError::Protocol("FTP data connection already open".to_string())
            }
            other => SyncError::Protocol(other.to_string()),
        },
    }
}

fn parse_ftp_modify(value: &str) -> Option<i64> {
    // MLSD modify format: YYYYMMDDHHMMSS[.sss] in UTC.
    let value = value.trim();
    if value.len() < 14 {
        return None;
    }
    let year: i32 = value[0..4].parse().ok()?;
    let month: u8 = value[4..6].parse().ok()?;
    let day: u8 = value[6..8].parse().ok()?;
    let hour: u8 = value[8..10].parse().ok()?;
    let minute: u8 = value[10..12].parse().ok()?;
    let second: u8 = value[12..14].parse().ok()?;
    let date =
        time::Date::from_calendar_date(year, time::Month::try_from(month).ok()?, day).ok()?;
    let time = time::Time::from_hms(hour, minute, second).ok()?;
    let millis = if let Some(frac) = value.get(14..).and_then(|rest| rest.strip_prefix('.')) {
        let digits: String = frac.chars().take(3).collect();
        digits.parse::<i64>().ok().map(|v| match digits.len() {
            1 => v * 100,
            2 => v * 10,
            _ => v,
        })
    } else {
        None
    };
    Some(
        time::PrimitiveDateTime::new(date, time)
            .assume_utc()
            .unix_timestamp()
            * 1000
            + millis.unwrap_or(0),
    )
}

/// Parsed directory entry (name, is_dir, size, mtime_ms).
type ParsedEntry = (String, bool, u64, Option<i64>);

fn parse_mlsd(lines: &[String]) -> Vec<ParsedEntry> {
    let mut out = Vec::new();
    for line in lines {
        let line = line.trim();
        let Some((facts, name)) = line.split_once(' ') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name == "." || name == ".." {
            continue;
        }
        let mut is_dir = false;
        let mut skip = false;
        let mut size = 0u64;
        let mut mtime = None;
        for fact in facts.split(';') {
            let Some((key, value)) = fact.split_once('=') else {
                continue;
            };
            match key.to_ascii_lowercase().as_str() {
                "type" => match value.to_ascii_lowercase().as_str() {
                    "dir" => is_dir = true,
                    "file" => {}
                    "cdir" | "pdir" => skip = true,
                    _ => {}
                },
                "size" => size = value.parse::<u64>().unwrap_or(0),
                "modify" => mtime = parse_ftp_modify(value),
                _ => {}
            }
        }
        if !skip {
            out.push((name.to_string(), is_dir, size, mtime));
        }
    }
    out
}

fn parse_list_line(line: &str) -> Option<ParsedEntry> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    // Unix format: perms links owner group size month day time/year name
    if line.starts_with('d') || line.starts_with('-') {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 9 {
            return None;
        }
        let is_dir = parts[0].starts_with('d');
        let size = parts[4].parse::<u64>().ok()?;
        let name = parts[8..].join(" ");
        if name == "." || name == ".." {
            return None;
        }
        return Some((name, is_dir, if is_dir { 0 } else { size }, None));
    }
    // Windows/IIS format: MM-DD-YY  hh:mmAM <DIR> name or size name
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() >= 4 && parts[2].eq_ignore_ascii_case("<DIR>") {
        return Some((parts[3..].join(" "), true, 0, None));
    }
    if parts.len() >= 4 && parts[2].chars().all(|c| c.is_ascii_digit()) {
        let size = parts[2].parse::<u64>().ok()?;
        return Some((parts[3..].join(" "), false, size, None));
    }
    None
}

impl FtpBackend {
    /// Create an FTP backend.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        config: FtpConfig,
    ) -> SyncResult<Self> {
        if config.host.trim().is_empty() {
            return Err(SyncError::Config("FTP host is required".to_string()));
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

    async fn connect(&self) -> SyncResult<AsyncFtpStream> {
        let address = (self.config.host.trim(), self.config.port);
        let stream = timeout(Duration::from_secs(30), AsyncFtpStream::connect(address))
            .await
            .map_err(|_| SyncError::Retryable("FTP connect timed out".to_string()))?
            .map_err(map_ftp_error)?;
        let mut stream = stream;
        stream
            .login(self.config.username.as_str(), self.config.password.as_str())
            .await
            .map_err(map_ftp_error)?;
        stream
            .transfer_type(FileType::Binary)
            .await
            .map_err(map_ftp_error)?;
        Ok(stream)
    }

    async fn list_dir(ftp: &mut AsyncFtpStream, path: &str) -> SyncResult<Vec<ParsedEntry>> {
        if let Ok(lines) = ftp.mlsd(Some(path)).await {
            let parsed = parse_mlsd(&lines);
            if !lines.is_empty() && parsed.is_empty() {
                // Fall through to LIST if the server returned non-MLSD text.
            } else {
                return Ok(parsed);
            }
        }
        let lines = ftp.list(Some(path)).await.map_err(map_ftp_error)?;
        Ok(lines
            .iter()
            .filter_map(|line| parse_list_line(line))
            .collect())
    }

    async fn ensure_dirs(ftp: &mut AsyncFtpStream, full_path: &str) -> SyncResult<()> {
        let mut prefix = String::new();
        for segment in full_path.trim_matches('/').split('/') {
            if segment.is_empty() {
                continue;
            }
            prefix.push('/');
            prefix.push_str(segment);
            if let Err(err) = ftp.mkdir(prefix.as_str()).await {
                // Some servers report 550 when the directory already exists.
                if ftp_dir_exists(ftp, prefix.as_str()).await {
                    continue;
                }
                return Err(map_ftp_error(err));
            }
        }
        Ok(())
    }

    async fn stat_with(ftp: &mut AsyncFtpStream, full: &str) -> SyncResult<Option<RemoteEntry>> {
        let trimmed = full.trim_matches('/');
        let (parent, name) = match trimmed.rsplit_once('/') {
            Some((parent, name)) => (format!("/{parent}"), name.to_string()),
            None => ("/".to_string(), trimmed.to_string()),
        };
        let entries = Self::list_dir(ftp, &parent).await?;
        Ok(entries
            .into_iter()
            .find(|(entry_name, ..)| *entry_name == name)
            .map(|(name, is_dir, size, mtime_ms)| RemoteEntry {
                path: name,
                kind: if is_dir {
                    EntryKind::Dir
                } else {
                    EntryKind::File
                },
                size,
                mtime_ms,
                etag: None,
                hash: None,
            }))
    }
}

async fn ftp_dir_exists(ftp: &mut AsyncFtpStream, path: &str) -> bool {
    let trimmed = path.trim_matches('/');
    let (parent, name) = match trimmed.rsplit_once('/') {
        Some((parent, name)) => (format!("/{parent}"), name),
        None => ("/".to_string(), trimmed),
    };
    match FtpBackend::list_dir(ftp, &parent).await {
        Ok(entries) => entries
            .iter()
            .any(|(entry_name, is_dir, ..)| entry_name == name && *is_dir),
        Err(_) => false,
    }
}

#[async_trait]
impl RemoteBackend for FtpBackend {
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
        let mut ftp = self.connect().await?;
        let mut stack = vec![rel_root];
        let mut out = Vec::new();
        while let Some(dir_rel) = stack.pop() {
            let dir_full = self.full(&dir_rel)?;
            let entries = match Self::list_dir(&mut ftp, &dir_full).await {
                Ok(entries) => entries,
                Err(SyncError::NotFound(message)) if dir_rel.is_empty() => {
                    return Err(SyncError::NotFound(message));
                }
                Err(err) => return Err(err),
            };
            for (name, is_dir, size, mtime_ms) in entries {
                let rel = if dir_rel.is_empty() {
                    name.clone()
                } else {
                    format!("{dir_rel}/{name}")
                };
                out.push(RemoteEntry {
                    path: rel.clone(),
                    kind: if is_dir {
                        EntryKind::Dir
                    } else {
                        EntryKind::File
                    },
                    size,
                    mtime_ms,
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
        let _ = ftp.quit().await;
        Ok(out)
    }

    async fn stat(&self, path: &str) -> SyncResult<Option<RemoteEntry>> {
        let rel = normalize_rel(path)?;
        if rel.is_empty() {
            let mut ftp = self.connect().await?;
            let full = self.full("")?;
            let result = match Self::list_dir(&mut ftp, &full).await {
                Ok(_) => Some(RemoteEntry {
                    path: String::new(),
                    kind: EntryKind::Dir,
                    size: 0,
                    mtime_ms: None,
                    etag: None,
                    hash: None,
                }),
                Err(SyncError::NotFound(_)) => None,
                Err(err) => return Err(err),
            };
            let _ = ftp.quit().await;
            return Ok(result);
        }
        let full = self.full(&rel)?;
        let mut ftp = self.connect().await?;
        let mut entry = Self::stat_with(&mut ftp, &full).await?;
        if let Some(value) = entry.as_mut() {
            value.path = rel;
        }
        let _ = ftp.quit().await;
        Ok(entry)
    }

    async fn download(&self, path: &str, dest: &Path) -> SyncResult<()> {
        let rel = normalize_rel(path)?;
        let full = self.full(&rel)?;
        let mut ftp = self.connect().await?;
        let mut stream = ftp.retr_as_stream(full).await.map_err(map_ftp_error)?;
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut file = tokio::fs::File::create(dest).await?;
        let result = async {
            tokio::io::copy(&mut stream, &mut file)
                .await
                .map_err(SyncError::Io)?;
            file.sync_all().await.map_err(SyncError::Io)?;
            stream.finish().await.map_err(map_ftp_error)?;
            Ok(())
        }
        .await;
        let _ = ftp.quit().await;
        result
    }

    async fn upload(&self, path: &str, src: &Path, size: u64) -> SyncResult<RemoteEntry> {
        let rel = normalize_rel(path)?;
        if rel.is_empty() {
            return Err(SyncError::InvalidPath("empty upload path".to_string()));
        }
        let full = self.full(&rel)?;
        let mut ftp = self.connect().await?;
        let mut file = tokio::fs::File::open(src).await?;
        let written = ftp
            .put_file(full.as_str(), &mut file)
            .await
            .map_err(map_ftp_error)?;
        if written != size {
            let _ = ftp.quit().await;
            return Err(SyncError::Retryable(format!(
                "FTP upload size mismatch: expected {size}, sent {written}"
            )));
        }
        let entry = Self::stat_with(&mut ftp, &full).await?;
        let _ = ftp.quit().await;
        Ok(entry.unwrap_or(RemoteEntry {
            path: rel,
            kind: EntryKind::File,
            size,
            mtime_ms: None,
            etag: None,
            hash: None,
        }))
    }

    async fn mkdir(&self, path: &str) -> SyncResult<()> {
        let rel = normalize_rel(path)?;
        let full = self.full(&rel)?;
        if full == "/" {
            return Ok(());
        }
        let mut ftp = self.connect().await?;
        let result = Self::ensure_dirs(&mut ftp, &full).await;
        let _ = ftp.quit().await;
        result
    }

    async fn delete(&self, path: &str, is_dir: bool) -> SyncResult<()> {
        let rel = normalize_rel(path)?;
        if rel.is_empty() {
            return Err(SyncError::InvalidPath(
                "refusing to delete FTP root".to_string(),
            ));
        }
        let full = self.full(&rel)?;
        let mut ftp = self.connect().await?;
        let result = if is_dir {
            ftp.rmdir(full.as_str()).await
        } else {
            ftp.rm(full.as_str()).await
        };
        let result = match result {
            Ok(()) => Ok(()),
            Err(err) if is_not_found_ftp(&err) => Ok(()),
            Err(err) => Err(map_ftp_error(err)),
        };
        let _ = ftp.quit().await;
        result
    }

    async fn r#move(&self, from: &str, to: &str, overwrite: bool) -> SyncResult<()> {
        let from_rel = normalize_rel(from)?;
        let to_rel = normalize_rel(to)?;
        if from_rel == to_rel {
            return Ok(());
        }
        if from_rel.is_empty() || to_rel.is_empty() {
            return Err(SyncError::InvalidPath("cannot move FTP root".to_string()));
        }
        let from_full = self.full(&from_rel)?;
        let to_full = self.full(&to_rel)?;
        let mut ftp = self.connect().await?;
        let result = async {
            if let Some(existing) = Self::stat_with(&mut ftp, &to_full).await? {
                if !overwrite {
                    return Err(SyncError::Conflict(format!(
                        "FTP destination exists: {to_rel}"
                    )));
                }
                let delete_result = if existing.kind == EntryKind::Dir {
                    ftp.rmdir(to_full.as_str()).await.map(|_| ())
                } else {
                    ftp.rm(to_full.as_str()).await.map(|_| ())
                };
                match delete_result {
                    Ok(()) => {}
                    Err(err) if is_not_found_ftp(&err) => {}
                    Err(err) => return Err(map_ftp_error(err)),
                }
            }
            ftp.rename(from_full.as_str(), to_full.as_str())
                .await
                .map_err(map_ftp_error)
        }
        .await;
        let _ = ftp.quit().await;
        result
    }

    async fn ping(&self) -> SyncResult<()> {
        let mut ftp = self.connect().await?;
        let result = ftp.noop().await.map_err(map_ftp_error);
        let _ = ftp.quit().await;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mlsd_and_list_entries() {
        let lines = vec![
            "type=file;size=123;modify=20261222100000; a b.txt".to_string(),
            "type=dir;modify=20261222100000; sub".to_string(),
            "type=cdir; .".to_string(),
        ];
        let parsed = parse_mlsd(&lines);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "a b.txt");
        assert!(!parsed[0].1);
        assert_eq!(parsed[0].2, 123);
        assert!(parsed[0].3.is_some());
        assert!(parsed[1].1);
        let unix = parse_list_line("drwxr-xr-x 2 user group 4096 Dec 22 10:00 dir name").unwrap();
        assert_eq!(unix.0, "dir name");
        assert!(unix.1);
        let file = parse_list_line("-rw-r--r-- 1 user group 42 Dec 22 10:00 data.bin").unwrap();
        assert_eq!(file.0, "data.bin");
        assert_eq!(file.2, 42);
    }

    #[test]
    fn validates_and_joins_ftp_paths() {
        let backend = FtpBackend::new(
            "t",
            "ftp",
            FtpConfig {
                host: "localhost".into(),
                port: 21,
                username: "u".into(),
                password: "p".into(),
                root: "/filebox/backup".into(),
            },
        )
        .unwrap();
        assert_eq!(backend.full("").unwrap(), "/filebox/backup");
        assert_eq!(
            backend.full("dir/a.txt").unwrap(),
            "/filebox/backup/dir/a.txt"
        );
        assert!(backend.full("../x").is_err());
    }
}
