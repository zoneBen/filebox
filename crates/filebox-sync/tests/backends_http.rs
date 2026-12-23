use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Router;
use filebox_sync::{RemoteBackend, SyncError, WebDavBackend, WebDavConfig};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use tempfile::TempDir;
use tokio::sync::oneshot;

const PATH_ENCODE: &AsciiSet = &CONTROLS.add(b' ').add(b'%').add(b'#').add(b'?');

fn encode_path(path: &str) -> String {
    path.split('/')
        .map(|segment| utf8_percent_encode(segment, PATH_ENCODE).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

fn decode_path(path: &str) -> String {
    percent_decode_str(path).decode_utf8_lossy().into_owned()
}

async fn serve(router: Router) -> (SocketAddr, oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });
    (addr, tx, task)
}

// ---------------- WebDAV mock ----------------

#[derive(Default)]
struct DavState {
    dirs: BTreeSet<String>,
    files: BTreeMap<String, Vec<u8>>,
}

struct MockDav {
    state: Mutex<DavState>,
    reject_move: AtomicBool,
    reject_delete: AtomicBool,
}

impl MockDav {
    fn new() -> Self {
        Self {
            state: Mutex::new(DavState::default()),
            reject_move: AtomicBool::new(false),
            reject_delete: AtomicBool::new(false),
        }
    }
}

fn dav_auth_ok(headers: &HeaderMap) -> bool {
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .map(|value| value == "Basic dXNlcjpwYXNz") // user:pass
        .unwrap_or(false)
}

fn dav_entry_xml(path: &str, is_dir: bool, size: usize) -> String {
    let href = if is_dir {
        format!("/dav/{}/", encode_path(path))
    } else {
        format!("/dav/{}", encode_path(path))
    };
    if is_dir {
        format!(
            "<D:response><D:href>{href}</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
        )
    } else {
        format!(
            "<D:response><D:href>{href}</D:href><D:propstat><D:prop><D:resourcetype/><D:getcontentlength>{size}</D:getcontentlength><D:getlastmodified>Tue, 22 Dec 2026 10:00:00 GMT</D:getlastmodified><D:getetag>\"e-{size}-{path}\"</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
        )
    }
}

