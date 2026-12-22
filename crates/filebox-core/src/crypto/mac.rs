//! Truncated HMAC-SHA256 for file headers and directory metadata.

use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::constants::{KEY_LEN, MAC_LEN};

type HmacSha256 = Hmac<Sha256>;

/// Compute `HMAC-SHA256(key, data)` truncated to 16 bytes.
pub fn hmac_sha256_16(key: &[u8; KEY_LEN], data: &[u8]) -> [u8; MAC_LEN] {
    let mut mac =
        <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC-SHA256 accepts any key length");
    mac.update(data);
    let full = mac.finalize().into_bytes();
    let mut out = [0u8; MAC_LEN];
    out.copy_from_slice(&full[..MAC_LEN]);
    out
}

/// Verify a 16-byte truncated HMAC in constant time.
pub fn verify_mac_16(key: &[u8; KEY_LEN], data: &[u8], tag: &[u8]) -> bool {
    if tag.len() != MAC_LEN {
        return false;
    }
    let expected = hmac_sha256_16(key, data);
    expected.ct_eq(tag).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vector_and_verification() {
        let key = [0x0Bu8; 32];
        let tag = hmac_sha256_16(&key, b"hi there");
        assert_eq!(tag.len(), 16);
        assert!(verify_mac_16(&key, b"hi there", &tag));
        assert!(!verify_mac_16(&key, b"hi there!", &tag));
        assert!(!verify_mac_16(&key, b"hi there", &tag[..15]));
        let mut bad = tag;
        bad[0] ^= 0x80;
        assert!(!verify_mac_16(&key, b"hi there", &bad));
        assert!(!verify_mac_16(&[0x0Cu8; 32], b"hi there", &tag));
    }
}
