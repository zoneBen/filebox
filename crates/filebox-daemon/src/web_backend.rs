//! Adapter exposing daemon RPC dispatch/events to `filebox-web`.

use std::sync::Arc;

use filebox_ipc::protocol::{RpcNotification, RpcRequest, RpcResponse};
use filebox_web::WebBackend;
use tokio::sync::broadcast;

use crate::handlers;
use crate::state::AppState;

/// Daemon-backed implementation of the web server bridge.
pub struct DaemonWebBackend {
    state: Arc<AppState>,
}

impl DaemonWebBackend {
    /// Create a bridge for the given daemon state.
    pub fn new(state: Arc<AppState>) -> Self {
        Self { state }
    }
}

impl WebBackend for DaemonWebBackend {
    fn dispatch(&self, request: &RpcRequest) -> RpcResponse {
        handlers::dispatch(&self.state, request)
    }

    fn subscribe_events(&self) -> broadcast::Receiver<RpcNotification> {
        self.state.events().subscribe()
    }
}
