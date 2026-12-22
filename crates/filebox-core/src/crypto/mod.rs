//! Cryptographic primitives and key hierarchy.

pub mod aead;
pub mod kdf;
pub mod key_export;
pub mod mac;
pub mod master_key;
pub mod siv;
pub mod wrap;

pub use kdf::KdfParams;
pub use key_export::{export_key, export_key_with_kdf, import_key, ImportedKey, KeyProtection};
pub use mac::{hmac_sha256_16, verify_mac_16};
pub use master_key::{MasterKey, Subkeys};
pub use wrap::{unwrap_master_key, wrap_master_key, WrappedKey};
