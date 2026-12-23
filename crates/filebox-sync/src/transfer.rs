//! Temporary-file, atomic replace, retry and time helpers.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rand::rngs::OsRng;
use rand::RngCore;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use crate::error::{SyncError, SyncResult};

/// Current UTC time formatted as RFC3339.
pub fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

/// Format unix seconds as RFC3339 (best-effort).
pub fn unix_to_rfc3339(seconds: i64) -> String {
    OffsetDateTime::from_unix_timestamp(seconds)
        .ok()
        .and_then(|time| time.format(&Rfc3339).ok())
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

/// Short unique temp path in `dir` with the excluded `.filebox-tmp` suffix.
pub fn temp_file_path(dir: &Path, tag: &str) -> PathBuf {
    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    let short_tag: String = tag
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();
    let prefix = if short_tag.is_empty() {
        "fb".to_string()
    } else {
        short_tag
    };
    dir.join(format!(".{prefix}-{}.filebox-tmp", hex::encode(bytes)))
}

/// Short unique remote temp path in the same directory, excluded by scanners.
pub fn remote_temp_path(rel_path: &str) -> String {
    let mut bytes = [0u8; 8];
    OsRng.fill_bytes(&mut bytes);
    let name = format!(".fb-{}.filebox-part", hex::encode(bytes));
    match rel_path.rsplit_once('/') {
        Some((dir, _)) => format!("{dir}/{name}"),
        None => name,
    }
}

/// Whether a remote relative path is a transfer temp artifact left behind by
/// an interrupted upload or an older temp-file upload strategy.
pub fn is_temp_artifact_path(rel_path: &str) -> bool {
    let path = rel_path.trim_matches('/');
    path.ends_with(".filebox-part") || path.ends_with(".filebox-tmp")
}

/// Atomically replace `target` with `temp` (same directory expected).
pub fn atomic_replace(temp: &Path, target: &Path) -> SyncResult<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(temp, target) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            // Windows cannot rename over an existing file.
            if target.exists() {
                if let Err(remove_err) = std::fs::remove_file(target) {
                    let _ = std::fs::remove_file(temp);
                    return Err(SyncError::Io(remove_err));
                }
                if let Err(retry_err) = std::fs::rename(temp, target) {
                    let _ = std::fs::remove_file(temp);
                    return Err(SyncError::Io(retry_err));
                }
                Ok(())
            } else {
                let _ = std::fs::remove_file(temp);
                Err(SyncError::Io(first_err))
            }
        }
    }
}

/// Retry an async operation on retryable errors with exponential backoff.
pub async fn retry_async<F, Fut, T>(
    retries: u32,
    base_delay: Duration,
    mut operation: F,
) -> SyncResult<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = SyncResult<T>>,
{
    let mut attempt = 0u32;
    loop {
        match operation().await {
            Ok(value) => return Ok(value),
            Err(err) if err.is_retryable() && attempt < retries => {
                let delay = base_delay * (1u32 << attempt.min(8));
                tracing::warn!(
                    attempt = attempt + 1,
                    delay_ms = delay.as_millis(),
                    error = %err,
                    "sync operation failed; retrying"
                );
                tokio::time::sleep(delay).await;
                attempt += 1;
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn temp_paths_are_excluded_and_short() {
        let tmp = tempfile::tempdir().unwrap();
        let path = temp_file_path(tmp.path(), "abcdef");
        let name = path.file_name().unwrap().to_string_lossy();
        assert!(name.ends_with(".filebox-tmp"));
        assert!(name.len() < 40);
        let remote = remote_temp_path("dir/a.txt");
        assert!(remote.starts_with("dir/"));
        assert!(remote.ends_with(".filebox-part"));
        assert!(!remote.contains("a.txt"));
    }

    #[test]
    fn atomic_replace_overwrites_existing() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        std::fs::write(&target, b"old").unwrap();
        let temp = tmp.path().join("temp");
        std::fs::write(&temp, b"new").unwrap();
        atomic_replace(&temp, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert!(!temp.exists());
    }

    #[tokio::test]
    async fn retries_only_retryable_errors() {
        let attempts = AtomicU32::new(0);
        let result = retry_async(3, Duration::from_millis(1), || async {
            let count = attempts.fetch_add(1, Ordering::SeqCst);
            if count < 2 {
                Err(SyncError::Retryable("busy".into()))
            } else {
                Ok(42)
            }
        })
        .await
        .unwrap();
        assert_eq!(result, 42);
        assert_eq!(attempts.load(Ordering::SeqCst), 3);

        let calls = AtomicU32::new(0);
        let err = retry_async(3, Duration::from_millis(1), || async {
            calls.fetch_add(1, Ordering::SeqCst);
            Err::<(), _>(SyncError::Auth("bad".into()))
        })
        .await
        .unwrap_err();
        assert!(err.is_auth());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
