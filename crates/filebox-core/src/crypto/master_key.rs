//! Master key and HKDF-derived subkeys.

use std::fmt;

use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::constants::{
    HKDF_INFO_CONTENT, HKDF_INFO_MAC, HKDF_INFO_META, HKDF_INFO_NAME, KEY_LEN, NAME_KEY_LEN,
};
use crate::error::{Error, Result};

/// 256-bit random vault master key.
///
/// Zeroized on drop. Never implements `Clone` or reveals itself via `Debug`.
pub struct MasterKey(Zeroizing<[u8; KEY_LEN]>);

impl MasterKey {
    /// Generate a fresh random master key from the OS CSPRNG.
    pub fn generate() -> Self {
        let mut bytes = [0u8; KEY_LEN];
        OsRng.fill_bytes(&mut bytes);
        Self(Zeroizing::new(bytes))
    }

    /// Construct from raw bytes (used by unwrap/import).
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Borrow raw key bytes. Crate-internal only; callers must not log/copy.
    pub(crate) fn expose(&self) -> &[u8; KEY_LEN] {
        &self.0
    }

    /// Derive the four purpose-specific subkeys using HKDF-SHA256.
    ///
    /// Salt is the raw 16-byte vault ID; info labels domain-separate each key.
    pub fn derive_subkeys(&self, vault_id: &[u8; 16]) -> Result<Subkeys> {
        let hkdf = Hkdf::<Sha256>::new(Some(vault_id), self.expose());
        let mut content = [0u8; KEY_LEN];
        let mut name = [0u8; NAME_KEY_LEN];
        let mut mac = [0u8; KEY_LEN];
        let mut meta = [0u8; KEY_LEN];

        hkdf.expand(HKDF_INFO_CONTENT, &mut content)
            .map_err(|_| Error::Crypto("HKDF expand failed for content key"))?;
        hkdf.expand(HKDF_INFO_NAME, &mut name)
            .map_err(|_| Error::Crypto("HKDF expand failed for name key"))?;
        hkdf.expand(HKDF_INFO_MAC, &mut mac)
            .map_err(|_| Error::Crypto("HKDF expand failed for MAC key"))?;
        hkdf.expand(HKDF_INFO_META, &mut meta)
            .map_err(|_| Error::Crypto("HKDF expand failed for metadata key"))?;

        Ok(Subkeys {
            content: Zeroizing::new(content),
            name: Zeroizing::new(name),
            mac: Zeroizing::new(mac),
            meta: Zeroizing::new(meta),
        })
    }
}

impl fmt::Debug for MasterKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterKey(<redacted>)")
    }
}

/// Purpose-specific subkeys derived from the vault master key.
///
/// Zeroized on drop; `Debug` is redacted.
pub struct Subkeys {
    content: Zeroizing<[u8; KEY_LEN]>,
    name: Zeroizing<[u8; NAME_KEY_LEN]>,
    mac: Zeroizing<[u8; KEY_LEN]>,
    meta: Zeroizing<[u8; KEY_LEN]>,
}

impl Subkeys {
    /// AES-256-GCM key for file chunk content.
    pub fn content_key(&self) -> &[u8; KEY_LEN] {
        &self.content
    }

    /// AES-256-SIV key (64 bytes) for deterministic file name encryption.
    pub fn name_key(&self) -> &[u8; NAME_KEY_LEN] {
        &self.name
    }

    /// HMAC-SHA256 key for file headers and directory metadata.
    pub fn mac_key(&self) -> &[u8; KEY_LEN] {
        &self.mac
    }

    /// Reserved key for future metadata encryption.
    pub fn meta_key(&self) -> &[u8; KEY_LEN] {
        &self.meta
    }
}

impl fmt::Debug for Subkeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Subkeys(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derive_is_deterministic_and_purpose_separated() {
        let master = MasterKey::from_bytes([7u8; 32]);
        let id = [9u8; 16];
        let a = master.derive_subkeys(&id).unwrap();
        let b = master.derive_subkeys(&id).unwrap();
        assert_eq!(a.content_key(), b.content_key());
        assert_eq!(a.name_key(), b.name_key());
        assert_eq!(a.mac_key(), b.mac_key());
        assert_eq!(a.meta_key(), b.meta_key());
        // Different purposes produce different keys.
        assert_ne!(a.content_key(), a.mac_key());
        assert_ne!(a.mac_key(), a.meta_key());
        // First 32 bytes of name key are not the content key.
        assert_ne!(&a.name_key()[..32], a.content_key());
    }

    #[test]
    fn different_vault_ids_produce_different_subkeys() {
        let master = MasterKey::from_bytes([7u8; 32]);
        let a = master.derive_subkeys(&[1u8; 16]).unwrap();
        let b = master.derive_subkeys(&[2u8; 16]).unwrap();
        assert_ne!(a.content_key(), b.content_key());
        assert_ne!(a.name_key(), b.name_key());
        assert_ne!(a.mac_key(), b.mac_key());
    }

    #[test]
    fn debug_is_redacted() {
        let master = MasterKey::from_bytes([0xAB; 32]);
        assert_eq!(format!("{master:?}"), "MasterKey(<redacted>)");
        let sub = master.derive_subkeys(&[0u8; 16]).unwrap();
        assert_eq!(format!("{sub:?}"), "Subkeys(<redacted>)");
    }
}
