mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Router;
use common::DaemonFixture;
use filebox_ipc::methods::*;
use serde_json::json;

#[derive(Default)]
struct DavState {
    dirs: BTreeSet<String>,
    files: BTreeMap<String, Vec<u8>>,
}

struct MockDav {
    state: Mutex<DavState>,
}

fn dav_entry_xml(path: &str, is_dir: bool, size: usize) -> String {
    let href = if is_dir {
        format!("/dav/{path}/")
    } else {
        format!("/dav/{path}")
    };
    if is_dir {
        format!("<D:response><D:href>{href}</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>")
    } else {
        format!("<D:response><D:href>{href}</D:href><D:propstat><D:prop><D:resourcetype/><D:getcontentlength>{size}</D:getcontentlength><D:getlastmodified>Tue, 22 Dec 2026 10:00:00 GMT</D:getlastmodified><D:getetag>\"e-{size}-{path}\"</D:getetag></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>")
    }
}

fn dav_path(uri: &Uri) -> String {
    uri.path()
        .strip_prefix("/dav")
        .unwrap_or("")
        .trim_matches('/')
        .to_string()
}

async fn dav_handler(
    State(mock): State<Arc<MockDav>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        != Some("Basic dXNlcjpwYXNz")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let key = dav_path(&uri);
    match method.as_str() {
        "PROPFIND" => {
            let state = mock.state.lock().unwrap();
            if let Some(bytes) = state.files.get(&key) {
                let xml = format!(
                    "<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\">{}</D:multistatus>",
                    dav_entry_xml(&key, false, bytes.len())
                );
                return (StatusCode::MULTI_STATUS, xml).into_response();
            }
            if !state.dirs.contains(&key) {
                return StatusCode::NOT_FOUND.into_response();
            }
            let mut xml = String::from("<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\">");
            xml.push_str(&dav_entry_xml(&key, true, 0));
            let depth = headers
                .get("depth")
                .and_then(|value| value.to_str().ok())
                .unwrap_or("1");
            if depth == "1" {
                let prefix = if key.is_empty() {
                    String::new()
                } else {
                    format!("{key}/")
                };
                for dir in &state.dirs {
                    if let Some(child) = dir.strip_prefix(&prefix) {
                        if dir != &key && !child.is_empty() && !child.contains('/') {
                            xml.push_str(&dav_entry_xml(dir, true, 0));
                        }
                    }
                }
                for (file, bytes) in &state.files {
                    if let Some(child) = file.strip_prefix(&prefix) {
                        if !child.is_empty() && !child.contains('/') {
                            xml.push_str(&dav_entry_xml(file, false, bytes.len()));
                        }
                    }
                }
            }
            xml.push_str("</D:multistatus>");
            (StatusCode::MULTI_STATUS, xml).into_response()
        }
        "GET" => match mock.state.lock().unwrap().files.get(&key) {
            Some(bytes) => bytes.clone().into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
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
            let removed_file = state.files.remove(&key).is_some();
            let removed_dir = state.dirs.remove(&key);
            state.files.retain(|path, _| !path.starts_with(&prefix));
            state.dirs.retain(|path| !path.starts_with(&prefix));
            if removed_file || removed_dir {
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
            let Some(dest) = destination
                .split_once("/dav/")
                .map(|(_, rest)| rest.trim_matches('/').to_string())
            else {
                return StatusCode::BAD_GATEWAY.into_response();
            };
            let mut state = mock.state.lock().unwrap();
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
                let files: Vec<(String, Vec<u8>)> = state
                    .files
                    .iter()
                    .filter(|(path, _)| path.starts_with(&prefix))
                    .map(|(path, bytes)| {
                        (format!("{dest}/{}", &path[prefix.len()..]), bytes.clone())
                    })
                    .collect();
                state.files.retain(|path, _| !path.starts_with(&prefix));
                state.dirs.retain(|path| !path.starts_with(&prefix));
                state.dirs.insert(dest.clone());
                state.dirs.retain(|path| path != &key);
                for (path, bytes) in files {
                    state.files.insert(path, bytes);
                }
                return StatusCode::CREATED.into_response();
            }
            StatusCode::NOT_FOUND.into_response()
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

async fn wait_for_result(
    client: &mut filebox_ipc::IpcClient,
    target_id: &str,
    previous_finish: Option<&str>,
) -> SyncStatusInfo {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let status: SyncStatusInfo = client
            .call_with_params(SYNC_STATUS, &json!({ "target_id": target_id }))
            .await
            .unwrap();
        if let Some(result) = &status.result {
            if previous_finish
                .map(|prev| prev != result.finished_at)
                .unwrap_or(true)
                && !status.running
            {
                return status;
            }
        }
        if let Some(error) = &status.error {
            if !status.running {
                panic!("sync failed: {error}");
            }
        }
        assert!(Instant::now() < deadline, "sync did not finish: {status:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_sync_target_lifecycle_with_webdav_mock() {
    let mock = Arc::new(MockDav {
        state: Mutex::new(DavState::default()),
    });
    let router = Router::new().fallback(dav_handler).with_state(mock.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let mut fixture = DaemonFixture::start().await;
    let storage = fixture.temp.path().join("vault-sync");
    let vault = fixture.create_vault("SyncVault", storage.clone()).await;
    std::fs::write(storage.join("local-a.bin"), b"local ciphertext a").unwrap();

    let added: SyncTargetInfo = fixture
        .client
        .call_with_params(
            SYNC_TARGET_ADD,
            &SyncTargetAddParams {
                vault_id: vault.id.clone(),
                account_id: None,
                name: "Test NAS".into(),
                backend: "webdav".into(),
                root: "/filebox/backup".into(),
                config: json!({
                    "url": format!("http://{addr}/dav"),
                    "username": "user"
                }),
                secrets: json!({"password": "pass"}),
                options: SyncTargetOptions::default(),
            },
        )
        .await
        .unwrap();
    assert_eq!(added.name, "Test NAS");
    assert!(added.has_secret);
    assert!(added.config.get("password").is_none());
    assert_eq!(added.status.state, SyncRunState::Idle);

    let listed: Vec<SyncTargetInfo> = fixture
        .client
        .call_with_params(SYNC_TARGETS_LIST, &json!({"vault_id": vault.id}))
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, added.id);

    let tested: SyncTargetTestResult = fixture
        .client
        .call_with_params(SYNC_TARGET_TEST, &json!({"target_id": added.id}))
        .await
        .unwrap();
    assert!(tested.ok, "ping failed: {:?}", tested.message);

    let started: SyncRunResult = fixture
        .client
        .call_with_params(SYNC_RUN, &json!({"target_id": added.id}))
        .await
        .unwrap();
    assert!(started.started);
    let status = wait_for_result(&mut fixture.client, &added.id, None).await;
    let first_result = status.result.clone().unwrap();
    assert_eq!(first_result.errors, 0);
    assert!(first_result.uploaded >= 2); // local-a.bin + .filebox-dir
    {
        let state = mock.state.lock().unwrap();
        assert_eq!(
            state
                .files
                .get("filebox/backup/local-a.bin")
                .map(Vec::as_slice),
            Some(b"local ciphertext a".as_slice())
        );
        assert!(!state
            .files
            .keys()
            .any(|path| path.contains(".filebox/vault.json")));
    }

    // Add a remote file and pull it down via a second sync round.
    mock.state.lock().unwrap().files.insert(
        "filebox/backup/remote-b.bin".into(),
        b"remote ciphertext b".to_vec(),
    );
    let _: SyncRunResult = fixture
        .client
        .call_with_params(SYNC_RUN, &json!({"target_id": added.id}))
        .await
        .unwrap();
    let status = wait_for_result(
        &mut fixture.client,
        &added.id,
        Some(&first_result.finished_at),
    )
    .await;
    let second_result = status.result.unwrap();
    assert_eq!(second_result.errors, 0);
    assert_eq!(second_result.downloaded, 1);
    assert_eq!(
        std::fs::read(storage.join("remote-b.bin")).unwrap(),
        b"remote ciphertext b"
    );

    // Pause / resume and conflict list.
    let _: serde_json::Value = fixture
        .client
        .call_with_params(SYNC_PAUSE, &json!({"target_id": added.id}))
        .await
        .unwrap();
    let paused: SyncStatusInfo = fixture
        .client
        .call_with_params(SYNC_STATUS, &json!({"target_id": added.id}))
        .await
        .unwrap();
    assert!(paused.paused);
    let _: serde_json::Value = fixture
        .client
        .call_with_params(SYNC_RESUME, &json!({"target_id": added.id}))
        .await
        .unwrap();
    let conflicts: Vec<ConflictRecordInfo> = fixture
        .client
        .call_with_params(SYNC_CONFLICTS_LIST, &json!({"target_id": added.id}))
        .await
        .unwrap();
    assert!(conflicts.is_empty());
    let db_path = fixture
        .home
        .join("data")
        .join("sync")
        .join(&vault.id)
        .join(format!("{}.db", added.id));
    assert!(db_path.is_file());

    let _: serde_json::Value = fixture
        .client
        .call_with_params(
            SYNC_TARGET_REMOVE,
            &SyncTargetRemoveParams {
                target_id: added.id.clone(),
                delete_state_db: true,
            },
        )
        .await
        .unwrap();
    assert!(!db_path.exists());
    let listed: Vec<SyncTargetInfo> = fixture
        .client
        .call_with_params(SYNC_TARGETS_LIST, &json!({"vault_id": vault.id}))
        .await
        .unwrap();
    assert!(listed.is_empty());

    let _ = fixture.shutdown().await;
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn daemon_sync_accounts_are_shared_and_removed_when_unused() {
    let mut fixture = DaemonFixture::start().await;
    let storage = fixture.temp.path().join("vault-accounts");
    let vault = fixture.create_vault("AccountsVault", storage).await;

    let account: SyncAccountInfo = fixture
        .client
        .call_with_params(
            SYNC_ACCOUNT_ADD,
            &SyncAccountAddParams {
                name: "Shared NAS".into(),
                backend: "webdav".into(),
                config: json!({"url": "http://127.0.0.1:1/dav", "username": "alice"}),
                secrets: json!({"password": "secret"}),
            },
        )
        .await
        .unwrap();
    assert_eq!(account.name, "Shared NAS");
    assert!(account.has_secret);
    assert_eq!(account.target_count, 0);
    assert!(account.config.get("password").is_none());

    let tested: SyncTargetTestResult = fixture
        .client
        .call_with_params(SYNC_ACCOUNT_TEST, &json!({"account_id": account.id}))
        .await
        .unwrap();
    // Connection to a non-existent host is expected to fail, but the RPC itself works.
    assert!(!tested.ok || tested.latency_ms > 0);

    let mut target_ids = Vec::new();
    for (index, name) in ["Target A", "Target B"].into_iter().enumerate() {
        let target: SyncTargetInfo = fixture
            .client
            .call_with_params(
                SYNC_TARGET_ADD,
                &SyncTargetAddParams {
                    vault_id: vault.id.clone(),
                    account_id: Some(account.id.clone()),
                    name: name.into(),
                    backend: String::new(),
                    root: format!("/backup-{index}"),
                    config: serde_json::Value::Null,
                    secrets: serde_json::Value::Null,
                    options: SyncTargetOptions::default(),
                },
            )
            .await
            .unwrap();
        assert_eq!(target.account_id, account.id);
        assert_eq!(target.account_name, "Shared NAS");
        target_ids.push(target.id);
    }

    let accounts: Vec<SyncAccountInfo> = fixture
        .client
        .call_with_params(SYNC_ACCOUNTS_LIST, &json!({}))
        .await
        .unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].target_count, 2);

    // An account in use cannot be removed.
    let err = fixture
        .client
        .call_with_params::<SyncAccountIdParams, serde_json::Value>(
            SYNC_ACCOUNT_REMOVE,
            &SyncAccountIdParams {
                account_id: account.id.clone(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        err.rpc().and_then(|rpc| rpc.kind()),
        Some("SYNC_ACCOUNT_IN_USE")
    );

    for target_id in target_ids {
        let _: serde_json::Value = fixture
            .client
            .call_with_params(
                SYNC_TARGET_REMOVE,
                &SyncTargetRemoveParams {
                    target_id,
                    delete_state_db: true,
                },
            )
            .await
            .unwrap();
    }
    let _: serde_json::Value = fixture
        .client
        .call_with_params(
            SYNC_ACCOUNT_REMOVE,
            &SyncAccountIdParams {
                account_id: account.id.clone(),
            },
        )
        .await
        .unwrap();
    let accounts: Vec<SyncAccountInfo> = fixture
        .client
        .call_with_params(SYNC_ACCOUNTS_LIST, &json!({}))
        .await
        .unwrap();
    assert!(accounts.is_empty());

    let _ = fixture.shutdown().await;
}
