//! Per-directory metadata file `.filebox-dir` (40 bytes).

use rand::rngs::OsRng;
use rand::RngCore;

use crate::constants::{
    DIR_FORMAT_VERSION, DIR_MAGIC, DIR_META_LEN, DIR_META_PREFIX_LEN, KEY_LEN, MAC_LEN,
};
use crate::crypto::mac::{hmac_sha256_16, verify_mac_16};
use crate::error::{Error, Result};

/// Parsed directory metadata: binds encrypted names to a parent directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirMeta {
    dir_id: [u8; 16],
}

impl DirMeta {
    /// The random 16-byte directory identifier used as name-encryption AD.
    pub fn dir_id(&self) -> &[u8; 16] {
        &self.dir_id
    }
}

/// Generate a fresh random 16-byte directory ID.
pub fn random_dir_id() -> [u8; 16] {
    let mut dir_id = [0u8; 16];
    OsRng.fill_bytes(&mut dir_id);
    dir_id
}

/// Encode directory metadata:
/// `"FBD1" || version(1) || flags(1) || reserved(2) || dir_id(16) || mac(16)`.
pub fn encode_dir_meta(mac_key: &[u8; KEY_LEN], dir_id: &[u8; 16]) -> [u8; DIR_META_LEN] {
    let mut out = [0u8; DIR_META_LEN];
    out[..4].copy_from_slice(&DIR_MAGIC);
    out[4] = DIR_FORMAT_VERSION;
    out[5] = 0; // flags
    out[6] = 0; // reserved
    out[7] = 0;
    out[8..24].copy_from_slice(dir_id);
    let mac = hmac_sha256_16(mac_key, &out[..DIR_META_PREFIX_LEN]);
    out[DIR_META_PREFIX_LEN..DIR_META_PREFIX_LEN + MAC_LEN].copy_from_slice(&mac);
    out
}

/// Generate a random `dir_id` and return `(encoded_bytes, DirMeta)`.
pub fn generate_dir_meta(mac_key: &[u8; KEY_LEN]) -> ([u8; DIR_META_LEN], DirMeta) {
    let dir_id = random_dir_id();
    (encode_dir_meta(mac_key, &dir_id), DirMeta { dir_id })
}

/// Parse and authenticate a `.filebox-dir` file's bytes.
pub fn parse_dir_meta(mac_key: &[u8; KEY_LEN], bytes: &[u8]) -> Result<DirMeta> {
    if bytes.len() != DIR_META_LEN {
        return Err(Error::CorruptFile("directory metadata must be 40 bytes"));
    }
    if bytes[..4] != DIR_MAGIC {
        return Err(Error::CorruptFile("invalid directory metadata magic"));
    }
    if bytes[4] != DIR_FORMAT_VERSION {
        return Err(Error::CorruptFile("unsupported directory metadata version"));
    }
    if bytes[5] != 0 {
        return Err(Error::CorruptFile("unsupported directory metadata flags"));
    }
    if bytes[6] != 0 || bytes[7] != 0 {
        return Err(Error::CorruptFile(
            "non-zero reserved directory metadata bytes",
        ));
    }
    let tag = &bytes[DIR_META_PREFIX_LEN..DIR_META_PREFIX_LEN + MAC_LEN];
    if !verify_mac_16(mac_key, &bytes[..DIR_META_PREFIX_LEN], tag) {
        return Err(Error::CorruptFile(
            "directory metadata MAC verification failed",
        ));
    }
    let mut dir_id = [0u8; 16];
    dir_id.copy_from_slice(&bytes[8..24]);
    Ok(DirMeta { dir_id })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC_KEY: [u8; 32] = [0x12u8; 32];
    const DIR_ID: [u8; 16] = [0x34u8; 16];

    #[test]
    fn encode_parse_layout() {
        let bytes = encode_dir_meta(&MAC_KEY, &DIR_ID);
        assert_eq!(bytes.len(), 40);
        assert_eq!(&bytes[..4], b"FBD1");
        assert_eq!(bytes[4], 1);
        assert_eq!(&bytes[5..8], &[0, 0, 0]);
        assert_eq!(&bytes[8..24], &DIR_ID);
        assert_eq!(&bytes[24..], &hmac_sha256_16(&MAC_KEY, &bytes[..24]));

        let parsed = parse_dir_meta(&MAC_KEY, &bytes).unwrap();
        assert_eq!(parsed.dir_id(), &DIR_ID);
    }

    #[test]
    fn rejects_tampering_and_bad_headers() {
        let bytes = encode_dir_meta(&MAC_KEY, &DIR_ID);
        assert!(parse_dir_meta(&MAC_KEY, &bytes[..39]).is_err());
        assert!(parse_dir_meta(&[0u8; 32], &bytes).is_err());
        for idx in [0usize, 4, 5, 6, 7, 8, 23, 24, 39] {
            let mut bad = bytes;
            bad[idx] ^= 0x01;
            assert!(parse_dir_meta(&MAC_KEY, &bad).is_err(), "index {idx}");
        }
    }

    #[test]
    fn generated_meta_roundtrips_and_is_random() {
        let (bytes_a, meta_a) = generate_dir_meta(&MAC_KEY);
        let (bytes_b, meta_b) = generate_dir_meta(&MAC_KEY);
        assert_ne!(meta_a.dir_id(), meta_b.dir_id());
        assert_ne!(bytes_a, bytes_b);
        assert_eq!(parse_dir_meta(&MAC_KEY, &bytes_a).unwrap(), meta_a);
        assert_eq!(parse_dir_meta(&MAC_KEY, &bytes_b).unwrap(), meta_b);
    }
}