async fn dav_handler(
    State(mock): State<Arc<MockDav>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !dav_auth_ok(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if method.as_str() == "MOVE" && mock.reject_move.load(Ordering::SeqCst) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    if method == Method::DELETE && mock.reject_delete.load(Ordering::SeqCst) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let decoded = decode_path(uri.path());
    let Some(rest) = decoded.strip_prefix("/dav") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let key = rest.trim_matches('/').to_string();
    match method.as_str() {
        "PROPFIND" => {
            let depth = headers
                .get("depth")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("1");
            let state = mock.state.lock().unwrap();
            if let Some(bytes) = state.files.get(&key) {
                let xml = format!(
                    "<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\">{}</D:multistatus>",
                    dav_entry_xml(&key, false, bytes.len())
                );
                return (
                    StatusCode::MULTI_STATUS,
                    [(axum::http::header::CONTENT_TYPE, "application/xml")],
                    xml,
                )
                    .into_response();
            }
            if !state.dirs.contains(&key) {
                return StatusCode::NOT_FOUND.into_response();
            }
            let mut xml = String::from("<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\">");
            xml.push_str(&dav_entry_xml(&key, true, 0));
            if depth == "1" {
                let prefix = format!("{key}/");
                for dir in &state.dirs {
                    if dir == &key || !dir.starts_with(&prefix) {
                        continue;
                    }
                    let child = &dir[prefix.len()..];
                    if !child.contains('/') {
                        xml.push_str(&dav_entry_xml(dir, true, 0));
                    }
                }
                for (file, bytes) in &state.files {
                    if !file.starts_with(&prefix) {
                        continue;
                    }
                    let child = &file[prefix.len()..];
                    if !child.contains('/') {
                        xml.push_str(&dav_entry_xml(file, false, bytes.len()));
                    }
                }
            }
            xml.push_str("</D:multistatus>");
            (
                StatusCode::MULTI_STATUS,
                [(axum::http::header::CONTENT_TYPE, "application/xml")],
                xml,
            )
                .into_response()
        }
        "GET" => {
            let state = mock.state.lock().unwrap();
            match state.files.get(&key) {
                Some(bytes) => (
                    StatusCode::OK,
                    [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
                    bytes.clone(),
                )
                    .into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
        "PUT" => {
            mock.state
                .lock()
                .unwrap()
                .files
                .insert(key.clone(), body.to_vec());
            let mut response = StatusCode::CREATED.into_response();
            response.headers_mut().insert(
                "etag",
                format!("\"e-{}-{key}\"", body.len()).parse().unwrap(),
            );
            response
        }
        "MKCOL" => {
            let mut state = mock.state.lock().unwrap();
            if state.dirs.contains(&key) || state.files.contains_key(&key) {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            let parent_ok = match key.rsplit_once('/') {
                Some((parent, _)) => state.dirs.contains(parent),
                None => true,
            };
            if !parent_ok {
                return StatusCode::CONFLICT.into_response();
            }
            state.dirs.insert(key);
            StatusCode::CREATED.into_response()
        }
        "DELETE" => {
            let mut state = mock.state.lock().unwrap();
            let prefix = format!("{key}/");
            let file_removed = state.files.remove(&key).is_some();
            let dir_removed = state.dirs.remove(&key);
            state.files.retain(|path, _| !path.starts_with(&prefix));
            state.dirs.retain(|path| !path.starts_with(&prefix));
            if file_removed || dir_removed {
                StatusCode::NO_CONTENT.into_response()
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        }
        "MOVE" => {
            let destination = headers
                .get("destination")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("");
            let dest_url = url::Url::parse(destination).ok();
            let dest_decoded = dest_url
                .as_ref()
                .map(|url| decode_path(url.path()))
                .unwrap_or_default();
            let Some(dest_rest) = dest_decoded.strip_prefix("/dav") else {
                return StatusCode::BAD_GATEWAY.into_response();
            };
            let dest = dest_rest.trim_matches('/').to_string();
            let overwrite = headers
                .get("overwrite")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("T");
            let mut state = mock.state.lock().unwrap();
            if state.files.contains_key(&dest) || state.dirs.contains(&dest) {
                if overwrite.eq_ignore_ascii_case("F") {
                    return StatusCode::PRECONDITION_FAILED.into_response();
                }
                let prefix = format!("{dest}/");
                state.files.remove(&dest);
                state.dirs.remove(&dest);
                state.files.retain(|path, _| !path.starts_with(&prefix));
                state.dirs.retain(|path| !path.starts_with(&prefix));
            }
            let parent_ok = match dest.rsplit_once('/') {
                Some((parent, _)) => state.dirs.contains(parent),
                None => true,
            };
            if !parent_ok {
                return StatusCode::CONFLICT.into_response();
            }
            if let Some(bytes) = state.files.remove(&key) {
                state.files.insert(dest, bytes);
                return StatusCode::CREATED.into_response();
            }
            if state.dirs.remove(&key) {
                let prefix = format!("{key}/");
                let moved_files: Vec<(String, Vec<u8>)> = state
                    .files
                    .iter()
                    .filter(|(path, _)| path.starts_with(&prefix))
                    .map(|(path, bytes)| {
                        (format!("{dest}/{}", &path[prefix.len()..]), bytes.clone())
                    })
                    .collect();
                let moved_dirs: Vec<String> = state
                    .dirs
                    .iter()
                    .filter(|path| path.starts_with(&prefix))
                    .map(|path| format!("{dest}/{}", &path[prefix.len()..]))
                    .collect();
                state.files.retain(|path, _| !path.starts_with(&prefix));
                state.dirs.retain(|path| !path.starts_with(&prefix));
                state.dirs.insert(dest);
                for (path, bytes) in moved_files {
                    state.files.insert(path, bytes);
                }
                for path in moved_dirs {
                    state.dirs.insert(path);
                }
                return StatusCode::CREATED.into_response();
            }
            StatusCode::NOT_FOUND.into_response()
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

fn dav_router(mock: Arc<MockDav>) -> Router {
    Router::new().fallback(dav_handler).with_state(mock)
}

#[tokio::test]
async fn webdav_backend_crud_roundtrip_and_auth() {
    let mock = Arc::new(MockDav::new());
    let (addr, shutdown, task) = serve(dav_router(mock.clone())).await;
    let config = WebDavConfig {
        base_url: format!("http://{addr}/dav"),
        root: "/filebox/backup".into(),
        username: Some("user".into()),
        password: Some("pass".into()),
        allow_insecure_http: false,
    };
    let backend = WebDavBackend::new("t1", "NAS", config.clone()).unwrap();
    assert!(backend.ping().await.is_ok());
    assert!(matches!(
        backend.list_all("").await,
        Err(SyncError::NotFound(_))
    ));
    backend.mkdir("").await.unwrap();
    assert!(mock.state.lock().unwrap().dirs.contains("filebox/backup"));
    assert!(backend.list_all("").await.unwrap().is_empty());

    backend.mkdir("dir").await.unwrap();
    let tmp: TempDir = tempfile::tempdir().unwrap();
    let src = tmp.path().join("a b.txt");
    std::fs::write(&src, b"hello webdav").unwrap();
    let entry = backend.upload("dir/a b.txt", &src, 12).await.unwrap();
    assert_eq!(entry.path, "dir/a b.txt");
    assert_eq!(entry.size, 12);
    assert!(entry.etag.is_some());
    // Upload targets the final name directly and leaves no temp part behind.
    {
        let state = mock.state.lock().unwrap();
        assert!(!state.files.keys().any(|k| k.ends_with(".filebox-part")));
        assert!(state.files.contains_key("filebox/backup/dir/a b.txt"));
    }

    let list = backend.list_all("").await.unwrap();
    let paths: Vec<&str> = list.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, vec!["dir", "dir/a b.txt"]);
    let stat = backend.stat("dir/a b.txt").await.unwrap().unwrap();
    assert_eq!(stat.size, 12);
    let dest = tmp.path().join("downloaded.bin");
    backend.download("dir/a b.txt", &dest).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello webdav");

    backend
        .r#move("dir/a b.txt", "dir/moved.txt", true)
        .await
        .unwrap();
    assert!(backend.stat("dir/a b.txt").await.unwrap().is_none());
    assert!(backend.stat("dir/moved.txt").await.unwrap().is_some());
    backend.delete("dir/moved.txt", false).await.unwrap();
    backend.delete("dir", true).await.unwrap();
    assert!(backend.stat("dir").await.unwrap().is_none());

    let mut bad_config = config;
    bad_config.password = Some("wrong".into());
    let bad = WebDavBackend::new("t1", "NAS", bad_config).unwrap();
    assert!(matches!(bad.ping().await, Err(SyncError::Auth(_))));
    let _ = shutdown.send(());
    let _ = task.await;
}

#[tokio::test]
async fn webdav_upload_succeeds_when_move_and_delete_are_broken() {
    // Some WebDAV gateways (e.g. cloud-drive mounts) accept PUT but return
    // 502 for MOVE/DELETE. Upload must still succeed and leave no temp files.
    let mock = Arc::new(MockDav::new());
    mock.reject_move.store(true, Ordering::SeqCst);
    mock.reject_delete.store(true, Ordering::SeqCst);
    let (addr, shutdown, task) = serve(dav_router(mock.clone())).await;
    let config = WebDavConfig {
        base_url: format!("http://{addr}/dav"),
        root: "/filebox/backup".into(),
        username: Some("user".into()),
        password: Some("pass".into()),
        allow_insecure_http: false,
    };
    let backend = WebDavBackend::new("t1", "NAS", config).unwrap();
    backend.mkdir("").await.unwrap();
    backend.mkdir("dir").await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("photo.bin");
    std::fs::write(&src, b"ciphertext-bytes").unwrap();
    let entry = backend.upload("dir/photo.bin", &src, 16).await.unwrap();
    assert_eq!(entry.path, "dir/photo.bin");
    assert_eq!(entry.size, 16);
    {
        let state = mock.state.lock().unwrap();
        assert!(state.files.contains_key("filebox/backup/dir/photo.bin"));
        assert!(!state.files.keys().any(|k| k.ends_with(".filebox-part")));
    }
    let _ = shutdown.send(());
    let _ = task.await;
}
