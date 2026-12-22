use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use filebox_sync::{
    OpenListBackend, OpenListConfig, RemoteBackend, SyncError, WebDavBackend, WebDavConfig,
};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use serde_json::{json, Value};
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
}

impl MockDav {
    fn new() -> Self {
        Self {
            state: Mutex::new(DavState::default()),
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
    // Temp part must have been moved to the final name.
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

// ---------------- OpenList mock ----------------

#[derive(Default)]
struct OpenListMockState {
    dirs: BTreeSet<String>,
    files: BTreeMap<String, Vec<u8>>,
}

struct MockOpenList {
    token: String,
    state: Mutex<OpenListMockState>,
}

impl MockOpenList {
    fn new(token: &str) -> Self {
        Self {
            token: token.to_string(),
            state: Mutex::new(OpenListMockState::default()),
        }
    }
}

fn ol_ok(data: Value) -> Json<Value> {
    Json(json!({"code": 200, "message": "success", "data": data}))
}

fn ol_err(code: i32, message: &str) -> Json<Value> {
    Json(json!({"code": code, "message": message, "data": null}))
}

fn ol_auth_error(headers: &HeaderMap, mock: &MockOpenList) -> Option<Json<Value>> {
    let ok = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .map(|value| value == mock.token)
        .unwrap_or(false);
    if ok {
        None
    } else {
        Some(ol_err(401, "unauthorized token"))
    }
}

fn norm_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "/" {
        "/".to_string()
    } else {
        format!("/{}", trimmed.trim_matches('/'))
    }
}

fn join_path(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{name}")
    } else {
        format!("{}/{name}", dir.trim_end_matches('/'))
    }
}

fn ensure_dirs(state: &mut OpenListMockState, path: &str) {
    let mut current = String::new();
    for segment in path.trim_matches('/').split('/') {
        if segment.is_empty() {
            continue;
        }
        current.push('/');
        current.push_str(segment);
        state.dirs.insert(current.clone());
    }
}

async fn ol_list(
    State(mock): State<Arc<MockOpenList>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    if let Some(err) = ol_auth_error(&headers, &mock) {
        return err;
    }
    let path = norm_path(body["path"].as_str().unwrap_or("/"));
    let page = body["page"].as_u64().unwrap_or(1).max(1);
    let per_page = body["per_page"].as_u64().unwrap_or(100).max(1);
    let state = mock.state.lock().unwrap();
    if !state.dirs.contains(&path) {
        return ol_err(500, "object not found");
    }
    let prefix = if path == "/" {
        "/".to_string()
    } else {
        format!("{path}/")
    };
    let mut content = Vec::new();
    for dir in &state.dirs {
        if let Some(rel) = dir.strip_prefix(&prefix) {
            if !rel.is_empty() && !rel.contains('/') {
                content.push(json!({
                    "name": rel, "size": 0, "is_dir": true,
                    "modified": "2026-12-22T10:00:00Z", "sign": ""
                }));
            }
        }
    }
    for (file, bytes) in &state.files {
        if let Some(rel) = file.strip_prefix(&prefix) {
            if !rel.is_empty() && !rel.contains('/') {
                content.push(json!({
                    "name": rel, "size": bytes.len(), "is_dir": false,
                    "modified": "2026-12-22T10:00:00Z", "sign": "sig", "hashinfo": ""
                }));
            }
        }
    }
    content.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let total = content.len();
    let start = ((page - 1) * per_page) as usize;
    let page_items: Vec<Value> = content
        .into_iter()
        .skip(start)
        .take(per_page as usize)
        .collect();
    ol_ok(json!({"content": page_items, "total": total}))
}

async fn ol_get(
    State(mock): State<Arc<MockOpenList>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    if let Some(err) = ol_auth_error(&headers, &mock) {
        return err;
    }
    let path = norm_path(body["path"].as_str().unwrap_or("/"));
    let state = mock.state.lock().unwrap();
    if let Some(bytes) = state.files.get(&path) {
        return ol_ok(json!({
            "name": path.rsplit('/').next().unwrap_or(""),
            "size": bytes.len(),
            "is_dir": false,
            "modified": "2026-12-22T10:00:00Z",
            "raw_url": format!("/d{}", encode_path(&path)),
            "sign": "sig"
        }));
    }
    if state.dirs.contains(&path) {
        return ol_ok(
            json!({"name": path.rsplit('/').next().unwrap_or(""), "size": 0, "is_dir": true}),
        );
    }
    ol_err(500, "object not found")
}

async fn ol_mkdir(
    State(mock): State<Arc<MockOpenList>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    if let Some(err) = ol_auth_error(&headers, &mock) {
        return err;
    }
    let path = norm_path(body["path"].as_str().unwrap_or("/"));
    let mut state = mock.state.lock().unwrap();
    if state.dirs.contains(&path) {
        return ol_err(500, "object exists");
    }
    ensure_dirs(&mut state, &path);
    ol_ok(Value::Null)
}

async fn ol_remove(
    State(mock): State<Arc<MockOpenList>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    if let Some(err) = ol_auth_error(&headers, &mock) {
        return err;
    }
    let dir = norm_path(body["dir"].as_str().unwrap_or("/"));
    let names: Vec<String> = body["names"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut state = mock.state.lock().unwrap();
    for name in names {
        let target = join_path(&dir, &name);
        let prefix = format!("{target}/");
        state.files.remove(&target);
        state.dirs.remove(&target);
        state.files.retain(|path, _| !path.starts_with(&prefix));
        state.dirs.retain(|path| !path.starts_with(&prefix));
    }
    ol_ok(Value::Null)
}

async fn ol_rename(
    State(mock): State<Arc<MockOpenList>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    if let Some(err) = ol_auth_error(&headers, &mock) {
        return err;
    }
    let path = norm_path(body["path"].as_str().unwrap_or(""));
    let name = body["name"].as_str().unwrap_or("");
    let parent = path
        .rsplit_once('/')
        .map(|(p, _)| if p.is_empty() { "/" } else { p })
        .unwrap_or("/");
    let target = join_path(parent, name);
    let mut state = mock.state.lock().unwrap();
    let old_prefix = format!("{path}/");
    if let Some(bytes) = state.files.remove(&path) {
        state.files.insert(target, bytes);
        return ol_ok(Value::Null);
    }
    if state.dirs.remove(&path) {
        let new_prefix = format!("{target}/");
        let files: Vec<(String, Vec<u8>)> = state
            .files
            .iter()
            .filter(|(p, _)| p.starts_with(&old_prefix))
            .map(|(p, b)| (format!("{new_prefix}{}", &p[old_prefix.len()..]), b.clone()))
            .collect();
        let dirs: Vec<String> = state
            .dirs
            .iter()
            .filter(|p| p.starts_with(&old_prefix))
            .map(|p| format!("{new_prefix}{}", &p[old_prefix.len()..]))
            .collect();
        state.files.retain(|p, _| !p.starts_with(&old_prefix));
        state.dirs.retain(|p| !p.starts_with(&old_prefix));
        state.dirs.insert(target);
        for (p, b) in files {
            state.files.insert(p, b);
        }
        for dir in dirs {
            state.dirs.insert(dir);
        }
        return ol_ok(Value::Null);
    }
    ol_err(500, "object not found")
}

async fn ol_move(
    State(mock): State<Arc<MockOpenList>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    if let Some(err) = ol_auth_error(&headers, &mock) {
        return err;
    }
    let src_dir = norm_path(body["src_dir"].as_str().unwrap_or("/"));
    let dst_dir = norm_path(body["dst_dir"].as_str().unwrap_or("/"));
    let names: Vec<String> = body["names"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut state = mock.state.lock().unwrap();
    for name in names {
        let old = join_path(&src_dir, &name);
        let new = join_path(&dst_dir, &name);
        if let Some(bytes) = state.files.remove(&old) {
            state.files.insert(new, bytes);
            continue;
        }
        if state.dirs.remove(&old) {
            let old_prefix = format!("{old}/");
            let new_prefix = format!("{new}/");
            let files: Vec<(String, Vec<u8>)> = state
                .files
                .iter()
                .filter(|(p, _)| p.starts_with(&old_prefix))
                .map(|(p, b)| (format!("{new_prefix}{}", &p[old_prefix.len()..]), b.clone()))
                .collect();
            let dirs: Vec<String> = state
                .dirs
                .iter()
                .filter(|p| p.starts_with(&old_prefix))
                .map(|p| format!("{new_prefix}{}", &p[old_prefix.len()..]))
                .collect();
            state.files.retain(|p, _| !p.starts_with(&old_prefix));
            state.dirs.retain(|p| !p.starts_with(&old_prefix));
            state.dirs.insert(new);
            for (p, b) in files {
                state.files.insert(p, b);
            }
            for dir in dirs {
                state.dirs.insert(dir);
            }
        }
    }
    ol_ok(Value::Null)
}

async fn ol_put(
    State(mock): State<Arc<MockOpenList>>,
    headers: HeaderMap,
    body: Bytes,
) -> Json<Value> {
    if let Some(err) = ol_auth_error(&headers, &mock) {
        return err;
    }
    let encoded = headers
        .get("file-path")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let path = norm_path(&decode_path(encoded));
    let mut state = mock.state.lock().unwrap();
    if let Some((parent, _)) = path.rsplit_once('/') {
        let parent = if parent.is_empty() { "/" } else { parent };
        if parent != "/" && !state.dirs.contains(parent) {
            return ol_err(500, "parent directory not found");
        }
    }
    state.files.insert(path, body.to_vec());
    ol_ok(Value::Null)
}

async fn ol_download(State(mock): State<Arc<MockOpenList>>, uri: Uri) -> Response {
    let decoded = decode_path(uri.path());
    let Some(path) = decoded.strip_prefix("/d/") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let key = norm_path(path);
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

fn openlist_router(mock: Arc<MockOpenList>) -> Router {
    Router::new()
        .route("/api/fs/list", post(ol_list))
        .route("/api/fs/get", post(ol_get))
        .route("/api/fs/mkdir", post(ol_mkdir))
        .route("/api/fs/remove", post(ol_remove))
        .route("/api/fs/rename", post(ol_rename))
        .route("/api/fs/move", post(ol_move))
        .route("/api/fs/put", axum::routing::put(ol_put))
        .fallback(ol_download)
        .with_state(mock)
}

#[tokio::test]
async fn openlist_backend_crud_roundtrip_and_auth() {
    let mock = Arc::new(MockOpenList::new("secret-token"));
    let (addr, shutdown, task) = serve(openlist_router(mock.clone())).await;
    let config = OpenListConfig {
        base_url: format!("http://{addr}"),
        token: "secret-token".into(),
        root: "/filebox/backup".into(),
        allow_insecure_http: false,
    };
    let backend = OpenListBackend::new("t2", "OpenList", config.clone()).unwrap();
    assert!(backend.ping().await.is_ok());
    assert!(matches!(
        backend.list_all("").await,
        Err(SyncError::NotFound(_))
    ));
    backend.mkdir("").await.unwrap();
    assert!(mock.state.lock().unwrap().dirs.contains("/filebox/backup"));
    assert!(backend.list_all("").await.unwrap().is_empty());
    backend.mkdir("dir").await.unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("a.txt");
    std::fs::write(&src, b"hello openlist").unwrap();
    let entry = backend.upload("dir/a.txt", &src, 14).await.unwrap();
    assert_eq!(entry.path, "dir/a.txt");
    assert_eq!(entry.size, 14);
    assert!(mock
        .state
        .lock()
        .unwrap()
        .files
        .contains_key("/filebox/backup/dir/a.txt"));

    let list = backend.list_all("").await.unwrap();
    let paths: Vec<&str> = list.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, vec!["dir", "dir/a.txt"]);
    let stat = backend.stat("dir/a.txt").await.unwrap().unwrap();
    assert_eq!(stat.size, 14);
    let dest = tmp.path().join("down.bin");
    backend.download("dir/a.txt", &dest).await.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello openlist");

    backend
        .r#move("dir/a.txt", "dir/b.txt", true)
        .await
        .unwrap();
    assert!(backend.stat("dir/a.txt").await.unwrap().is_none());
    assert_eq!(backend.stat("dir/b.txt").await.unwrap().unwrap().size, 14);
    backend.delete("dir/b.txt", false).await.unwrap();
    backend.delete("dir", true).await.unwrap();
    assert!(backend.stat("dir").await.unwrap().is_none());

    let mut bad_config = config;
    bad_config.token = "wrong".into();
    let bad = OpenListBackend::new("t2", "OpenList", bad_config).unwrap();
    assert!(matches!(bad.ping().await, Err(SyncError::Auth(_))));
    let _ = shutdown.send(());
    let _ = task.await;
}
