//! Daemon error model and mapping to JSON-RPC errors.

use filebox_ipc::protocol::{error_codes, RpcError};
use thiserror::Error;

/// Internal daemon errors converted to RPC errors at the handler boundary.
#[derive(Debug, Error)]
pub enum DaemonError {
    #[error("invalid params: {0}")]
    InvalidParams(String),
    #[error("unknown method: {0}")]
    UnknownMethod(String),
    #[error("{kind}: {message}")]
    Business { kind: &'static str, message: String },
    #[error("core error: {0}")]
    Core(#[from] filebox_core::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("configuration error: {0}")]
    Config(String),
    #[error("mount error: {0}")]
    Mount(String),
    #[error("internal error: {0}")]
    Internal(String),
}

impl DaemonError {
    /// Construct an application business error.
    pub fn business(kind: &'static str, message: impl Into<String>) -> Self {
        Self::Business {
            kind,
            message: message.into(),
        }
    }

    /// Convert to the JSON-RPC error object returned to clients.
    pub fn to_rpc_error(&self) -> RpcError {
        match self {
            DaemonError::InvalidParams(message) => RpcError::with_kind(
                error_codes::INVALID_PARAMS,
                message.clone(),
                "INVALID_PARAMS",
            ),
            DaemonError::UnknownMethod(method) => RpcError::with_kind(
                error_codes::METHOD_NOT_FOUND,
                format!("unknown method: {method}"),
                "METHOD_NOT_FOUND",
            ),
            DaemonError::Business { kind, message } => {
                RpcError::with_kind(error_codes::SERVER_ERROR, message.clone(), kind)
            }
            DaemonError::Core(err) => core_error_to_rpc(err),
            DaemonError::Io(_) => RpcError::with_kind(
                error_codes::SERVER_ERROR,
                "I/O operation failed",
                "IO_ERROR",
            ),
            DaemonError::Config(_) => RpcError::with_kind(
                error_codes::SERVER_ERROR,
                "configuration error",
                "INVALID_CONFIG",
            ),
            DaemonError::Mount(message) => {
                RpcError::with_kind(error_codes::SERVER_ERROR, message.clone(), "MOUNT_FAILED")
            }
            DaemonError::Internal(message) => {
                tracing::error!(error = %message, "internal daemon error");
                RpcError::with_kind(error_codes::INTERNAL_ERROR, "internal error", "INTERNAL")
            }
        }
    }
}

fn core_error_to_rpc(err: &filebox_core::Error) -> RpcError {
    use filebox_core::Error as CoreError;
    match err {
        CoreError::InvalidPasswordOrCorruptConfig => RpcError::with_kind(
            error_codes::SERVER_ERROR,
            "invalid password or corrupt vault configuration",
            "INVALID_PASSWORD",
        ),
        CoreError::VaultNotFound | CoreError::NotFound => {
            RpcError::with_kind(error_codes::SERVER_ERROR, "not found", "NOT_FOUND")
        }
        CoreError::VaultAlreadyExists | CoreError::AlreadyExists => RpcError::with_kind(
            error_codes::SERVER_ERROR,
            "already exists",
            "ALREADY_EXISTS",
        ),
        CoreError::NameTooLong { .. } => {
            RpcError::with_kind(error_codes::SERVER_ERROR, "name too long", "NAME_TOO_LONG")
        }
        CoreError::InvalidName(_) | CoreError::InvalidPath(_) | CoreError::InvalidArgument(_) => {
            RpcError::with_kind(
                error_codes::INVALID_PARAMS,
                "invalid argument",
                "INVALID_ARGUMENT",
            )
        }
        CoreError::InvalidKeyFile(_)
        | CoreError::KeyFileDecryptFailed
        | CoreError::KeyFileVaultMismatch => RpcError::with_kind(
            error_codes::SERVER_ERROR,
            "invalid recovery key file",
            "KEY_FILE_INVALID",
        ),
        CoreError::InvalidConfig(_) => RpcError::with_kind(
            error_codes::SERVER_ERROR,
            "invalid vault configuration",
            "INVALID_CONFIG",
        ),
        CoreError::CorruptFile(_) | CoreError::Crypto(_) | CoreError::Json(_) => {
            RpcError::with_kind(error_codes::SERVER_ERROR, "corrupt data", "CORRUPT")
        }
        CoreError::Unsupported(_) => RpcError::with_kind(
            error_codes::SERVER_ERROR,
            "unsupported operation",
            "UNSUPPORTED",
        ),
        CoreError::FileTooLarge => RpcError::with_kind(
            error_codes::SERVER_ERROR,
            "file too large",
            "FILE_TOO_LARGE",
        ),
        CoreError::NotADirectory
        | CoreError::IsADirectory
        | CoreError::DirectoryNotEmpty
        | CoreError::PermissionDenied(_) => RpcError::with_kind(
            error_codes::SERVER_ERROR,
            err.to_string(),
            "OPERATION_FAILED",
        ),
        CoreError::Io(_) => RpcError::with_kind(
            error_codes::SERVER_ERROR,
            "I/O operation failed",
            "IO_ERROR",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_errors_to_rpc_codes_and_kinds() {
        let error =
            DaemonError::Core(filebox_core::Error::InvalidPasswordOrCorruptConfig).to_rpc_error();
        assert_eq!(error.code, error_codes::SERVER_ERROR);
        assert_eq!(error.kind(), Some("INVALID_PASSWORD"));

        let error = DaemonError::UnknownMethod("x".into()).to_rpc_error();
        assert_eq!(error.code, error_codes::METHOD_NOT_FOUND);

        let error = DaemonError::InvalidParams("bad".into()).to_rpc_error();
        assert_eq!(error.code, error_codes::INVALID_PARAMS);
        assert_eq!(error.kind(), Some("INVALID_PARAMS"));

        let error = DaemonError::business("VAULT_LOCKED", "locked").to_rpc_error();
        assert_eq!(error.code, error_codes::SERVER_ERROR);
        assert_eq!(error.kind(), Some("VAULT_LOCKED"));

        assert_eq!(
            DaemonError::Io(std::io::Error::other("x"))
                .to_rpc_error()
                .kind(),
            Some("IO_ERROR")
        );
    }
}
