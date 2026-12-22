#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use filebox_core::config::AppPaths;
use filebox_core::crypto::kdf::KdfParams;
use filebox_daemon::{AppState, Daemon};
use filebox_ipc::methods::{self, VaultCreateParams};
use filebox_ipc::{IpcClient, IpcEndpoint};
use serde_json::Value;
use tempfile::TempDir;
use tokio::task::JoinHandle;

static PIPE_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn fast_kdf() -> KdfParams {
    KdfParams::from_salt(64, 1, 1, [0x5Au8; 16])
}

pub fn unique_endpoint(temp: &TempDir) -> IpcEndpoint {
    let _ = temp;
    #[cfg(unix)]
    {
        let index = PIPE_COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = temp
            .path()
            .join(format!("daemon-test-{}-{index}.sock", std::process::id()));
        IpcEndpoint::from_string(path.to_string_lossy().into_owned())
    }
    #[cfg(windows)]
    {
        let index = PIPE_COUNTER.fetch_add(1, Ordering::SeqCst);
        IpcEndpoint::from_string(format!(
            r"\\.\pipe\filebox-daemon-test-{}-{}",
            std::process::id(),
            index
        ))
    }
}

pub struct DaemonFixture {
    pub temp: TempDir,
    pub home: PathBuf,
    pub endpoint: IpcEndpoint,
    pub state: Arc<AppState>,
    pub client: IpcClient,
    pub task: JoinHandle<std::io::Result<()>>,
}

impl DaemonFixture {
    pub async fn start() -> Self {
        let temp = tempfile::tempdir().unwrap();
        Self::start_with_temp(temp).await
    }

    pub async fn start_with_temp(temp: TempDir) -> Self {
        let home = temp.path().join("home");
        Self::start_at(temp, home).await
    }

    pub async fn start_at(temp: TempDir, home: PathBuf) -> Self {
        let endpoint = unique_endpoint(&temp);
        let paths = AppPaths::with_root(&home);
        let state = Arc::new(AppState::new(paths, endpoint.clone()).unwrap());
        let daemon = Daemon::bind(state.clone(), &endpoint).unwrap();
        let task = tokio::spawn(daemon.run());
        let client = IpcClient::connect(&endpoint).await.unwrap();
        Self {
            temp,
            home,
            endpoint,
            state,
            client,
            task,
        }
    }

    pub async fn shutdown(mut self) -> TempDir {
        let _ = self
            .client
            .request_raw(methods::SYSTEM_SHUTDOWN, Some(serde_json::json!({})))
            .await;
        drop(self.client);
        let result = tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .expect("daemon shutdown timed out")
            .expect("daemon task panicked");
        result.expect("daemon exited with error");
        self.temp
    }

    pub async fn create_vault(&mut self, name: &str, storage: PathBuf) -> methods::VaultSummary {
        let params = VaultCreateParams {
            name: name.to_string(),
            storage_path: storage.to_string_lossy().into_owned(),
            password: "test-password".to_string(),
            kdf: Some(fast_kdf()),
        };
        self.client
            .call_with_params(methods::VAULT_CREATE, &params)
            .await
            .unwrap()
    }

    pub async fn unlock(
        &mut self,
        vault_id: &str,
        password: &str,
    ) -> Result<Value, filebox_ipc::ClientError> {
        self.client
            .call_with_params(
                methods::VAULT_UNLOCK,
                &serde_json::json!({"vault_id": vault_id, "password": password}),
            )
            .await
    }
}
