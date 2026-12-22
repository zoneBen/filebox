//! JSON error envelope for the HTTP API.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use filebox_ipc::protocol::{error_codes, RpcError};
use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::json;

/// Request-scoped error returned as `{ok:false,error:{kind,message,request_id}}`.
#[derive(Debug, Clone)]
pub struct WebError {
    pub status: StatusCode,
    pub kind: String,
    pub message: String,
    pub request_id: String,
}

impl WebError {
    /// Create an error with a fresh request id.
    pub fn new(status: StatusCode, kind: impl Into<String>, message: impl Into<String>) -> Self {
        let mut bytes = [0u8; 8];
        OsRng.fill_bytes(&mut bytes);
        let mut request_id = String::with_capacity(16);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut request_id, "{byte:02x}");
        }
        Self {
            status,
            kind: kind.into(),
            message: message.into(),
            request_id,
        }
    }

    /// Map a daemon RPC error into an HTTP error without leaking internals.
    pub fn from_rpc(error: RpcError) -> Self {
        let kind = error
            .kind()
            .unwrap_or(if error.code == error_codes::INVALID_PARAMS {
                "INVALID_PARAMS"
            } else if error.code == error_codes::METHOD_NOT_FOUND {
                "METHOD_NOT_FOUND"
            } else {
                "INTERNAL"
            })
            .to_string();
        let status = status_for_kind(&kind);
        let message = if status == StatusCode::INTERNAL_SERVER_ERROR && kind == "INTERNAL" {
            "internal daemon error".to_string()
        } else {
            error.message
        };
        Self::new(status, kind, message)
    }
}

fn status_for_kind(kind: &str) -> StatusCode {
    match kind {
        "UNAUTHENTICATED" | "INVALID_TOKEN" => StatusCode::UNAUTHORIZED,
        "NOT_FOUND" | "METHOD_NOT_FOUND" => StatusCode::NOT_FOUND,
        "INVALID_PARAMS" | "INVALID_ARGUMENT" | "PARSE_ERROR" => StatusCode::BAD_REQUEST,
        "ALREADY_EXISTS"
        | "VAULT_ALREADY_EXISTS"
        | "VAULT_MOUNTED"
        | "MOUNT_POINT_BUSY"
        | "VAULT_ID_MISMATCH" => StatusCode::CONFLICT,
        "MOUNT_DRIVER_MISSING" | "UNSUPPORTED" => StatusCode::NOT_IMPLEMENTED,
        "INTERNAL" => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_REQUEST,
    }
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        let body = json!({
            "ok": false,
            "error": {
                "kind": self.kind,
                "message": self.message,
                "request_id": self.request_id,
            }
        });
        (self.status, Json(body)).into_response()
    }
}
