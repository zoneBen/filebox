//! OpenList REST API backend (`/api/fs/*`).

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use reqwest::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE};
use reqwest::{Client, Method, StatusCode};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt as _;
use tokio_util::io::ReaderStream;
use url::Url;

use super::{Capabilities, EntryKind, RemoteBackend, RemoteEntry};
use crate::error::{SyncError, SyncResult};

/// OpenList connection settings.
#[derive(Debug, Clone)]
pub struct OpenListConfig {
    pub base_url: String,
    pub token: String,
    pub root: String,
    pub allow_insecure_http: bool,
}

/// OpenList REST backend.
pub struct OpenListBackend {
    id: String,
    name: String,
    base_url: Url,
    token: String,
    root: String,
    client: Client,
}

#[derive(Debug, Deserialize)]
struct ApiEnvelope {
    #[serde(default)]
    code: i32,
    #[serde(default)]
    message: String,
    #[serde(default)]
    data: Value,
}

#[derive(Debug, Deserialize)]
struct ListData {
    #[serde(default)]
    content: Vec<ListEntry>,
    #[serde(default)]
    total: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ListEntry {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    is_dir: bool,
    #[serde(default)]
    modified: Option<String>,
    #[serde(default)]
    hashinfo: Option<String>,
    #[serde(default)]
    sign: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct GetData {
    #[serde(default)]
    size: u64,
    #[serde(default)]
    is_dir: bool,
    #[serde(default)]
    modified: Option<String>,
    #[serde(default)]
    raw_url: Option<String>,
    #[serde(default)]
    sign: Option<String>,
    #[serde(default)]
    hashinfo: Option<String>,
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

fn validate_url(base_url: &str, allow_insecure_http: bool) -> SyncResult<Url> {
    let url = Url::parse(base_url.trim())
        .map_err(|err| SyncError::Config(format!("invalid OpenList URL: {err}")))?;
    match url.scheme() {
        "https" => {}
        "http" => {
            let host = url.host_str().unwrap_or("");
            if !allow_insecure_http && !is_loopback_host(host) {
                return Err(SyncError::Config(
                    "plain HTTP is only allowed for loopback hosts unless allow_insecure_http is enabled"
                        .to_string(),
                ));
            }
        }
        other => {
            return Err(SyncError::Config(format!(
                "unsupported URL scheme '{other}' (expected https)"
            )))
        }
    }
    if url.host_str().is_none() {
        return Err(SyncError::Config("OpenList URL missing host".to_string()));
    }
    Ok(url)
}

fn map_reqwest(err: reqwest::Error) -> SyncError {
    if err.is_timeout() || err.is_connect() || err.is_request() {
        SyncError::Retryable(err.to_string())
    } else {
        SyncError::Http(err.to_string())
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn parse_modified_ms(value: Option<&str>) -> Option<i64> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(parsed) =
        time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339)
    {
        return Some(parsed.unix_timestamp() * 1000);
    }
    let normalized = text.replace(' ', "T");
    let with_z = if normalized.ends_with('Z') || normalized.contains('+') {
        normalized
    } else {
        format!("{normalized}Z")
    };
    time::OffsetDateTime::parse(&with_z, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(|parsed| parsed.unix_timestamp() * 1000)
}

fn map_message_error(message: &str, status: StatusCode) -> SyncError {
    let lower = message.to_lowercase();
    if status == StatusCode::UNAUTHORIZED
        || status == StatusCode::FORBIDDEN
        || lower.contains("token")
        || lower.contains("unauthorized")
        || lower.contains("auth")
    {
        return SyncError::Auth(message.to_string());
    }
    if status == StatusCode::NOT_FOUND
        || lower.contains("not found")
        || lower.contains("not exist")
        || lower.contains("no such")
        || message.contains("不存在")
    {
        return SyncError::NotFound(message.to_string());
    }
    if status.is_server_error()
        || matches!(status.as_u16(), 408 | 409 | 423 | 429)
        || lower.contains("timeout")
        || lower.contains("temporar")
    {
        return SyncError::Retryable(message.to_string());
    }
    if message.trim().is_empty() {
        SyncError::Protocol(format!("OpenList request failed with status {status}"))
    } else {
        SyncError::Protocol(message.to_string())
    }
}

impl OpenListBackend {
    /// Create an OpenList backend from configuration.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        config: OpenListConfig,
    ) -> SyncResult<Self> {
        let base_url = validate_url(&config.base_url, config.allow_insecure_http)?;
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|err| SyncError::Config(format!("failed to build HTTP client: {err}")))?;
        let root = normalize_root(&config.root);
        Ok(Self {
            id: id.into(),
            name: name.into(),
            base_url,
            token: config.token,
            root,
            client,
        })
    }

    fn full_path(&self, rel_path: &str) -> SyncResult<String> {
        let rel = rel_path.trim_matches('/');
        if !rel.is_empty() {
            for segment in rel.split('/') {
                if segment.is_empty() || segment == "." || segment == ".." {
                    return Err(SyncError::InvalidPath(format!(
                        "invalid OpenList path: {rel_path}"
                    )));
                }
            }
        }
        if rel.is_empty() {
            Ok(if self.root.is_empty() {
                "/".to_string()
            } else {
                self.root.clone()
            })
        } else if self.root.is_empty() {
            Ok(format!("/{rel}"))
        } else {
            Ok(format!("{}/{rel}", self.root))
        }
    }

    fn endpoint(&self, path: &str) -> SyncResult<Url> {
        let mut url = self.base_url.clone();
        let base_path = self.base_url.path().trim_end_matches('/').to_string();
        url.set_path(&format!("{base_path}{path}"));
        url.set_query(None);
        Ok(url)
    }

    fn auth(&self) -> String {
        self.token.clone()
    }

    async fn post_api(&self, endpoint: &str, body: Value) -> SyncResult<Value> {
        let url = self.endpoint(endpoint)?;
        let response = self
            .client
            .post(url)
            .header(AUTHORIZATION, self.auth())
            .json(&body)
            .send()
            .await
            .map_err(map_reqwest)?;
        let status = response.status();
        let text = response.text().await.map_err(map_reqwest)?;
        if let Ok(envelope) = serde_json::from_str::<ApiEnvelope>(&text) {
            if status == StatusCode::OK && (envelope.code == 200 || envelope.code == 0) {
                return Ok(envelope.data);
            }
            let message = if envelope.message.is_empty() {
                format!("OpenList error code {}", envelope.code)
            } else {
                envelope.message
            };
            if envelope.code == 401 || envelope.code == 403 {
                return Err(SyncError::Auth(message));
            }
            if envelope.code == 404 {
                return Err(SyncError::NotFound(message));
            }
            let effective_status = if envelope.code >= 500 {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                status
            };
            return Err(map_message_error(&message, effective_status));
        }
        let trimmed = text.trim();
        let message = if trimmed.is_empty() {
            format!("OpenList HTTP {status}")
        } else {
            trimmed.chars().take(200).collect()
        };
        if status.is_success() {
            return Err(SyncError::Protocol(format!(
                "OpenList returned non-JSON response: {message}"
            )));
        }
        Err(map_message_error(&message, status))
    }

    async fn get_data(&self, rel_path: &str) -> SyncResult<GetData> {
        let data = self
            .post_api(
                "/api/fs/get",
                json!({ "path": self.full_path(rel_path)?, "password": "" }),
            )
            .await?;
        serde_json::from_value(data)
            .map_err(|err| SyncError::Protocol(format!("invalid OpenList get response: {err}")))
    }

    fn entry_from_list(rel_path: String, entry: &ListEntry) -> RemoteEntry {
        let hash = entry
            .hashinfo
            .as_deref()
            .and_then(extract_md5)
            .map(|md5| format!("md5:{md5}"));
        let _ = &entry.sign;
        RemoteEntry {
            path: rel_path,
            kind: if entry.is_dir {
                EntryKind::Dir
            } else {
                EntryKind::File
            },
            size: if entry.is_dir { 0 } else { entry.size },
            mtime_ms: parse_modified_ms(entry.modified.as_deref()),
            etag: hash.clone(),
            hash,
        }
    }
}

fn normalize_root(root: &str) -> String {
    let trimmed = root.trim().trim_matches('/');
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("/{trimmed}")
    }
}

fn extract_md5(raw: &str) -> Option<String> {
    // OpenList hashinfo may be JSON like {"md5":"..."} or a plain hex string.
    if let Ok(value) = serde_json::from_str::<Value>(raw) {
        if let Some(md5) = value.get("md5").and_then(Value::as_str) {
            return Some(md5.to_string());
        }
    }
    let trimmed = raw.trim();
    if trimmed.len() == 32 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

#[async_trait]
impl RemoteBackend for OpenListBackend {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            move_supported: true,
            etag: true,
            hash: true,
            conditional_requests: false,
        }
    }

