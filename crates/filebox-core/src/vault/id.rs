//! 16-byte vault identifier, serialized as lowercase hex.

use std::fmt;

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::encoding::{hex_decode, hex_encode};
use crate::error::{Error, Result};

/// Opaque 128-bit vault identifier.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct VaultId([u8; 16]);

impl VaultId {
    /// Generate a fresh random vault identifier.
    pub fn generate() -> Self {
        let mut bytes = [0u8; 16];
        OsRng.fill_bytes(&mut bytes);
        Self(bytes)
    }

    /// Construct from raw bytes.
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Borrow raw bytes.
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Lowercase hex representation (32 characters).
    pub fn to_hex(&self) -> String {
        hex_encode(&self.0)
    }

    /// Parse from a 32-character hex string.
    pub fn from_hex(s: &str) -> Result<Self> {
        let bytes =
            hex_decode(s).map_err(|_| Error::InvalidConfig("vault_id must be valid hex"))?;
        let arr: [u8; 16] = bytes
            .as_slice()
            .try_into()
            .map_err(|_| Error::InvalidConfig("vault_id must be 16 bytes"))?;
        Ok(Self(arr))
    }
}

impl fmt::Debug for VaultId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VaultId({})", self.to_hex())
    }
}

impl fmt::Display for VaultId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for VaultId {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for VaultId {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        VaultId::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_roundtrip_and_validation() {
        let id = VaultId::from_bytes([0xABu8; 16]);
        assert_eq!(id.to_hex(), "ab".repeat(16));
        assert_eq!(VaultId::from_hex(&id.to_hex()).unwrap(), id);
        assert!(VaultId::from_hex("abcd").is_err());
        assert!(VaultId::from_hex(&"zz".repeat(16)).is_err());
        assert_ne!(VaultId::generate(), VaultId::generate());
    }

    #[test]
    fn serde_is_hex_string() {
        let id = VaultId::from_bytes([0x01u8; 16]);
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, format!("\"{}\"", "01".repeat(16)));
        let parsed: VaultId = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, id);
        assert!(serde_json::from_str::<VaultId>("\"1234\"").is_err());
    }
}
