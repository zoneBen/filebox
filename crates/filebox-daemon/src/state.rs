//! Shared daemon application state.

use std::sync::{Mutex, RwLock};
use std::time::Instant;

use filebox_core::config::AppPaths;
use filebox_ipc::transport::IpcEndpoint;
use tokio::sync::watch;

use crate::config::{AppConfig, VaultRegistryFile};
use crate::error::DaemonError;
use crate::events::EventBus;
use crate::mount_manager::MountManager;
use crate::sync_manager::SyncManager;
use crate::vault_registry::VaultRuntime;

/// Shared state used by all IPC handlers and the daemon loop.
pub struct AppState {
    pub(crate) paths: AppPaths,
    pub(crate) endpoint: IpcEndpoint,
    pub(crate) started_at: Instant,
    pub(crate) config: RwLock<AppConfig>,
    pub(crate) vaults: Mutex<VaultRuntime>,
    pub(crate) mounts: Mutex<MountManager>,
    pub(crate) sync: Mutex<SyncManager>,
    pub(crate) runtime: Option<tokio::runtime::Handle>,
    pub(crate) events: EventBus,
    pub(crate) shutdown_tx: watch::Sender<bool>,
    pub(crate) admin_lock: Mutex<()>,
}

impl AppState {
    /// Load/create configuration and registry, preparing runtime state.
    pub fn new(paths: AppPaths, endpoint: IpcEndpoint) -> Result<Self, DaemonError> {
        paths.create_dirs()?;
        let config = AppConfig::load_or_create(&paths)?;
        let registry = VaultRegistryFile::load_or_default(&paths)?;
        let sync = SyncManager::load(&paths)?;
        let runtime = tokio::runtime::Handle::try_current().ok();
        let (shutdown_tx, _) = watch::channel(false);
        Ok(Self {
            paths,
            endpoint,
            started_at: Instant::now(),
            config: RwLock::new(config),
            vaults: Mutex::new(VaultRuntime::new(registry.vaults)),
            mounts: Mutex::new(MountManager::new()),
            sync: Mutex::new(sync),
            runtime,
            events: EventBus::new(256),
            shutdown_tx,
            admin_lock: Mutex::new(()),
        })
    }

    /// Application paths.
    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    /// IPC endpoint.
    pub fn endpoint(&self) -> &IpcEndpoint {
        &self.endpoint
    }

    /// Clone of the current global configuration.
    pub fn config_snapshot(&self) -> AppConfig {
        self.config
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .clone()
    }

    /// Event broadcast bus.
    pub fn events(&self) -> &EventBus {
        &self.events
    }

    /// Tokio runtime handle captured at startup (if any).
    pub fn runtime_handle(&self) -> Option<tokio::runtime::Handle> {
        self.runtime.clone()
    }

    /// Seconds since daemon startup.
    pub fn uptime_secs(&self) -> u64 {
        self.started_at.elapsed().as_secs()
    }

    /// Request graceful daemon shutdown.
    pub fn request_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    /// Subscribe to shutdown notifications.
    pub fn shutdown_receiver(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    /// Whether shutdown has been requested.
    pub fn is_shutdown_requested(&self) -> bool {
        *self.shutdown_tx.borrow()
    }

    /// Unmount all volumes and lock all vaults during shutdown.
    pub fn shutdown_cleanup(&self) {
        let _admin = self.admin_lock.lock().unwrap_or_else(|e| e.into_inner());
        crate::sync_manager::stop_workers(self);
        let entries = self
            .mounts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain();
        tracing::info!(
            "shutting down: unmounting {} active mount(s)",
            entries.len()
        );
        for entry in entries {
            if let Err(err) = entry.runtime.unmount() {
                tracing::warn!(
                    mount_id = %entry.info.mount_id,
                    error = %err,
                    "failed to unmount during shutdown"
                );
            }
        }
        let mut vaults = self.vaults.lock().unwrap_or_else(|e| e.into_inner());
        vaults.sessions.clear();
        tracing::info!("daemon shutdown cleanup complete");
    }
}