    async fn list_all(&self, root: &str) -> SyncResult<Vec<RemoteEntry>> {
        let rel_root = root.trim_matches('/').to_string();
        let mut stack = vec![rel_root];
        let mut entries = Vec::new();
        let per_page = 200u64;
        while let Some(dir_rel) = stack.pop() {
            let mut page = 1u64;
            let mut collected = 0u64;
            loop {
                let full = self.full_path(&dir_rel)?;
                let data = self
                    .post_api(
                        "/api/fs/list",
                        json!({
                            "path": full,
                            "password": "",
                            "page": page,
                            "per_page": per_page,
                            "refresh": false
                        }),
                    )
                    .await?;
                let list: ListData = serde_json::from_value(data).map_err(|err| {
                    SyncError::Protocol(format!("invalid OpenList list response: {err}"))
                })?;
                let count = list.content.len() as u64;
                collected += count;
                for entry in &list.content {
                    if entry.name.is_empty() {
                        continue;
                    }
                    let rel = if dir_rel.is_empty() {
                        entry.name.clone()
                    } else {
                        format!("{dir_rel}/{}", entry.name)
                    };
                    entries.push(Self::entry_from_list(rel.clone(), entry));
                    if entry.is_dir {
                        stack.push(rel);
                    }
                }
                let total_done = list.total.map(|total| collected >= total).unwrap_or(false);
                if count < per_page || count == 0 || total_done {
                    break;
                }
                page += 1;
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        entries.dedup_by(|a, b| a.path == b.path);
        Ok(entries)
    }

    async fn stat(&self, path: &str) -> SyncResult<Option<RemoteEntry>> {
        let rel = path.trim_matches('/').to_string();
        match self.get_data(&rel).await {
            Ok(data) => {
                let hash = data
                    .hashinfo
                    .as_deref()
                    .and_then(extract_md5)
                    .map(|md5| format!("md5:{md5}"));
                Ok(Some(RemoteEntry {
                    path: rel,
                    kind: if data.is_dir {
                        EntryKind::Dir
                    } else {
                        EntryKind::File
                    },
                    size: data.size,
                    mtime_ms: parse_modified_ms(data.modified.as_deref()),
                    etag: hash.clone(),
                    hash,
                }))
            }
            Err(SyncError::NotFound(_)) => Ok(None),
            Err(err) => Err(err),
        }
    }

    async fn download(&self, path: &str, dest: &Path) -> SyncResult<()> {
        let rel = path.trim_matches('/').to_string();
        let data = self.get_data(&rel).await?;
        let raw_url = data.raw_url.unwrap_or_default();
        let sign = data.sign.or_else(|| {
            if raw_url.is_empty() {
                None
            } else {
                Some(String::new())
            }
        });
        let url = if !raw_url.is_empty() {
            if raw_url.starts_with("http://") || raw_url.starts_with("https://") {
                Url::parse(&raw_url)
                    .map_err(|err| SyncError::Protocol(format!("invalid raw_url: {err}")))?
            } else {
                self.base_url
                    .join(&raw_url)
                    .map_err(|err| SyncError::Protocol(format!("invalid raw_url: {err}")))?
            }
        } else {
            let full = self.full_path(&rel)?;
            let mut url = self.endpoint("/d")?;
            {
                let mut segments = url
                    .path_segments_mut()
                    .map_err(|_| SyncError::Config("invalid base URL".to_string()))?;
                for segment in full.trim_matches('/').split('/').filter(|s| !s.is_empty()) {
                    segments.push(segment);
                }
            }
            if let Some(sign) = sign.filter(|sign| !sign.is_empty()) {
                url.query_pairs_mut().append_pair("sign", &sign);
            }
            url
        };
        let mut request = self.client.request(Method::GET, url.clone());
        if url.host_str() == self.base_url.host_str() {
            request = request.header(AUTHORIZATION, self.auth());
        }
        let mut response = request.send().await.map_err(map_reqwest)?;
        let status = response.status();
        if !status.is_success() {
            return Err(map_message_error(&status.to_string(), status));
        }
        let expected_len = response
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let mut file = tokio::fs::File::create(dest).await?;
        let mut written = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(map_reqwest)? {
            file.write_all(&chunk).await?;
            written += chunk.len() as u64;
        }
        file.sync_all().await?;
        if let Some(expected) = expected_len {
            if expected != written {
                return Err(SyncError::Retryable(format!(
                    "download length mismatch: expected {expected}, got {written}"
                )));
            }
        }
        Ok(())
    }

    async fn upload(&self, path: &str, src: &Path, size: u64) -> SyncResult<RemoteEntry> {
        let rel = path.trim_matches('/').to_string();
        if rel.is_empty() {
            return Err(SyncError::InvalidPath("empty upload path".to_string()));
        }
        let full = self.full_path(&rel)?;
        let encoded = utf8_percent_encode(&full, NON_ALPHANUMERIC).to_string();
        let url = self.endpoint("/api/fs/put")?;
        let file = tokio::fs::File::open(src).await?;
        let response = self
            .client
            .put(url)
            .header(AUTHORIZATION, self.auth())
            .header("File-Path", encoded)
            .header(CONTENT_LENGTH, size)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(reqwest::Body::wrap_stream(ReaderStream::new(file)))
            .send()
            .await
            .map_err(map_reqwest)?;
        let status = response.status();
        let text = response.text().await.map_err(map_reqwest)?;
        if let Ok(envelope) = serde_json::from_str::<ApiEnvelope>(&text) {
            if status.is_success() && (envelope.code == 200 || envelope.code == 0) {
                if let Ok(Some(entry)) = self.stat(&rel).await {
                    return Ok(entry);
                }
                return Ok(RemoteEntry {
                    path: rel,
                    kind: EntryKind::File,
                    size,
                    mtime_ms: Some(now_ms()),
                    etag: None,
                    hash: None,
                });
            }
            let message = if envelope.message.is_empty() {
                format!("OpenList error code {}", envelope.code)
            } else {
                envelope.message
            };
            return Err(map_message_error(&message, status));
        }
        if status.is_success() {
            return Ok(RemoteEntry {
                path: rel,
                kind: EntryKind::File,
                size,
                mtime_ms: Some(now_ms()),
                etag: None,
                hash: None,
            });
        }
        Err(map_message_error(&text, status))
    }

    async fn mkdir(&self, path: &str) -> SyncResult<()> {
        let rel = path.trim_matches('/').to_string();
        let full = self.full_path(&rel)?;
        if full == "/" {
            return Ok(());
        }
        match self
            .post_api("/api/fs/mkdir", json!({ "path": full }))
            .await
        {
            Ok(_) => Ok(()),
            Err(SyncError::Protocol(message))
                if message.to_lowercase().contains("exist") || message.contains("已存在") =>
            {
                Ok(())
            }
            Err(SyncError::NotFound(_)) if !rel.is_empty() => {
                if let Some((parent, _)) = rel.rsplit_once('/') {
                    self.mkdir(parent).await?;
                }
                match self
                    .post_api("/api/fs/mkdir", json!({ "path": full }))
                    .await
                {
                    Ok(_) => Ok(()),
                    Err(SyncError::Protocol(message))
                        if message.to_lowercase().contains("exist")
                            || message.contains("已存在") =>
                    {
                        Ok(())
                    }
                    Err(err) => Err(err),
                }
            }
            Err(err) => Err(err),
        }
    }

    async fn delete(&self, path: &str, _is_dir: bool) -> SyncResult<()> {
        let rel = path.trim_matches('/');
        if rel.is_empty() {
            return Err(SyncError::InvalidPath(
                "refusing to delete OpenList root".to_string(),
            ));
        }
        let (parent_rel, name) = match rel.rsplit_once('/') {
            Some((parent, name)) => (parent.to_string(), name.to_string()),
            None => (String::new(), rel.to_string()),
        };
        let dir = self.full_path(&parent_rel)?;
        match self
            .post_api("/api/fs/remove", json!({ "dir": dir, "names": [name] }))
            .await
        {
            Ok(_) | Err(SyncError::NotFound(_)) => Ok(()),
            Err(err) => Err(err),
        }
    }

    async fn r#move(&self, from: &str, to: &str, overwrite: bool) -> SyncResult<()> {
        let from_rel = from.trim_matches('/').to_string();
        let to_rel = to.trim_matches('/').to_string();
        if from_rel == to_rel {
            return Ok(());
        }
        if let Some(existing) = self.stat(&to_rel).await? {
            if !overwrite {
                return Err(SyncError::Conflict(format!(
                    "OpenList destination exists: {to_rel}"
                )));
            }
            self.delete(&to_rel, existing.kind == EntryKind::Dir)
                .await?;
        }
        let (from_parent, from_name) = split_rel(&from_rel);
        let (to_parent, to_name) = split_rel(&to_rel);
        if from_parent == to_parent {
            self.post_api(
                "/api/fs/rename",
                json!({ "path": self.full_path(&from_rel)?, "name": to_name }),
            )
            .await?;
            return Ok(());
        }
        let src_dir = self.full_path(&from_parent)?;
        let dst_dir = self.full_path(&to_parent)?;
        self.post_api(
            "/api/fs/move",
            json!({ "src_dir": src_dir, "dst_dir": dst_dir, "names": [from_name] }),
        )
        .await?;
        if from_name != to_name {
            let moved_full = if to_parent.is_empty() {
                format!("/{from_name}")
            } else {
                format!("{dst_dir}/{from_name}")
            };
            self.post_api(
                "/api/fs/rename",
                json!({ "path": moved_full, "name": to_name }),
            )
            .await?;
        }
        Ok(())
    }

    async fn ping(&self) -> SyncResult<()> {
        let full = self.full_path("")?;
        let result = self
            .post_api(
                "/api/fs/list",
                json!({ "path": full, "password": "", "page": 1, "per_page": 1, "refresh": false }),
            )
            .await;
        match result {
            Ok(_) | Err(SyncError::NotFound(_)) => Ok(()),
            Err(err) => Err(err),
        }
    }
}

fn split_rel(rel: &str) -> (String, String) {
    match rel.rsplit_once('/') {
        Some((parent, name)) => (parent.to_string(), name.to_string()),
        None => (String::new(), rel.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modified_timestamps() {
        assert_eq!(
            parse_modified_ms(Some("2026-12-22T10:00:00Z")),
            Some(1_797_933_600_000)
        );
        assert_eq!(
            parse_modified_ms(Some("2026-12-22 10:00:00")),
            Some(1_797_933_600_000)
        );
        assert_eq!(parse_modified_ms(None), None);
    }

    #[test]
    fn extracts_md5_hashinfo() {
        assert_eq!(
            extract_md5(r#"{"md5":"d41d8cd98f00b204e9800998ecf8427e"}"#),
            Some("d41d8cd98f00b204e9800998ecf8427e".to_string())
        );
        assert_eq!(
            extract_md5("D41D8CD98F00B204E9800998ECF8427E"),
            Some("d41d8cd98f00b204e9800998ecf8427e".to_string())
        );
        assert_eq!(extract_md5("sha1:abc"), None);
    }

    #[test]
    fn builds_full_paths_and_rejects_traversal() {
        let backend = OpenListBackend::new(
            "t",
            "ol",
            OpenListConfig {
                base_url: "http://127.0.0.1:5244".into(),
                token: "tok".into(),
                root: "/filebox/backup".into(),
                allow_insecure_http: false,
            },
        )
        .unwrap();
        assert_eq!(backend.full_path("").unwrap(), "/filebox/backup");
        assert_eq!(backend.full_path("a/b").unwrap(), "/filebox/backup/a/b");
        assert!(backend.full_path("../x").is_err());
        assert_eq!(
            backend.endpoint("/api/fs/list").unwrap().as_str(),
            "http://127.0.0.1:5244/api/fs/list"
        );
        assert!(OpenListBackend::new(
            "t",
            "ol",
            OpenListConfig {
                base_url: "http://remote.example.com".into(),
                token: "tok".into(),
                root: String::new(),
                allow_insecure_http: false,
            }
        )
        .is_err());
    }
}
