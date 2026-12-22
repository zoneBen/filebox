//! Typed IPC client used by CLI and desktop shell.

use std::collections::VecDeque;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use thiserror::Error;
use tokio::io::{split, AsyncRead, AsyncWrite, BufReader, ReadHalf, WriteHalf};

use crate::codec::{decode_frame, read_frame, write_frame, CodecError, MAX_FRAME_LEN};
use crate::protocol::{
    parse_message, ParsedMessage, ProtocolError, RpcError, RpcNotification, RpcRequest, RpcResponse,
};
use crate::transport::{connect_stream, IpcEndpoint, IpcStream};

/// Client-side errors.
#[derive(Debug, Error)]
pub enum ClientError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("codec error: {0}")]
    Codec(#[from] CodecError),
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("RPC error: {0}")]
    Rpc(RpcError),
    #[error("connection closed by daemon")]
    ConnectionClosed,
}

impl ClientError {
    /// The underlying JSON-RPC error, if this was a server-reported error.
    pub fn rpc(&self) -> Option<&RpcError> {
        match self {
            ClientError::Rpc(error) => Some(error),
            _ => None,
        }
    }
}

/// Long-lived connection to the daemon.
pub struct IpcClient {
    reader: BufReader<ReadHalf<IpcStream>>,
    writer: WriteHalf<IpcStream>,
    next_id: u64,
    events: VecDeque<RpcNotification>,
}

impl IpcClient {
    /// Connect to the daemon endpoint.
    pub async fn connect(endpoint: &IpcEndpoint) -> std::io::Result<Self> {
        let stream = connect_stream(endpoint).await?;
        Ok(Self::from_stream(stream))
    }

