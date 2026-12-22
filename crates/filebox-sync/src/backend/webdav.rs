//! Minimal WebDAV backend (PROPFIND/GET/PUT/MOVE/MKCOL/DELETE).

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use percent_encoding::percent_decode_str;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, ETAG};
use reqwest::{Client, Method, StatusCode};
use tokio::io::AsyncWriteExt as _;
use tokio_util::io::ReaderStream;
use url::Url;

use super::{Capabilities, EntryKind, RemoteBackend, RemoteEntry};
use crate::error::{SyncError, SyncResult};
use crate::transfer::remote_temp_path;

/// WebDAV connection settings.
#[derive(Debug, Clone)]
pub struct WebDavConfig {
    pub base_url: String,
    pub root: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub allow_insecure_http: bool,
}

/// WebDAV client storing no plaintext, only ciphertext file transport.
pub struct WebDavBackend {
    id: String,
    name: String,
    base_url: Url,
    root: String,
    username: Option<String>,
    password: Option<String>,
    client: Client,
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}

fn validate_http_url(base_url: &str, allow_insecure_http: bool) -> SyncResult<Url> {
    let url = Url::parse(base_url.trim())
        .map_err(|err| SyncError::Config(format!("invalid URL: {err}")))?;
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
        return Err(SyncError::Config("URL missing host".to_string()));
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

fn check_status(status: StatusCode) -> SyncResult<()> {
    if status.is_success() {
        return Ok(());
    }
    let text = status.to_string();
    match status.as_u16() {
        401 | 403 => Err(SyncError::Auth(text)),
        404 => Err(SyncError::NotFound(text)),
        408 | 409 | 412 | 423 | 425 | 429 | 500..=599 => Err(SyncError::Retryable(text)),
        _ => Err(SyncError::Protocol(format!(
            "unexpected HTTP status {status}"
        ))),
    }
}

fn local_name(raw: &str) -> &str {
    match raw.rsplit_once(':') {
        Some((_, local)) => local,
        None => raw,
    }
}

#[derive(Default)]
struct DavEntryBuilder {
    href: String,
    is_dir: bool,
    size: Option<u64>,
    mtime_ms: Option<i64>,
    etag: Option<String>,
}

fn parse_multistatus(xml: &str) -> SyncResult<Vec<(String, DavEntryBuilder)>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut entries = Vec::new();
    let mut current: Option<DavEntryBuilder> = None;
    let mut stack: Vec<String> = Vec::new();
    let mut buf = Vec::new();
    loop {
        match reader
            .read_event_into(&mut buf)
            .map_err(|err| SyncError::Protocol(format!("invalid WebDAV XML: {err}")))?
        {
            Event::Start(start) => handle_start(&start, &mut current, &mut stack),
            Event::Empty(start) => handle_empty(&start, &mut current),
            Event::End(end) => {
                let end_name = end.name();
                let name = local_name(end_name.as_ref()).to_string();
                if name == "response" {
                    if let Some(entry) = current.take() {
                        entries.push((entry.href.clone(), entry));
                    }
                }
                stack.pop();
            }
            Event::Text(text) => {
                if let Some(entry) = current.as_mut() {
                    let value = text.xml10_content();
                    let tag = stack.last().map(String::as_str).unwrap_or("");
                    match tag {
                        "href" => entry.href.push_str(value.trim()),
                        "getcontentlength" => {
                            entry.size = value.trim().parse::<u64>().ok();
                        }
                        "getlastmodified" => {
                            entry.mtime_ms = httpdate::parse_http_date(value.trim())
                                .ok()
                                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                                .map(|duration| duration.as_millis() as i64);
                        }
                        "getetag" => {
                            let trimmed = value.trim();
                            if !trimmed.is_empty() {
                                entry.etag = Some(trimmed.to_string());
                            }
                        }
                        _ => {}
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(entries)
}

fn handle_start(
    start: &BytesStart<'_>,
    current: &mut Option<DavEntryBuilder>,
    stack: &mut Vec<String>,
) {
    let start_name = start.name();
    let name = local_name(start_name.as_ref()).to_string();
    if name == "response" {
        *current = Some(DavEntryBuilder::default());
    } else if name == "collection" {
        if let Some(entry) = current.as_mut() {
            entry.is_dir = true;
        }
    }
    stack.push(name);
}

fn handle_empty(start: &BytesStart<'_>, current: &mut Option<DavEntryBuilder>) {
    let start_name = start.name();
    if local_name(start_name.as_ref()) == "collection" {
        if let Some(entry) = current.as_mut() {
            entry.is_dir = true;
        }
    }
}

impl WebDavBackend {
    /// Create a WebDAV backend from configuration.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        config: WebDavConfig,
    ) -> SyncResult<Self> {
        let base_url = validate_http_url(&config.base_url, config.allow_insecure_http)?;
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|err| SyncError::Config(format!("failed to build HTTP client: {err}")))?;
        Ok(Self {
            id: id.into(),
            name: name.into(),
            base_url,
            root: config.root.trim_matches('/').to_string(),
            username: config.username,
            password: config.password,
            client,
        })
    }

    fn request(&self, method: Method, mut url: Url) -> reqwest::RequestBuilder {
        url.set_fragment(None);
        let builder = self.client.request(method, url);
        if let Some(username) = &self.username {
            builder.basic_auth(username, Some(self.password.as_deref().unwrap_or("")))
        } else {
            builder
        }
    }

    fn validate_rel(rel_path: &str) -> SyncResult<String> {
        let trimmed = rel_path.trim_matches('/');
        if trimmed.is_empty() {
            return Ok(String::new());
        }
        for segment in trimmed.split('/') {
            if segment.is_empty() || segment == "." || segment == ".." {
                return Err(SyncError::InvalidPath(format!(
                    "invalid remote path: {rel_path}"
                )));
            }
        }
        Ok(trimmed.to_string())
    }

    fn url_for(&self, rel_path: &str) -> SyncResult<Url> {
        let rel = Self::validate_rel(rel_path)?;
        let mut url = self.base_url.clone();
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|_| SyncError::Config("base URL cannot be a base".to_string()))?;
            segments.pop_if_empty();
            for segment in self.root.split('/').filter(|s| !s.is_empty()) {
                segments.push(segment);
            }
            for segment in rel.split('/').filter(|s| !s.is_empty()) {
                segments.push(segment);
            }
        }
        Ok(url)
    }

    fn decoded_prefix(&self) -> String {
        let base_path = percent_decode_str(self.base_url.path())
            .decode_utf8_lossy()
            .trim_end_matches('/')
            .to_string();
        if self.root.is_empty() {
            format!("{base_path}/")
        } else {
            format!("{base_path}/{}/", self.root)
        }
    }

    fn href_to_relative(&self, href: &str) -> Option<String> {
        let href = href.trim();
        if href.is_empty() {
            return None;
        }
        let url = Url::parse(href)
            .or_else(|_| self.base_url.join(href))
            .ok()?;
        let decoded = percent_decode_str(url.path()).decode_utf8_lossy();
        let trimmed = decoded.trim_end_matches('/');
        let prefix = self.decoded_prefix();
        let prefix_trim = prefix.trim_end_matches('/');
        if trimmed == prefix_trim {
            return Some(String::new());
        }
        if let Some(rest) = decoded.strip_prefix(&prefix) {
            return Some(rest.trim_matches('/').to_string());
        }
        // Root base path "/" -> prefix "/" works; fallback when server returns
        // a href without the full base prefix.
        if prefix == "/" {
            return Some(decoded.trim_matches('/').to_string());
        }
        if decoded.starts_with('/') {
            let rel = decoded.trim_matches('/').to_string();
            if !rel.is_empty() {
                return Some(rel);
            }
        }
        None
    }

    async fn propfind(&self, rel_path: &str, depth: &str) -> SyncResult<Option<Vec<RemoteEntry>>> {
        let url = self.url_for(rel_path)?;
        let body = r#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/><d:getetag/></d:prop></d:propfind>"#;
        let response = self
            .request(
                Method::from_bytes(b"PROPFIND").map_err(|e| SyncError::Protocol(e.to_string()))?,
                url,
            )
            .header("depth", depth)
            .header(CONTENT_TYPE, "application/xml; charset=utf-8")
            .body(body)
            .send()
            .await
            .map_err(map_reqwest)?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(check_status(status).unwrap_err());
        }
        let text = response.text().await.map_err(map_reqwest)?;
        let parsed = parse_multistatus(&text)?;
        let mut out = Vec::new();
        for (href, builder) in parsed {
            let Some(rel) = self.href_to_relative(&href) else {
                continue;
            };
            if rel.is_empty() {
                continue;
            }
            let is_dir = builder.is_dir || href.trim_end().ends_with('/');
            let size = if is_dir { 0 } else { builder.size.unwrap_or(0) };
            out.push(RemoteEntry {
                path: rel,
                kind: if is_dir {
                    EntryKind::Dir
                } else {
                    EntryKind::File
                },
                size,
                mtime_ms: builder.mtime_ms,
                etag: builder.etag,
                hash: None,
            });
        }
        Ok(Some(out))
    }

    async fn put_file(&self, rel_path: &str, src: &Path, size: u64) -> SyncResult<Option<String>> {
        let url = self.url_for(rel_path)?;
        let file = tokio::fs::File::open(src).await?;
        let stream = ReaderStream::new(file);
        let response = self
            .request(Method::PUT, url)
            .header(CONTENT_LENGTH, size)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(reqwest::Body::wrap_stream(stream))
            .send()
            .await
            .map_err(map_reqwest)?;
        let status = response.status();
        if !status.is_success() {
            return Err(check_status(status).unwrap_err());
        }
        let etag = response
            .headers()
            .get(ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let _ = response.bytes().await;
        Ok(etag)
    }

    async fn mkcol_url(&self, url: Url) -> SyncResult<()> {
        let response = self
            .request(
                Method::from_bytes(b"MKCOL").map_err(|e| SyncError::Protocol(e.to_string()))?,
                url,
            )
            .send()
            .await
            .map_err(map_reqwest)?;
        let status = response.status();
        match status.as_u16() {
            200 | 201 | 204 | 301 | 302 | 405 => Ok(()),
            409 => Err(SyncError::NotFound("parent collection missing".to_string())),
            _ => Err(check_status(status).unwrap_err()),
        }
    }

    fn fallback_entry(rel_path: &str, size: u64, etag: Option<String>) -> RemoteEntry {
        let mtime_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as i64)
            .ok();
        RemoteEntry {
            path: rel_path.to_string(),
            kind: EntryKind::File,
            size,
            mtime_ms,
            etag,
            hash: None,
        }
    }
}

