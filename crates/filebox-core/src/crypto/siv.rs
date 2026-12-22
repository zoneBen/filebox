//! Deterministic AES-256-SIV for file names.
//!
//! The encrypted name is deterministic for a given `(name_key, dir_id, name)`,
//! enabling O(1) name lookup. `dir_id` is bound as associated data so an entry
//! cannot be moved to a different directory.

use aes_siv::aead::{Aead, KeyInit, Payload};
use aes_siv::{Aes256SivAead, Nonce};

use crate::constants::{NAME_KEY_LEN, SIV_TAG_LEN};
use crate::error::{Error, Result};

/// Fixed all-zero 16-byte nonce: AES-SIV is deterministic and the directory
/// binding is carried in the associated data (`dir_id`).
const SIV_FIXED_NONCE: [u8; 16] = [0u8; 16];

/// Encrypt a name with AES-256-SIV bound to `dir_id`.
///
/// Returns `plaintext.len() + 16` bytes.
pub fn encrypt_name_raw(
    name_key: &[u8; NAME_KEY_LEN],
    dir_id: &[u8; 16],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    if plaintext.is_empty() {
        return Err(Error::InvalidName("name must not be empty"));
    }
    let cipher = Aes256SivAead::new_from_slice(name_key)
        .map_err(|_| Error::Crypto("invalid AES-256-SIV key length"))?;
    let nonce = Nonce::from_slice(&SIV_FIXED_NONCE);
    cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: dir_id,
            },
        )
        .map_err(|_| Error::Crypto("AES-256-SIV encryption failed"))
}

/// Decrypt a raw SIV name ciphertext using `dir_id` as associated data.
pub fn decrypt_name_raw(
    name_key: &[u8; NAME_KEY_LEN],
    dir_id: &[u8; 16],
    ciphertext: &[u8],
) -> Result<Vec<u8>> {
    if ciphertext.len() <= SIV_TAG_LEN {
        return Err(Error::CorruptFile("encrypted name too short"));
    }
    let cipher = Aes256SivAead::new_from_slice(name_key)
        .map_err(|_| Error::Crypto("invalid AES-256-SIV key length"))?;
    let nonce = Nonce::from_slice(&SIV_FIXED_NONCE);
    let plaintext = cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext,
                aad: dir_id,
            },
        )
        .map_err(|_| Error::CorruptFile("name authentication failed"))?;
    if plaintext.is_empty() {
        return Err(Error::CorruptFile("decrypted name is empty"));
    }
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_ad_bound() {
        let key = [0x42u8; 64];
        let dir = [0x11u8; 16];
        let ct1 = encrypt_name_raw(&key, &dir, b"report.pdf").unwrap();
        let ct2 = encrypt_name_raw(&key, &dir, b"report.pdf").unwrap();
        assert_eq!(ct1, ct2);
        assert_eq!(ct1.len(), b"report.pdf".len() + 16);
        assert_eq!(decrypt_name_raw(&key, &dir, &ct1).unwrap(), b"report.pdf");

        // Wrong directory id fails authentication.
        assert!(decrypt_name_raw(&key, &[0x22u8; 16], &ct1).is_err());
        // Wrong key fails authentication.
        assert!(decrypt_name_raw(&[0x43u8; 64], &dir, &ct1).is_err());
        // Tampering fails.
        let mut bad = ct1.clone();
        bad[0] ^= 0x01;
        assert!(decrypt_name_raw(&key, &dir, &bad).is_err());
        // Different plaintext yields different ciphertext.
        assert_ne!(ct1, encrypt_name_raw(&key, &dir, b"report.pdfx").unwrap());
    }

    #[test]
    fn rejects_empty_and_short_inputs() {
        let key = [0u8; 64];
        let dir = [0u8; 16];
        assert!(matches!(
            encrypt_name_raw(&key, &dir, b""),
            Err(Error::InvalidName(_))
        ));
        assert!(decrypt_name_raw(&key, &dir, &[]).is_err());
        assert!(decrypt_name_raw(&key, &dir, &[0u8; 16]).is_err());
    }
}
