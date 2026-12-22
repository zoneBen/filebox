//! Raw AES-256-GCM helpers used for chunk content and key wrapping.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};

use crate::constants::{KEY_LEN, NONCE_LEN};
use crate::error::{Error, Result};

/// Encrypt plaintext with AES-256-GCM; returns ciphertext || 16-byte tag.
pub fn encrypt(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|_| Error::Crypto("invalid AES-256-GCM key length"))?;
    cipher
        .encrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| Error::Crypto("AES-256-GCM encryption failed"))
}

/// Decrypt AES-256-GCM ciphertext (ciphertext || tag); authenticates `aad`.
pub fn decrypt(
    key: &[u8; KEY_LEN],
    nonce: &[u8; NONCE_LEN],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|_| Error::Crypto("invalid AES-256-GCM key length"))?;
    cipher
        .decrypt(
            Nonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad,
            },
        )
        .map_err(|_| Error::CorruptFile("authentication failed"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_tag_length() {
        let key = [3u8; 32];
        let nonce = [4u8; 12];
        let ct = encrypt(&key, &nonce, b"aad", b"hello world").unwrap();
        assert_eq!(ct.len(), 11 + 16);
        assert_eq!(decrypt(&key, &nonce, b"aad", &ct).unwrap(), b"hello world");
    }

    #[test]
    fn tampering_fails_authentication() {
        let key = [3u8; 32];
        let nonce = [4u8; 12];
        let mut ct = encrypt(&key, &nonce, b"aad", b"data").unwrap();
        ct[0] ^= 1;
        assert!(matches!(
            decrypt(&key, &nonce, b"aad", &ct),
            Err(Error::CorruptFile(_))
        ));

        let ct = encrypt(&key, &nonce, b"aad", b"data").unwrap();
        assert!(decrypt(&key, &nonce, b"other-aad", &ct).is_err());
        assert!(decrypt(&[5u8; 32], &nonce, b"aad", &ct).is_err());
        assert!(decrypt(&key, &[9u8; 12], b"aad", &ct).is_err());
    }
}