#[async_trait]
impl RemoteBackend for WebDavBackend {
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
            hash: false,
            conditional_requests: true,
        }
    }

    async fn list_all(&self, root: &str) -> SyncResult<Vec<RemoteEntry>> {
        let root = Self::validate_rel(root)?;
        let mut stack = vec![root];
        let mut entries = Vec::new();
        while let Some(dir) = stack.pop() {
            let Some(list) = self.propfind(&dir, "1").await? else {
                if dir.is_empty() {
                    return Err(SyncError::NotFound("remote root not found".to_string()));
                }
                continue;
            };
            for entry in list {
                if entry.path == dir {
                    // PROPFIND Depth: 1 includes the collection itself.
                    continue;
                }
                if entry.kind == EntryKind::Dir {
                    stack.push(entry.path.clone());
                }
                entries.push(entry);
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        entries.dedup_by(|a, b| a.path == b.path);
        Ok(entries)
    }

    async fn stat(&self, path: &str) -> SyncResult<Option<RemoteEntry>> {
        let rel = Self::validate_rel(path)?;
        let Some(list) = self.propfind(&rel, "0").await? else {
            return Ok(None);
        };
        Ok(list.into_iter().find(|entry| entry.path == rel))
    }

    async fn download(&self, path: &str, dest: &Path) -> SyncResult<()> {
        let url = self.url_for(path)?;
        let mut response = self
            .request(Method::GET, url)
            .send()
            .await
            .map_err(map_reqwest)?;
        let status = response.status();
        if !status.is_success() {
            return Err(check_status(status).unwrap_err());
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
        let rel = Self::validate_rel(path)?;
        if rel.is_empty() {
            return Err(SyncError::InvalidPath("empty upload path".to_string()));
        }
        let temp_rel = remote_temp_path(&rel);
        let etag = match self.put_file(&temp_rel, src, size).await {
            Ok(etag) => etag,
            Err(err) => return Err(err),
        };
        if self.capabilities().move_supported {
            let from = self.url_for(&temp_rel)?;
            let to = self.url_for(&rel)?;
            let response = self
                .request(
                    Method::from_bytes(b"MOVE").map_err(|e| SyncError::Protocol(e.to_string()))?,
                    from,
                )
                .header("destination", to.as_str())
                .header("overwrite", "T")
                .send()
                .await
                .map_err(map_reqwest)?;
            if !response.status().is_success() {
                let err = check_status(response.status()).unwrap_err();
                let _ = self.delete(&temp_rel, false).await;
                return Err(err);
            }
            let moved_etag = response
                .headers()
                .get(ETAG)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string)
                .or(etag);
            if let Some(entry) = self.stat(&rel).await? {
                return Ok(entry);
            }
            return Ok(Self::fallback_entry(&rel, size, moved_etag));
        }
        // Direct upload fallback with size verification.
        let direct_etag = self.put_file(&rel, src, size).await?;
        match self.stat(&rel).await {
            Ok(Some(entry)) if entry.size == size => Ok(entry),
            Ok(_) => {
                let _ = self.delete(&rel, false).await;
                Err(SyncError::Retryable(
                    "uploaded remote file size mismatch".to_string(),
                ))
            }
            Err(err) if err.is_retryable() => {
                let _ = self.delete(&rel, false).await;
                Err(err)
            }
            Err(_) => Ok(Self::fallback_entry(&rel, size, direct_etag)),
        }
    }

    async fn mkdir(&self, path: &str) -> SyncResult<()> {
        let rel = Self::validate_rel(path)?;
        let mut segments: Vec<&str> = self
            .root
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        segments.extend(rel.split('/').filter(|segment| !segment.is_empty()));
        if segments.is_empty() {
            return self.mkcol_url(self.base_url.clone()).await;
        }
        let mut url = self.base_url.clone();
        {
            let mut base_segments = url
                .path_segments_mut()
                .map_err(|_| SyncError::Config("base URL cannot be a base".to_string()))?;
            base_segments.pop_if_empty();
        }
        for segment in segments {
            {
                let mut path_segments = url
                    .path_segments_mut()
                    .map_err(|_| SyncError::Config("base URL cannot be a base".to_string()))?;
                path_segments.push(segment);
            }
            self.mkcol_url(url.clone()).await?;
        }
        Ok(())
    }

    async fn delete(&self, path: &str, is_dir: bool) -> SyncResult<()> {
        let rel = Self::validate_rel(path)?;
        if rel.is_empty() {
            return Err(SyncError::InvalidPath(
                "refusing to delete remote root".to_string(),
            ));
        }
        let url = self.url_for(&rel)?;
        let mut builder = self.request(Method::DELETE, url);
        if is_dir {
            builder = builder.header("depth", "infinity");
        }
        let response = builder.send().await.map_err(map_reqwest)?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(());
        }
        check_status(response.status())
    }

    async fn r#move(&self, from: &str, to: &str, overwrite: bool) -> SyncResult<()> {
        let from_url = self.url_for(from)?;
        let to_url = self.url_for(to)?;
        let response = self
            .request(
                Method::from_bytes(b"MOVE").map_err(|e| SyncError::Protocol(e.to_string()))?,
                from_url,
            )
            .header("destination", to_url.as_str())
            .header("overwrite", if overwrite { "T" } else { "F" })
            .send()
            .await
            .map_err(map_reqwest)?;
        check_status(response.status())
    }

    async fn ping(&self) -> SyncResult<()> {
        let url = self.url_for("")?;
        let response = self
            .request(
                Method::from_bytes(b"PROPFIND").map_err(|e| SyncError::Protocol(e.to_string()))?,
                url,
            )
            .header("depth", "0")
            .send()
            .await
            .map_err(map_reqwest)?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(());
        }
        check_status(status)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backend() -> WebDavBackend {
        WebDavBackend::new(
            "t1",
            "NAS",
            WebDavConfig {
                base_url: "http://127.0.0.1:8080/dav/".into(),
                root: "/filebox/backup".into(),
                username: Some("user".into()),
                password: Some("pass".into()),
                allow_insecure_http: false,
            },
        )
        .unwrap()
    }

    #[test]
    fn validates_urls_and_builds_encoded_urls() {
        assert!(WebDavBackend::new(
            "t",
            "n",
            WebDavConfig {
                base_url: "http://example.com/dav".into(),
                root: String::new(),
                username: None,
                password: None,
                allow_insecure_http: false,
            }
        )
        .is_err());
        let backend = backend();
        let url = backend.url_for("dir/a b.txt").unwrap();
        assert_eq!(url.path(), "/dav/filebox/backup/dir/a%20b.txt");
        assert!(backend.url_for("../escape").is_err());
        assert_eq!(backend.decoded_prefix(), "/dav/filebox/backup/");
        assert_eq!(
            backend
                .href_to_relative("http://127.0.0.1:8080/dav/filebox/backup/dir/a%20b.txt")
                .as_deref(),
            Some("dir/a b.txt")
        );
        assert_eq!(
            backend
                .href_to_relative("/dav/filebox/backup/dir/")
                .as_deref(),
            Some("dir")
        );
        assert_eq!(
            backend.href_to_relative("/dav/filebox/backup/").as_deref(),
            Some("")
        );
    }

    #[test]
    fn parses_multistatus_xml() {
        let xml = r#"<?xml version="1.0"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
    <D:href>/dav/filebox/backup/</D:href>
    <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
  </D:response>
  <D:response>
    <D:href>/dav/filebox/backup/dir/</D:href>
    <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
  </D:response>
  <D:response>
    <D:href>/dav/filebox/backup/dir/a%20b.bin</D:href>
    <D:propstat><D:prop>
      <D:resourcetype/>
      <D:getcontentlength>123</D:getcontentlength>
      <D:getlastmodified>Tue, 22 Dec 2026 10:00:00 GMT</D:getlastmodified>
      <D:getetag>"abc"</D:getetag>
    </D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat>
  </D:response>
</D:multistatus>"#;
        let entries = parse_multistatus(xml).unwrap();
        assert_eq!(entries.len(), 3);
        let backend = backend();
        let rels: Vec<String> = entries
            .iter()
            .filter_map(|(href, _)| backend.href_to_relative(href))
            .collect();
        assert_eq!(rels, vec!["", "dir", "dir/a b.bin"]);
        let file = &entries[2].1;
        assert!(!file.is_dir);
        assert_eq!(file.size, Some(123));
        assert_eq!(file.etag.as_deref(), Some("\"abc\""));
        assert_eq!(file.mtime_ms, Some(1_797_933_600_000));
        assert!(entries[1].1.is_dir);
    }
}
