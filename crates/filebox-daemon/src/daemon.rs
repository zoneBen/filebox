//! IPC listener loop, connection handling and lifecycle lock.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::sync::Arc;
use std::time::Duration;

use filebox_ipc::codec::{decode_frame, read_frame, write_frame, MAX_FRAME_LEN};
use filebox_ipc::protocol::{parse_message, ParsedMessage, RpcNotification, RpcResponse};
use filebox_ipc::transport::{IpcEndpoint, IpcListener, IpcStream};
use serde_json::Value;
use tokio::io::BufReader;
use tokio::sync::broadcast;
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::handlers;
use crate::state::AppState;

struct InstanceLock {
    _file: File,
}

fn acquire_instance_lock(state: &AppState) -> io::Result<InstanceLock> {
    let run_dir = state.paths().run_dir();
    std::fs::create_dir_all(&run_dir)?;
    let path = run_dir.join("fileboxd.lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    match file.try_lock() {
        Ok(()) => Ok(InstanceLock { _file: file }),
        Err(TryLockError::WouldBlock) => Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "another fileboxd instance is already running",
        )),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

enum Outgoing {
    Response(RpcResponse),
    Notification(RpcNotification),
}

/// Running daemon server: owns the IPC listener and shutdown receiver.
pub struct Daemon {
    state: Arc<AppState>,
    listener: IpcListener,
    shutdown_rx: watch::Receiver<bool>,
    _lock: InstanceLock,
}

impl Daemon {
    /// Acquire the single-instance lock and bind the IPC endpoint.
    pub fn bind(state: Arc<AppState>, endpoint: &IpcEndpoint) -> io::Result<Self> {
        let lock = acquire_instance_lock(&state)?;
        let listener = IpcListener::bind(endpoint)?;
        let shutdown_rx = state.shutdown_receiver();
        crate::sync_manager::start_workers(&state);
        Ok(Self {
            state,
            listener,
            shutdown_rx,
            _lock: lock,
        })
    }

    /// Shared state handle.
    pub fn state(&self) -> &Arc<AppState> {
        &self.state
    }

    /// Serve IPC connections until a shutdown is requested.
    pub async fn run(mut self) -> io::Result<()> {
        let mut connections: JoinSet<()> = JoinSet::new();
        loop {
            while let Some(result) = connections.try_join_next() {
                if let Err(err) = result {
                    tracing::debug!("IPC connection task ended with error: {err}");
                }
            }
            if *self.shutdown_rx.borrow() {
                break;
            }
            tokio::select! {
                changed = self.shutdown_rx.changed() => {
                    if changed.is_err() || *self.shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = self.listener.accept() => {
                    match accepted {
                        Ok(stream) => {
                            let state = self.state.clone();
                            connections.spawn(async move {
                                handle_connection(state, stream).await;
                            });
                        }
                        Err(err) => {
                            tracing::debug!("IPC accept failed: {err}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
            }
        }
        tracing::info!("shutting down daemon");
        // Give in-flight responses (including the shutdown acknowledgement) a
        // brief chance to flush before aborting connection tasks.
        tokio::time::sleep(Duration::from_millis(120)).await;
        connections.abort_all();
        while connections.join_next().await.is_some() {}
        self.state.shutdown_cleanup();
        Ok(())
    }
}

async fn handle_connection(state: Arc<AppState>, stream: IpcStream) {
    let (reader, writer) = tokio::io::split(stream);
    let mut reader = BufReader::new(reader);
    let (tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();

    let writer_task = tokio::spawn(async move {
        let mut writer = writer;
        while let Some(message) = rx.recv().await {
            let result = match message {
                Outgoing::Response(response) => {
                    write_frame(&mut writer, &response, MAX_FRAME_LEN).await
                }
                Outgoing::Notification(notification) => {
                    write_frame(&mut writer, &notification, MAX_FRAME_LEN).await
                }
            };
            if result.is_err() {
                break;
            }
        }
    });

    let mut events = state.events().subscribe();
    let event_tx = tx.clone();
    let event_task = tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(notification) => {
                    if event_tx.send(Outgoing::Notification(notification)).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::debug!("IPC event subscriber lagged, skipped {skipped} events");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    loop {
        let frame = match read_frame(&mut reader, MAX_FRAME_LEN).await {
            Ok(Some(frame)) => frame,
            Ok(None) => break,
            Err(err) => {
                tracing::debug!("IPC read failed: {err}");
                break;
            }
        };
        let value: Value = match decode_frame(&frame) {
            Ok(value) => value,
            Err(err) => {
                tracing::warn!("invalid IPC JSON frame: {err}");
                break;
            }
        };
        match parse_message(value) {
            Ok(ParsedMessage::Request(request)) => {
                let state = state.clone();
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || {
                    let response = handlers::dispatch(&state, &request);
                    let _ = tx.send(Outgoing::Response(response));
                });
            }
            Ok(ParsedMessage::Notification(_)) => {
                tracing::debug!("ignoring client notification");
            }
            Ok(ParsedMessage::Response(_)) => {
                tracing::warn!("unexpected response message from IPC client");
                break;
            }
            Err(err) => {
                tracing::warn!("invalid IPC message: {err}");
                break;
            }
        }
    }

    event_task.abort();
    drop(tx);
    let _ = writer_task.await;
}
