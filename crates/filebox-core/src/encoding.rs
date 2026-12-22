//! Base64URL and hex helpers.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::{Deserialize, Deserializer, Serializer};

use crate::error::{Error, Result};

/// Encode bytes as base64url without padding.
pub fn b64_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Decode a base64url string without padding.
pub fn b64_decode(s: &str) -> Result<Vec<u8>> {
    URL_SAFE_NO_PAD
        .decode(s.as_bytes())
        .map_err(|_| Error::InvalidConfig("invalid base64url encoding"))
}

/// Decode a base64url string expecting an exact byte length.
pub fn b64_decode_exact<const N: usize>(s: &str, what: &'static str) -> Result<[u8; N]> {
    let bytes = URL_SAFE_NO_PAD
        .decode(s.as_bytes())
        .map_err(|_| Error::InvalidKeyFile(what))?;
    bytes.try_into().map_err(|_| Error::InvalidKeyFile(what))
}

/// Encode bytes as lowercase hexadecimal.
pub fn hex_encode(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

/// Decode a hexadecimal string.
pub fn hex_decode(s: &str) -> Result<Vec<u8>> {
    hex::decode(s).map_err(|_| Error::InvalidConfig("invalid hex encoding"))
}

/// Serde helper for `Vec<u8>` encoded as base64url.
pub mod b64 {
    use super::*;

    pub fn serialize<S>(bytes: &[u8], serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&b64_encode(bytes))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> std::result::Result<Vec<u8>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        b64_decode(&s).map_err(serde::de::Error::custom)
    }
}
