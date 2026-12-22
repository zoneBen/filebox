//! Daemon IPC bridge for the Tauri shell.
//!
//! Owns a background connection loop (with auto-start of `fileboxd`),
//! multiplexes JSON-RPC calls and forwards daemon notifications to the
//! WebView as `filebox://event` / `filebox://connection` events.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use filebox_core::config::AppPaths;
use filebox_ipc::codec::{decode_frame, read_frame, write_frame, MAX_FRAME_LEN};
use filebox_ipc::protocol::{parse_message, ParsedMessage, RpcError, RpcRequest, RpcResponse};
use filebox_ipc::transport::{connect_stream, IpcEndpoint};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, oneshot, watch};

/// Error returned to the frontend from `rpc_call`.
#[derive(Debug, Clone, Serialize)]
pub struct BridgeError {
    pub kind: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<i64>,
}

impl BridgeError {
    fn new(kind: &str, message: impl Into<String>) -> Self {
        Self {
            kind: kind.to_string(),
            message: message.into(),
            code: None,
        }
    }

    fn from_rpc(error: RpcError) -> Self {
        Self {
            kind: error.kind().unwrap_or("INTERNAL").to_string(),
            message: error.message,
            code: Some(error.code),
        }
    }
}

/// Status returned by the `bridge_status` command.
#[derive(Debug, Clone, Serialize)]
pub struct BridgeStatus {
    pub connected: bool,
    pub endpoint: String,
    pub home: String,
}

pub struct DaemonBridge {
    app: AppHandle,
    paths: AppPaths,
    endpoint: IpcEndpoint,
    next_id: AtomicU64,
    connected: AtomicBool,
    outbound: Mutex<Option<mpsc::UnboundedSender<RpcRequest>>>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value, BridgeError>>>>,
}

impl DaemonBridge {
    pub fn new(app: AppHandle, paths: AppPaths, endpoint: IpcEndpoint) -> Self {
        Self {
            app,
            paths,
            endpoint,
            next_id: AtomicU64::new(1),
            connected: AtomicBool::new(false),
            outbound: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
        }
    }

    /// Spawn the connection supervisor on the Tauri async runtime.
    pub fn start(self: Arc<Self>) {
        tauri::async_runtime::spawn(async move {
            self.connection_loop().await;
        });
    }

    pub fn status(&self) -> BridgeStatus {
        BridgeStatus {
            connected: self.connected.load(Ordering::SeqCst),
            endpoint: self.endpoint.to_string(),
            home: self.paths.root().to_string_lossy().into_owned(),
        }
    }

    /// Issue an RPC request and await its result.
    pub async fn call(&self, method: &str, params: Option<Value>) -> Result<Value, BridgeError> {
        let sender = self.wait_for_sender().await?;
        let id = self.allocate_id();
        let request = RpcRequest::new(id, method, params);
        let (reply_tx, reply_rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, reply_tx);
        if sender.send(request).is_err() {
            self.pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return Err(BridgeError::new(
                "DAEMON_DISCONNECTED",
                "daemon connection is closed",
            ));
        }
        match tokio::time::timeout(Duration::from_secs(30), reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(BridgeError::new(
                "DAEMON_DISCONNECTED",
                "connection closed while waiting for a response",
            )),
            Err(_) => {
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                Err(BridgeError::new("TIMEOUT", "daemon request timed out"))
            }
        }
    }

    fn allocate_id(&self) -> u64 {
        loop {
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            if id != 0 {
                return id;
            }
        }
    }

