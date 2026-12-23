//! Format constants shared across the crate.
//!
//! Any change to these values must bump the corresponding format version and
//! update `docs/03-crypto-format.md` plus the golden vectors in `fixtures/`.

/// File content header magic (4 bytes ASCII, format v2).
pub const FILE_MAGIC: [u8; 4] = *b"FBX2";
/// Legacy file content header magic (format v1, read/upgrade compatibility).
pub const LEGACY_FILE_MAGIC: [u8; 4] = *b"FBX1";
/// Directory metadata magic (4 bytes ASCII).
pub const DIR_MAGIC: [u8; 4] = *b"FBD1";
/// Directory metadata schema version (unchanged from v1).
pub const DIR_FORMAT_VERSION: u8 = 0x01;

/// Current file format version (v2 nonce binds chunk_index and file_id).
pub const FORMAT_VERSION: u8 = 0x02;
/// Legacy file format version (v1 32-bit seq nonce; read/upgrade only).
pub const LEGACY_FORMAT_VERSION: u8 = 0x01;
/// Current vault configuration (`vault.json`) schema version.
pub const VAULT_CONFIG_VERSION: u8 = 1;
/// Vault configuration `format` identifier.
pub const VAULT_FORMAT: &str = "filebox-vault";
/// Recovery key file `format` identifier.
pub const KEY_FILE_FORMAT: &str = "filebox-key";
/// Recovery key file schema version.
pub const KEY_FILE_VERSION: u8 = 1;

/// Default log2 of the chunk size (4096 bytes).
pub const DEFAULT_CHUNK_EXP: u8 = 12;
/// Default plaintext chunk size in bytes (4 KiB).
pub const DEFAULT_CHUNK_SIZE: usize = 1 << DEFAULT_CHUNK_EXP;
/// Maximum allowed plaintext chunk size in v1.
pub const MAX_CHUNK_SIZE: usize = DEFAULT_CHUNK_SIZE;

/// Fixed file header length in bytes.
pub const FILE_HEADER_LEN: usize = 40;
/// Header prefix covered by the header MAC (and bound into chunk AAD).
pub const HEADER_PREFIX_LEN: usize = 24;
/// Truncated HMAC-SHA256 length used for header / dir-meta MACs.
pub const MAC_LEN: usize = 16;
/// AES-GCM authentication tag length.
pub const TAG_LEN: usize = 16;
/// Per-chunk random `nonce_seq` prefix length.
pub const NONCE_SEQ_LEN: usize = 4;
/// Nonce length for AES-256-GCM.
pub const NONCE_LEN: usize = 12;
/// Directory metadata length in bytes.
pub const DIR_META_LEN: usize = 40;
/// Directory metadata prefix covered by MAC.
pub const DIR_META_PREFIX_LEN: usize = 24;
/// Name of the per-directory metadata file.
pub const DIR_META_FILE: &str = ".filebox-dir";
/// Name of the hidden vault bookkeeping directory.
pub const VAULT_DIR: &str = ".filebox";
/// Vault configuration file name inside [`VAULT_DIR`].
pub const VAULT_CONFIG_FILE: &str = "vault.json";

/// Per-chunk storage overhead: 4-byte `nonce_seq` + 16-byte GCM tag.
pub const CHUNK_OVERHEAD: usize = NONCE_SEQ_LEN + TAG_LEN;
/// Stored size of a full (4096-byte plaintext) chunk: 4 + 4096 + 16.
pub const FULL_CHUNK_CIPHERTEXT_LEN: usize = CHUNK_OVERHEAD + DEFAULT_CHUNK_SIZE;
/// Minimum stored size of a non-empty final chunk (1-byte plaintext + overhead).
pub const MIN_CHUNK_CIPHERTEXT_LEN: usize = CHUNK_OVERHEAD + 1;

/// Maximum chunk index (u32 range).
pub const MAX_CHUNK_INDEX: u64 = u32::MAX as u64;
/// Maximum plaintext file size: 2^32 chunks * 4096 bytes = 16 TiB.
pub const MAX_PLAINTEXT_SIZE: u64 = (MAX_CHUNK_INDEX + 1) * DEFAULT_CHUNK_SIZE as u64;

/// Maximum plaintext file name length in bytes (UTF-8).
///
/// Derived from the 255-byte filesystem limit:
/// `base64url(1 + len + 16) <= 255` -> `len <= 174`.
pub const MAX_NAME_PLAINTEXT_LEN: usize = 174;
/// Maximum encoded (ciphertext) file name length allowed on disk.
pub const MAX_NAME_ENCODED_LEN: usize = 255;
/// First byte of an encoded name (format version tag).
pub const NAME_VERSION: u8 = 0x01;

/// KDF identifier stored in config/key files.
pub const KDF_ALGORITHM: &str = "argon2id";
/// Wrap algorithm identifier stored in config/key files.
pub const WRAP_ALGORITHM: &str = "aes-256-gcm";

/// Default Argon2id memory cost in KiB (64 MiB).
pub const DEFAULT_KDF_M_COST_KIB: u32 = 65_536;
/// Default Argon2id iterations.
pub const DEFAULT_KDF_T_COST: u32 = 3;
/// Default Argon2id parallelism.
pub const DEFAULT_KDF_P_COST: u32 = 1;
/// Argon2 salt length in bytes.
pub const KDF_SALT_LEN: usize = 16;
/// Master key length in bytes.
pub const KEY_LEN: usize = 32;
/// Keyed-name (AES-256-SIV) key length in bytes.
pub const NAME_KEY_LEN: usize = 64;
/// AES-SIV synthetic IV / tag length.
pub const SIV_TAG_LEN: usize = 16;
/// AES-256-GCM nonce length for key wrapping.
pub const WRAP_NONCE_LEN: usize = 12;
/// Wrapped master key ciphertext length: 32-byte key + 16-byte tag.
pub const WRAPPED_KEY_LEN: usize = KEY_LEN + TAG_LEN;

/// HKDF info label for content encryption key.
pub const HKDF_INFO_CONTENT: &[u8] = b"filebox/v1/content";
/// HKDF info label for file name encryption key.
pub const HKDF_INFO_NAME: &[u8] = b"filebox/v1/name";
/// HKDF info label for MAC key.
pub const HKDF_INFO_MAC: &[u8] = b"filebox/v1/mac";
/// HKDF info label for reserved metadata key.
pub const HKDF_INFO_META: &[u8] = b"filebox/v1/meta";

/// AAD prefix for passphrase-protected recovery key wrapping.
pub const KEY_EXPORT_AAD_PREFIX: &[u8] = b"filebox-key";
/// Domain separation prefix for recovery key checksum.
pub const KEY_EXPORT_CHECKSUM_PREFIX: &[u8] = b"filebox-key\0";
/// Recovery key checksum length (truncated SHA-256).
pub const KEY_EXPORT_CHECKSUM_LEN: usize = 16;

/// Reserved names that must never be created/looked up through the VFS.
pub const RESERVED_NAMES: [&str; 2] = [VAULT_DIR, DIR_META_FILE];
