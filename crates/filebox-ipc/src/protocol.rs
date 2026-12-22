//! JSON-RPC 2.0-style message types used over local IPC.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

/// Protocol version string.
pub const JSONRPC_VERSION: &str = "2.0";

/// Standard and application-defined JSON-RPC error codes.
pub mod error_codes {
    /// Application-level business error (see `kind` in `error.data`).
    pub const SERVER_ERROR: i64 = -32001;
    /// Invalid method parameters.
    pub const INVALID_PARAMS: i64 = -32602;
    /// Unknown method.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Malformed JSON / frame.
    pub const PARSE_ERROR: i64 = -32700;
    /// Structurally invalid request/response.
    pub const INVALID_REQUEST: i64 = -32600;
    /// Unexpected internal error.
    pub const INTERNAL_ERROR: i64 = -32603;
}

/// JSON-RPC error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    /// Create an error with a code and message.
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// Create an application error carrying a machine-readable `kind`.
    pub fn with_kind(code: i64, message: impl Into<String>, kind: &str) -> Self {
        Self {
            code,
            message: message.into(),
            data: Some(json!({ "kind": kind })),
        }
    }

    /// Machine-readable error kind, if present in `data.kind`.
    pub fn kind(&self) -> Option<&str> {
        self.data.as_ref()?.get("kind")?.as_str()
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind() {
            Some(kind) => write!(f, "{} ({}): {}", self.message, kind, self.code),
            None => write!(f, "{} ({})", self.message, self.code),
        }
    }
}

impl std::error::Error for RpcError {}

/// Incoming request from a client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcRequest {
    pub jsonrpc: String,
    pub id: u64,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl RpcRequest {
    /// Construct a request.
    pub fn new(id: u64, method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            method: method.into(),
            params,
        }
    }
}

/// Response to a request. Exactly one of `result`/`error` is set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    /// Successful response.
    pub fn ok(id: u64, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    /// Error response.
    pub fn err(id: u64, error: RpcError) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// Server-initiated notification (event).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcNotification {
    pub jsonrpc: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl RpcNotification {
    /// Construct a notification.
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            method: method.into(),
            params,
        }
    }
}

/// Any parsed protocol message.
#[derive(Debug, Clone, PartialEq)]
pub enum ParsedMessage {
    Request(RpcRequest),
    Notification(RpcNotification),
    Response(RpcResponse),
}

/// Structural protocol errors.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtocolError {
    #[error("message must be a JSON object")]
    NotAnObject,
    #[error("missing or unsupported jsonrpc version")]
    UnsupportedVersion,
    #[error("missing required field: {0}")]
    MissingField(&'static str),
    #[error("invalid numeric request id")]
    InvalidId,
    #[error("response must contain exactly one of result or error")]
    InvalidResponse,
    #[error("message is neither request, notification nor response")]
    InvalidMessage,
}