    async fn wait_for_sender(&self) -> Result<mpsc::UnboundedSender<RpcRequest>, BridgeError> {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            if let Some(sender) = self
                .outbound
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
            {
                return Ok(sender);
            }
            if Instant::now() >= deadline {
                return Err(BridgeError::new(
                    "DAEMON_UNAVAILABLE",
                    "daemon is not connected",
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn connection_loop(self: Arc<Self>) {
        let mut backoff = Duration::from_millis(400);
        loop {
            let connected = self.run_connection().await;
            if connected {
                backoff = Duration::from_millis(400);
            }
            self.connected.store(false, Ordering::SeqCst);
            self.outbound
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Err(err) = self.spawn_daemon() {
                eprintln!("filebox-desktop: could not start fileboxd: {err}");
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(3));
        }
    }

    /// Connect and serve requests until the connection closes. Returns whether
    /// a connection was ever established.
    async fn run_connection(self: &Arc<Self>) -> bool {
        let stream = match connect_stream(&self.endpoint).await {
            Ok(stream) => stream,
            Err(err) => {
                self.emit_connection(false, Some(&format!("cannot connect to daemon: {err}")));
                return false;
            }
        };
        let (reader, writer) = tokio::io::split(stream);
        let mut reader = tokio::io::BufReader::new(reader);
        let mut writer = writer;
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<RpcRequest>();
        *self.outbound.lock().unwrap_or_else(|e| e.into_inner()) = Some(cmd_tx);
        self.connected.store(true, Ordering::SeqCst);
        self.emit_connection(true, None);

        let (close_tx, mut close_rx) = watch::channel(false);
        let writer_task = tokio::spawn(async move {
            while let Some(request) = cmd_rx.recv().await {
                if write_frame(&mut writer, &request, MAX_FRAME_LEN)
                    .await
                    .is_err()
                {
                    let _ = close_tx.send(true);
                    break;
                }
            }
        });

        loop {
            tokio::select! {
                frame = read_frame(&mut reader, MAX_FRAME_LEN) => {
                    match frame {
                        Ok(Some(frame)) => {
                            if let Ok(value) = decode_frame::<Value>(&frame) {
                                if let Ok(parsed) = parse_message(value) {
                                    match parsed {
                                        ParsedMessage::Notification(notification) => {
                                            let _ = self.app.emit("filebox://event", notification);
                                        }
                                        ParsedMessage::Response(response) => {
                                            self.complete_pending(response);
                                        }
                                        ParsedMessage::Request(_) => {}
                                    }
                                }
                            }
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
                _ = close_rx.changed() => {
                    break;
                }
            }
        }

        writer_task.abort();
        self.outbound
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.connected.store(false, Ordering::SeqCst);
        self.fail_pending("DAEMON_DISCONNECTED", "connection to daemon closed");
        true
    }

    fn complete_pending(&self, response: RpcResponse) {
        let sender = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&response.id);
        if let Some(sender) = sender {
            let outcome = if let Some(error) = response.error {
                Err(BridgeError::from_rpc(error))
            } else if let Some(result) = response.result {
                Ok(result)
            } else {
                Err(BridgeError::new(
                    "PROTOCOL_ERROR",
                    "daemon response missing result and error",
                ))
            };
            let _ = sender.send(outcome);
        }
    }

    fn fail_pending(&self, kind: &str, message: &str) {
        let pending = std::mem::take(&mut *self.pending.lock().unwrap_or_else(|e| e.into_inner()));
        for (_, sender) in pending {
            let _ = sender.send(Err(BridgeError::new(kind, message)));
        }
    }

    fn emit_connection(&self, connected: bool, error: Option<&str>) {
        let payload = serde_json::json!({
            "connected": connected,
            "endpoint": self.endpoint.as_str(),
            "error": error,
        });
        let _ = self.app.emit("filebox://connection", payload);
    }

    fn spawn_daemon(&self) -> std::io::Result<()> {
        let binary = find_daemon_binary().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "fileboxd binary not found (set FILEBOX_DAEMON_PATH or install the app bundle)",
            )
        })?;
        let mut command = Command::new(binary);
        command
            .arg("--home")
            .arg(self.paths.root())
            .arg("--socket")
            .arg(self.endpoint.as_str())
            .arg("--foreground")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command.spawn().map(|_| ())
    }
}

fn find_daemon_binary() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "fileboxd.exe"
    } else {
        "fileboxd"
    };
    if let Ok(path) = std::env::var("FILEBOX_DAEMON_PATH") {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    for profile in ["debug", "release"] {
        let candidate = manifest_dir
            .join("../../..")
            .join("target")
            .join(profile)
            .join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
