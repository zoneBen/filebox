//! Error type for `filebox-core`.

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// All errors produced by the core crate.
///
/// Messages never include key material, passwords, or plaintext names.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Password is wrong, or the vault configuration / root metadata is corrupt.
    ///
    /// Kept intentionally indistinguishable to avoid leaking which check failed.
    #[error("invalid password or corrupt vault configuration")]
    InvalidPasswordOrCorruptConfig,

    /// A cryptographic primitive failed unexpectedly (should not happen for
    /// well-formed inputs).
    #[error("cryptographic operation failed: {0}")]
    Crypto(&'static str),

    /// Ciphertext structure failed validation or authentication.
    #[error("corrupt encrypted data: {0}")]
    CorruptFile(&'static str),

    /// Recovery key file is malformed or failed validation.
    #[error("invalid key file: {0}")]
    InvalidKeyFile(&'static str),

    /// Recovery key file could not be decrypted (wrong passphrase or tampering).
    #[error("wrong passphrase or corrupted key file")]
    KeyFileDecryptFailed,

    /// Recovery key belongs to a different vault than the target storage.
    #[error("recovery key does not match the target vault")]
    KeyFileVaultMismatch,

    /// Plaintext name exceeds the maximum encodable length.
    #[error("name too long: {len} bytes (max {max})")]
    NameTooLong { len: usize, max: usize },

    /// Plaintext name is not valid in the FileBox namespace.
    #[error("invalid name: {0}")]
    InvalidName(&'static str),

    /// Vault configuration is malformed, unsupported, or violates constraints.
    #[error("invalid vault configuration: {0}")]
    InvalidConfig(&'static str),

    /// No vault configuration exists at the target directory.
    #[error("vault not found at the target directory")]
    VaultNotFound,

    /// A vault (or conflicting hidden metadata) already exists at the target.
    #[error("vault already exists")]
    VaultAlreadyExists,

    /// Caller-supplied argument is invalid (empty password, bad path, ...).
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),

    /// Plaintext relative path is malformed.
    #[error("invalid path: {0}")]
    InvalidPath(&'static str),

    /// Requested entry does not exist.
    #[error("not found")]
    NotFound,

    /// Entry already exists.
    #[error("already exists")]
    AlreadyExists,

    /// Path component is not a directory.
    #[error("not a directory")]
    NotADirectory,

    /// Expected a file but found a directory.
    #[error("is a directory")]
    IsADirectory,

    /// Directory cannot be removed because it is not empty.
    #[error("directory not empty")]
    DirectoryNotEmpty,

    /// Operation requires read or write access the handle does not have.
    #[error("permission denied: {0}")]
    PermissionDenied(&'static str),

    /// Feature/entry type is not supported in format v1.
    #[error("unsupported: {0}")]
    Unsupported(&'static str),

    /// File exceeds the format's maximum supported plaintext size.
    #[error("file too large for the FileBox format")]
    FileTooLarge,

    /// Filesystem I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON (de)serialization error.
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
}
