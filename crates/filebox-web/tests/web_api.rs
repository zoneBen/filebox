use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use filebox_ipc::protocol::{RpcError, RpcNotification, RpcRequest, RpcResponse};
use filebox_web::{WebBackend, WebServer, WebServerConfig};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::{broadcast, watch};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

#[derive(Default)]
struct FakeBackend {
    calls: Mutex<Vec<RpcRequest>>,
    events: Mutex<Option<broadcast::Sender<RpcNotification>>>,
}

impl FakeBackend {
    fn new() -> Self {
        let (tx, _) = broadcast::channel(32);
        Self {
            calls: Mutex::new(Vec::new()),
            events: Mutex::new(Some(tx)),
        }
    }

    fn sender(&self) -> broadcast::Sender<RpcNotification> {
        self.events
            .lock()
            .unwrap()
            .as_ref()
            .expect("sender")
            .clone()
    }
}

impl WebBackend for FakeBackend {
    fn dispatch(&self, request: &RpcRequest) -> RpcResponse {
        self.calls.lock().unwrap().push(request.clone());
        let result = match request.method.as_str() {
            "system.ping" => Ok(json!({"version": "0.1.0", "pid": 42, "uptime_secs": 1})),
            "vault.list" => Ok(json!([])),
            "vault.usage" => Ok(json!({
                "vault_id": "v1",
                "storage_path": "/tmp/work",
                "total_bytes": 4096,
                "file_count": 2
            })),
            "vault.create" => Ok(json!({
                "id": "v1",
                "name": "Work",
                "storage_path": "/tmp/work",
                "created_at": "2026-12-22T00:00:00Z",
                "locked": false,
                "mounts": []
            })),
            "system.app_info" => Ok(json!({
                "version": "0.1.0", "os": "linux", "home": "/tmp/filebox",
                "config_dir": "/tmp/filebox/config", "logs_dir": "/tmp/filebox/logs",
                "run_dir": "/tmp/filebox/run", "data_dir": "/tmp/filebox/data",
                "socket": "/tmp/filebox/run/fileboxd.sock"
            })),
            "key.export" => Err(RpcError::with_kind(
                -32001,
                "invalid password",
                "INVALID_PASSWORD",
            )),
            _ => Err(RpcError::with_kind(
                -32601,
                "unknown method",
                "METHOD_NOT_FOUND",
            )),
        };
        match result {
            Ok(value) => RpcResponse::ok(request.id, value),
            Err(error) => RpcResponse::err(request.id, error),
        }
    }

    fn subscribe_events(&self) -> broadcast::Receiver<RpcNotification> {
        self.sender().subscribe()
    }
}

struct Running {
    addr: SocketAddr,
    token: String,
    shutdown: watch::Sender<bool>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
    _tmp: tempfile::TempDir,
    backend: Arc<FakeBackend>,
}

impl Running {
    fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    async fn stop(self) {
        let _ = self.shutdown.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(5), self.task).await;
    }
}

async fn start() -> Running {
    let tmp = tempfile::tempdir().unwrap();
    let backend = Arc::new(FakeBackend::new());
    let config = WebServerConfig {
        bind: "127.0.0.1".to_string(),
        port: 0,
        token_file: tmp.path().join("config/web.token"),
        data_dir: tmp.path().join("data"),
    };
    let server = WebServer::bind(config, backend.clone()).await.unwrap();
    let addr = server.local_addr();
    let token = server.token().to_string();
    let (shutdown, rx) = watch::channel(false);
    let task = tokio::spawn(server.run(rx));
    Running {
        addr,
        token,
        shutdown,
        task,
        _tmp: tmp,
        backend,
    }
}

#[tokio::test]
async fn static_frontend_is_served_with_security_headers() {
    let running = start().await;
    let client = reqwest::Client::new();
    let response = client
        .get(format!("{}/", running.base()))
        .send()
        .await
        .unwrap();
    let headers = response.headers().clone();
    assert!(headers
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("default-src 'self'"));
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(headers.get("x-frame-options").unwrap(), "DENY");
    assert_eq!(headers.get("referrer-policy").unwrap(), "no-referrer");
    assert_eq!(
        headers.get("permissions-policy").unwrap(),
        "camera=(), microphone=(), geolocation=()"
    );
    let dist_exists = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web/dist/index.html")
        .is_file();
    if dist_exists {
        assert_eq!(response.status(), 200);
        let body = response.text().await.unwrap();
        assert!(body.contains("<div id=\"root\">"));
        // SPA fallback for client-side routes.
        let fallback = client
            .get(format!("{}/vault/abc", running.base()))
            .send()
            .await
            .unwrap();
        assert_eq!(fallback.status(), 200);
        assert!(fallback.text().await.unwrap().contains("<div id=\"root\">"));
        let missing_asset = client
            .get(format!("{}/assets/missing.js", running.base()))
            .send()
            .await
            .unwrap();
        assert_eq!(missing_asset.status(), 404);
    } else {
        assert_eq!(response.status(), 503);
    }
    running.stop().await;
}

