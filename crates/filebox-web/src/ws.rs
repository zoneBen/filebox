//! Authenticated WebSocket event stream (`/api/events`).

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use filebox_ipc::protocol::RpcNotification;
use serde::Deserialize;
use tokio::sync::broadcast;

use crate::error::WebError;
use crate::server::WebState;

#[derive(Debug, Deserialize)]
pub(crate) struct WsQuery {
    token: Option<String>,
}

pub(crate) async fn events_ws(
    State(state): State<Arc<WebState>>,
    headers: HeaderMap,
    Query(query): Query<WsQuery>,
    upgrade: WebSocketUpgrade,
) -> Result<Response, WebError> {
    state.authenticate_ws(&headers, query.token.as_deref())?;
    let events = state.backend.subscribe_events();
    Ok(upgrade.on_upgrade(move |socket| forward_events(socket, events)))
}

async fn forward_events(mut socket: WebSocket, mut events: broadcast::Receiver<RpcNotification>) {
    loop {
        tokio::select! {
            event = events.recv() => {
                match event {
                    Ok(notification) => {
                        if let Ok(text) = serde_json::to_string(&notification) {
                            if socket.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::debug!("web event subscriber lagged, skipped {skipped} events");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}