    /// Build a client over an arbitrary duplex stream (tests/embedded use).
    pub fn from_stream<S>(stream: S) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Self::from_ipc_stream(IpcStream::new(stream))
    }

    fn from_ipc_stream(stream: IpcStream) -> Self {
        let (reader, writer) = split(stream);
        Self {
            reader: BufReader::new(reader),
            writer,
            next_id: 1,
            events: VecDeque::new(),
        }
    }

    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = if id == u64::MAX { 1 } else { id + 1 };
        id
    }

    /// Send a raw method request and await its result value.
    ///
    /// Any notifications received while waiting are buffered for
    /// [`take_events`](Self::take_events) / [`read_event`](Self::read_event).
    pub async fn request_raw(
        &mut self,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, ClientError> {
        let id = self.allocate_id();
        let request = RpcRequest::new(id, method, params);
        write_frame(&mut self.writer, &request, MAX_FRAME_LEN).await?;

        loop {
            let frame = read_frame(&mut self.reader, MAX_FRAME_LEN)
                .await?
                .ok_or(ClientError::ConnectionClosed)?;
            let value: Value = decode_frame(&frame)?;
            match parse_message(value)? {
                ParsedMessage::Notification(notification) => {
                    self.events.push_back(notification);
                }
                ParsedMessage::Response(response) => {
                    if response.id != id {
                        continue;
                    }
                    if let Some(error) = response.error {
                        return Err(ClientError::Rpc(error));
                    }
                    return response
                        .result
                        .ok_or(ClientError::Protocol(ProtocolError::InvalidResponse));
                }
                ParsedMessage::Request(_) => {
                    return Err(ClientError::Protocol(ProtocolError::InvalidMessage));
                }
            }
        }
    }

    /// Call a method without parameters and deserialize its result.
    pub async fn call<R>(&mut self, method: &str) -> Result<R, ClientError>
    where
        R: DeserializeOwned,
    {
        let value = self.request_raw(method, None).await?;
        Ok(serde_json::from_value(value)?)
    }

    /// Call a method with typed parameters and deserialize its result.
    pub async fn call_with_params<P, R>(
        &mut self,
        method: &str,
        params: &P,
    ) -> Result<R, ClientError>
    where
        P: Serialize,
        R: DeserializeOwned,
    {
        let params = serde_json::to_value(params)?;
        let value = self.request_raw(method, Some(params)).await?;
        Ok(serde_json::from_value(value)?)
    }

    /// Drain notifications buffered while waiting for earlier responses.
    pub fn take_events(&mut self) -> Vec<RpcNotification> {
        self.events.drain(..).collect()
    }

    /// Read the next server notification (buffered first, then from the wire).
    pub async fn read_event(&mut self) -> Result<RpcNotification, ClientError> {
        if let Some(event) = self.events.pop_front() {
            return Ok(event);
        }
        loop {
            let frame = read_frame(&mut self.reader, MAX_FRAME_LEN)
                .await?
                .ok_or(ClientError::ConnectionClosed)?;
            let value: Value = decode_frame(&frame)?;
            match parse_message(value)? {
                ParsedMessage::Notification(notification) => return Ok(notification),
                ParsedMessage::Response(_) => continue,
                ParsedMessage::Request(_) => {
                    return Err(ClientError::Protocol(ProtocolError::InvalidMessage));
                }
            }
        }
    }

    /// Send a request and return the raw response object (used by tests).
    pub async fn round_trip(&mut self, request: &RpcRequest) -> Result<RpcResponse, ClientError> {
        write_frame(&mut self.writer, request, MAX_FRAME_LEN).await?;
        loop {
            let frame = read_frame(&mut self.reader, MAX_FRAME_LEN)
                .await?
                .ok_or(ClientError::ConnectionClosed)?;
            let value: Value = decode_frame(&frame)?;
            match parse_message(value)? {
                ParsedMessage::Response(response) if response.id == request.id => {
                    return Ok(response)
                }
                ParsedMessage::Response(_) => continue,
                ParsedMessage::Notification(notification) => self.events.push_back(notification),
                ParsedMessage::Request(_) => {
                    return Err(ClientError::Protocol(ProtocolError::InvalidMessage));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::error_codes;
    use serde_json::json;
    use tokio::io::duplex;

    #[tokio::test]
    async fn call_buffers_events_and_returns_result() {
        let (client_stream, server_stream) = duplex(4096);
        let server = tokio::spawn(async move {
            let (reader, mut writer) = split(server_stream);
            let mut reader = BufReader::new(reader);
            let frame = read_frame(&mut reader, MAX_FRAME_LEN)
                .await
                .unwrap()
                .unwrap();
            let request: RpcRequest = decode_frame(&frame).unwrap();
            assert_eq!(request.method, "system.ping");
            assert_eq!(request.id, 1);

            // Notification before response.
            let event = RpcNotification::new(
                "event.toast",
                json!({"level": "info", "title": "t", "message": "m"}),
            );
            write_frame(&mut writer, &event, MAX_FRAME_LEN)
                .await
                .unwrap();
            let response = RpcResponse::ok(request.id, json!({"ok": true}));
            write_frame(&mut writer, &response, MAX_FRAME_LEN)
                .await
                .unwrap();
        });

        let mut client = IpcClient::from_stream(client_stream);
        let result: Value = client.call("system.ping").await.unwrap();
        assert_eq!(result, json!({"ok": true}));
        let events = client.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].method, "event.toast");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn typed_params_and_rpc_errors() {
        let (client_stream, server_stream) = duplex(4096);
        let server = tokio::spawn(async move {
            let (reader, mut writer) = split(server_stream);
            let mut reader = BufReader::new(reader);
            for _ in 0..2 {
                let frame = read_frame(&mut reader, MAX_FRAME_LEN)
                    .await
                    .unwrap()
                    .unwrap();
                let request: RpcRequest = decode_frame(&frame).unwrap();
                let response = if request.method == "vault.unlock" {
                    assert_eq!(request.params.as_ref().unwrap()["vault_id"], "v1");
                    RpcResponse::err(
                        request.id,
                        RpcError::with_kind(
                            error_codes::SERVER_ERROR,
                            "invalid password",
                            "INVALID_PASSWORD",
                        ),
                    )
                } else {
                    RpcResponse::ok(request.id, json!({"vaults": []}))
                };
                write_frame(&mut writer, &response, MAX_FRAME_LEN)
                    .await
                    .unwrap();
            }
        });

        let mut client = IpcClient::from_stream(client_stream);
        let result: String = client
            .call_with_params::<_, Value>(
                "vault.unlock",
                &json!({"vault_id": "v1", "password": "bad"}),
            )
            .await
            .unwrap_err()
            .rpc()
            .unwrap()
            .kind()
            .map(str::to_owned)
            .unwrap();
        assert_eq!(result, "INVALID_PASSWORD");

        let list = client.call::<Value>("vault.list").await.unwrap();
        assert_eq!(list["vaults"], json!([]));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn read_event_after_response_and_connection_closed() {
        let (client_stream, server_stream) = duplex(4096);
        let server = tokio::spawn(async move {
            let (reader, mut writer) = split(server_stream);
            let mut reader = BufReader::new(reader);
            let frame = read_frame(&mut reader, MAX_FRAME_LEN)
                .await
                .unwrap()
                .unwrap();
            let request: RpcRequest = decode_frame(&frame).unwrap();
            let response = RpcResponse::ok(request.id, json!({}));
            write_frame(&mut writer, &response, MAX_FRAME_LEN)
                .await
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            let event = RpcNotification::new("event.vault", json!({"state": "locked"}));
            write_frame(&mut writer, &event, MAX_FRAME_LEN)
                .await
                .unwrap();
        });

        let mut client = IpcClient::from_stream(client_stream);
        let _: Value = client.call("anything").await.unwrap();
        let event = client.read_event().await.unwrap();
        assert_eq!(event.method, "event.vault");
        assert_eq!(event.params["state"], "locked");
        server.await.unwrap();
        assert!(matches!(
            client.read_event().await,
            Err(ClientError::ConnectionClosed)
        ));
    }
}