/// Parse a JSON value into a strongly-typed protocol message.
pub fn parse_message(value: Value) -> Result<ParsedMessage, ProtocolError> {
    let object = value.as_object().ok_or(ProtocolError::NotAnObject)?;
    match object.get("jsonrpc").and_then(Value::as_str) {
        Some(JSONRPC_VERSION) => {}
        _ => return Err(ProtocolError::UnsupportedVersion),
    }

    let has_method = object.contains_key("method");
    let has_id = object.contains_key("id");

    if has_method {
        let method = object
            .get("method")
            .and_then(Value::as_str)
            .ok_or(ProtocolError::MissingField("method"))?
            .to_string();
        let params = object.get("params").cloned().or_else(|| Some(json!({})));
        if has_id {
            let id_value = object.get("id").ok_or(ProtocolError::InvalidId)?;
            let id = id_value.as_u64().ok_or(ProtocolError::InvalidId)?;
            return Ok(ParsedMessage::Request(RpcRequest {
                jsonrpc: JSONRPC_VERSION.to_string(),
                id,
                method,
                params,
            }));
        }
        return Ok(ParsedMessage::Notification(RpcNotification {
            jsonrpc: JSONRPC_VERSION.to_string(),
            method,
            params: params.unwrap_or_else(|| json!({})),
        }));
    }

    if has_id {
        let id = object
            .get("id")
            .and_then(Value::as_u64)
            .ok_or(ProtocolError::InvalidId)?;
        let has_result = object.contains_key("result");
        let has_error = object.contains_key("error");
        if has_result == has_error {
            return Err(ProtocolError::InvalidResponse);
        }
        let result = object.get("result").cloned();
        let error = match object.get("error") {
            Some(value) if !value.is_null() => Some(
                serde_json::from_value::<RpcError>(value.clone())
                    .map_err(|_| ProtocolError::InvalidResponse)?,
            ),
            _ => None,
        };
        return Ok(ParsedMessage::Response(RpcResponse {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result,
            error,
        }));
    }

    Err(ProtocolError::InvalidMessage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip_and_shape() {
        let request = RpcRequest::new(7, "vault.unlock", Some(json!({"vault_id": "abc"})));
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(value["jsonrpc"], "2.0");
        assert_eq!(value["id"], 7);
        assert_eq!(value["method"], "vault.unlock");
        assert_eq!(value["params"]["vault_id"], "abc");
        assert!(value.get("result").is_none());

        let parsed = parse_message(value).unwrap();
        assert_eq!(parsed, ParsedMessage::Request(request));
    }

    #[test]
    fn request_without_params_omits_field_but_parses_as_empty_object() {
        let request = RpcRequest::new(1, "system.ping", None);
        let value = serde_json::to_value(&request).unwrap();
        assert!(value.get("params").is_none());
        let parsed =
            parse_message(json!({"jsonrpc": "2.0", "id": 1, "method": "system.ping"})).unwrap();
        match parsed {
            ParsedMessage::Request(req) => {
                assert_eq!(req.params, Some(json!({})));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn response_ok_and_error_shapes() {
        let ok = RpcResponse::ok(3, json!({"pong": true}));
        let value = serde_json::to_value(&ok).unwrap();
        assert_eq!(value["jsonrpc"], "2.0");
        assert_eq!(value["id"], 3);
        assert_eq!(value["result"]["pong"], true);
        assert!(value.get("error").is_none());
        assert_eq!(parse_message(value).unwrap(), ParsedMessage::Response(ok));

        let error = RpcError::with_kind(error_codes::SERVER_ERROR, "denied", "INVALID_PASSWORD");
        assert_eq!(error.kind(), Some("INVALID_PASSWORD"));
        let response = RpcResponse::err(4, error.clone());
        let value = serde_json::to_value(&response).unwrap();
        assert!(value.get("result").is_none());
        assert_eq!(value["error"]["code"], -32001);
        assert_eq!(value["error"]["data"]["kind"], "INVALID_PASSWORD");
        assert_eq!(
            parse_message(value).unwrap(),
            ParsedMessage::Response(response)
        );
    }

    #[test]
    fn notification_roundtrip() {
        let notification = RpcNotification::new(
            "event.vault",
            json!({"vault_id": "v1", "state": "unlocked"}),
        );
        let value = serde_json::to_value(&notification).unwrap();
        assert!(value.get("id").is_none());
        assert_eq!(value["method"], "event.vault");
        assert_eq!(
            parse_message(value).unwrap(),
            ParsedMessage::Notification(notification)
        );
    }

    #[test]
    fn rejects_malformed_messages() {
        assert_eq!(
            parse_message(json!("hello")).unwrap_err(),
            ProtocolError::NotAnObject
        );
        assert_eq!(
            parse_message(json!({"jsonrpc": "1.0", "id": 1, "method": "x"})).unwrap_err(),
            ProtocolError::UnsupportedVersion
        );
        assert_eq!(
            parse_message(json!({"jsonrpc": "2.0", "id": "1", "method": "x"})).unwrap_err(),
            ProtocolError::InvalidId
        );
        assert_eq!(
            parse_message(json!({"jsonrpc": "2.0", "id": 1, "method": 5})).unwrap_err(),
            ProtocolError::MissingField("method")
        );
        assert_eq!(
            parse_message(json!({"jsonrpc": "2.0"})).unwrap_err(),
            ProtocolError::InvalidMessage
        );
        assert_eq!(
            parse_message(json!({"jsonrpc": "2.0", "id": 1})).unwrap_err(),
            ProtocolError::InvalidResponse
        );
        assert_eq!(
            parse_message(json!({
                "jsonrpc": "2.0", "id": 1, "result": {}, "error": {"code": 1, "message": "x"}
            }))
            .unwrap_err(),
            ProtocolError::InvalidResponse
        );
        assert_eq!(
            parse_message(json!({
                "jsonrpc": "2.0", "id": 1, "error": {"message": "missing code"}
            }))
            .unwrap_err(),
            ProtocolError::InvalidResponse
        );
    }
}