#[tokio::test]
async fn enforces_csrf_auth_and_cookie_session() {
    let running = start().await;
    let client = reqwest::Client::new();

    // Missing CSRF headers on a mutation.
    let response = client
        .post(format!("{}/api/auth/login", running.base()))
        .json(&json!({ "token": running.token }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["ok"], false);
    assert_eq!(body["error"]["kind"], "CSRF_REJECTED");

    let login = |token: String| {
        let client = client.clone();
        let url = format!("{}/api/auth/login", running.base());
        async move {
            client
                .post(url)
                .header("content-type", "application/json")
                .header("x-filebox-request", "1")
                .json(&json!({ "token": token }))
                .send()
                .await
                .unwrap()
        }
    };

    // Wrong token.
    let wrong = login("wrong-token".to_string()).await;
    assert_eq!(wrong.status(), 401);
    let body: Value = wrong.json().await.unwrap();
    assert_eq!(body["error"]["kind"], "UNAUTHENTICATED");
    assert!(body["error"]["request_id"].is_string());

    // Unauthenticated API access.
    let ping_unauth = client
        .get(format!("{}/api/system/ping", running.base()))
        .send()
        .await
        .unwrap();
    assert_eq!(ping_unauth.status(), 401);

    // Successful login sets an HttpOnly SameSite=Strict cookie.
    let ok = login(running.token.clone()).await;
    assert_eq!(ok.status(), 200);
    let cookie_header = ok
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(cookie_header.contains("filebox_session="));
    assert!(cookie_header.contains("HttpOnly"));
    assert!(cookie_header.contains("SameSite=Strict"));
    let cookie = cookie_header.split(';').next().unwrap().to_string();
    let body: Value = ok.json().await.unwrap();
    assert_eq!(body["ok"], true);

    // Authenticated RPC calls are dispatched to the backend.
    let ping = client
        .get(format!("{}/api/system/ping", running.base()))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(ping.status(), 200);
    let body: Value = ping.json().await.unwrap();
    assert_eq!(body["data"]["version"], "0.1.0");

    let created = client
        .post(format!("{}/api/vaults", running.base()))
        .header("cookie", &cookie)
        .header("content-type", "application/json")
        .header("x-filebox-request", "1")
        .json(&json!({
            "name": "Work",
            "storage_path": "/tmp/work",
            "password": "longpassword"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(created.status(), 200);
    let body: Value = created.json().await.unwrap();
    assert_eq!(body["data"]["id"], "v1");
    let call = running
        .backend
        .calls
        .lock()
        .unwrap()
        .iter()
        .find(|call| call.method == "vault.create")
        .cloned()
        .unwrap();
    assert_eq!(call.params.unwrap()["name"], "Work");

    let usage = client
        .get(format!("{}/api/vaults/v1/usage", running.base()))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(usage.status(), 200);
    let usage_body: Value = usage.json().await.unwrap();
    assert_eq!(usage_body["data"]["total_bytes"], 4096);
    assert_eq!(usage_body["data"]["file_count"], 2);

    // Backend business errors map to HTTP errors with kind.
    let export = client
        .post(format!("{}/api/vaults/v1/key/export", running.base()))
        .header("cookie", &cookie)
        .header("content-type", "application/json")
        .header("x-filebox-request", "1")
        .json(&json!({ "protection": "passphrase", "passphrase": "long-enough" }))
        .send()
        .await
        .unwrap();
    assert_eq!(export.status(), 400);
    let body: Value = export.json().await.unwrap();
    assert_eq!(body["error"]["kind"], "INVALID_PASSWORD");
    let export_call = running
        .backend
        .calls
        .lock()
        .unwrap()
        .iter()
        .find(|call| call.method == "key.export")
        .cloned()
        .unwrap();
    let export_params = export_call.params.unwrap();
    assert_eq!(export_params["vault_id"], "v1");
    let out_path = export_params["out_path"].as_str().unwrap();
    assert!(out_path.ends_with("v1.fbkey"));

    // Logout invalidates the session cookie.
    let logout = client
        .post(format!("{}/api/auth/logout", running.base()))
        .header("cookie", &cookie)
        .header("content-type", "application/json")
        .header("x-filebox-request", "1")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), 200);
    let ping_after = client
        .get(format!("{}/api/system/ping", running.base()))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(ping_after.status(), 401);
    running.stop().await;
}

#[tokio::test]
async fn websocket_requires_auth_and_forwards_events() {
    let running = start().await;
    let ws_url = format!("ws://{}/api/events", running.addr);

    let unauthorized = tokio_tungstenite::connect_async(ws_url.clone()).await;
    assert!(unauthorized.is_err());

    let request = format!("{}?token={}", ws_url, running.token)
        .into_client_request()
        .unwrap();
    let (mut socket, response) = tokio_tungstenite::connect_async(request).await.unwrap();
    assert_eq!(response.status(), 101);

    // Give the server task a moment to subscribe before publishing.
    tokio::time::sleep(Duration::from_millis(50)).await;
    running
        .backend
        .sender()
        .send(RpcNotification::new(
            "event.toast",
            json!({"level": "info", "title": "Hello", "message": "World"}),
        ))
        .unwrap();
    let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let text = message.into_text().unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["method"], "event.toast");
    assert_eq!(value["params"]["title"], "Hello");
    drop(socket);
    running.stop().await;
}
