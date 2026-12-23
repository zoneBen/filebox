//! Per-chunk ciphertext layout: `nonce_seq(4B) || ciphertext || tag(16B)`.
//!
//! - Format v2 nonce: `file_id[0..4] || chunk_index (u32 BE) || nonce_seq (u32 BE)`.
//!   Binding `chunk_index` removes cross-chunk nonce collisions for large files,
//!   and each rewrite picks a fresh random `nonce_seq` for that chunk.
//! - Format v1 nonce (legacy read/upgrade only):
//!   `file_id[0..8] || nonce_seq (u32 BE)`.

use rand::rngs::OsRng;
use rand::RngCore;

use crate::constants::{
    CHUNK_OVERHEAD, DEFAULT_CHUNK_SIZE, FORMAT_VERSION, FULL_CHUNK_CIPHERTEXT_LEN,
    HEADER_PREFIX_LEN, KEY_LEN, LEGACY_FORMAT_VERSION, MAX_CHUNK_SIZE, MIN_CHUNK_CIPHERTEXT_LEN,
    NONCE_LEN, NONCE_SEQ_LEN,
};
use crate::crypto::aead;
use crate::error::{Error, Result};

/// Build the v2 12-byte AES-GCM nonce:
/// `file_id[0..4] || chunk_index (u32 BE) || nonce_seq (u32 BE)`.
pub fn build_nonce(file_id: &[u8; 16], chunk_index: u32, nonce_seq: u32) -> [u8; NONCE_LEN] {
    let mut nonce = [0u8; NONCE_LEN];
    nonce[..4].copy_from_slice(&file_id[..4]);
    nonce[4..8].copy_from_slice(&chunk_index.to_be_bytes());
    nonce[8..].copy_from_slice(&nonce_seq.to_be_bytes());
    nonce
}

/// Build the legacy v1 12-byte AES-GCM nonce:
/// `file_id[0..8] || nonce_seq (u32 BE)`.
pub fn build_nonce_v1(file_id: &[u8; 16], nonce_seq: u32) -> [u8; NONCE_LEN] {
    let mut nonce = [0u8; NONCE_LEN];
    nonce[..8].copy_from_slice(&file_id[..8]);
    nonce[8..].copy_from_slice(&nonce_seq.to_be_bytes());
    nonce
}

/// Build the 32-byte chunk AAD: `header_prefix(24B) || chunk_index (u64 BE)`.
pub fn build_aad(header_prefix: &[u8; HEADER_PREFIX_LEN], chunk_index: u32) -> [u8; 32] {
    let mut aad = [0u8; 32];
    aad[..HEADER_PREFIX_LEN].copy_from_slice(header_prefix);
    aad[HEADER_PREFIX_LEN..].copy_from_slice(&(chunk_index as u64).to_be_bytes());
    aad
}

/// Generate a fresh random `nonce_seq` that differs from `previous` when given.
pub fn fresh_nonce_seq(previous: Option<u32>) -> u32 {
    let mut buf = [0u8; 4];
    loop {
        OsRng.fill_bytes(&mut buf);
        let value = u32::from_be_bytes(buf);
        if Some(value) != previous {
            return value;
        }
    }
}

/// Validate the stored byte length of a chunk.
///
/// Non-final chunks must be exactly 4116 bytes; the final chunk may be any
/// length in 21..=4116.
pub fn validate_chunk_storage_len(len: usize, is_last: bool) -> Result<()> {
    if is_last {
        if !(MIN_CHUNK_CIPHERTEXT_LEN..=FULL_CHUNK_CIPHERTEXT_LEN).contains(&len) {
            return Err(Error::CorruptFile("invalid final chunk length"));
        }
    } else if len != FULL_CHUNK_CIPHERTEXT_LEN {
        return Err(Error::CorruptFile("non-final chunk has wrong length"));
    }
    Ok(())
}

/// Encrypt one plaintext chunk (1..=4096 bytes) in the current format (v2).
///
/// The caller chooses `nonce_seq`; a fresh random value should be used for
/// every rewrite of a chunk (see [`fresh_nonce_seq`]).
pub fn encrypt_chunk(
    content_key: &[u8; KEY_LEN],
    file_id: &[u8; 16],
    header_prefix: &[u8; HEADER_PREFIX_LEN],
    chunk_index: u32,
    nonce_seq: u32,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    encrypt_chunk_version(
        FORMAT_VERSION,
        content_key,
        file_id,
        header_prefix,
        chunk_index,
        nonce_seq,
        plaintext,
    )
}

/// Encrypt one chunk using an explicit format version (1 legacy, 2 current).
pub fn encrypt_chunk_version(
    version: u8,
    content_key: &[u8; KEY_LEN],
    file_id: &[u8; 16],
    header_prefix: &[u8; HEADER_PREFIX_LEN],
    chunk_index: u32,
    nonce_seq: u32,
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    if !matches!(version, LEGACY_FORMAT_VERSION | FORMAT_VERSION) {
        return Err(Error::CorruptFile("unsupported chunk format version"));
    }
    if plaintext.is_empty() || plaintext.len() > MAX_CHUNK_SIZE {
        return Err(Error::InvalidArgument(
            "chunk plaintext must be 1..=4096 bytes",
        ));
    }
    let nonce = if version == LEGACY_FORMAT_VERSION {
        build_nonce_v1(file_id, nonce_seq)
    } else {
        build_nonce(file_id, chunk_index, nonce_seq)
    };
    let aad = build_aad(header_prefix, chunk_index);
    let ciphertext = aead::encrypt(content_key, &nonce, &aad, plaintext)?;
    let mut out = Vec::with_capacity(CHUNK_OVERHEAD + plaintext.len());
    out.extend_from_slice(&nonce_seq.to_be_bytes());
    out.extend_from_slice(&ciphertext);
    debug_assert_eq!(out.len(), plaintext.len() + CHUNK_OVERHEAD);
    Ok(out)
}

/// Decrypt and authenticate one stored chunk in the current format (v2).
pub fn decrypt_chunk(
    content_key: &[u8; KEY_LEN],
    file_id: &[u8; 16],
    header_prefix: &[u8; HEADER_PREFIX_LEN],
    chunk_index: u32,
    chunk_bytes: &[u8],
) -> Result<Vec<u8>> {
    decrypt_chunk_version(
        FORMAT_VERSION,
        content_key,
        file_id,
        header_prefix,
        chunk_index,
        chunk_bytes,
    )
}

/// Decrypt and authenticate one stored chunk using an explicit format version.
pub fn decrypt_chunk_version(
    version: u8,
    content_key: &[u8; KEY_LEN],
    file_id: &[u8; 16],
    header_prefix: &[u8; HEADER_PREFIX_LEN],
    chunk_index: u32,
    chunk_bytes: &[u8],
) -> Result<Vec<u8>> {
    if !matches!(version, LEGACY_FORMAT_VERSION | FORMAT_VERSION) {
        return Err(Error::CorruptFile("unsupported chunk format version"));
    }
    if !(MIN_CHUNK_CIPHERTEXT_LEN..=FULL_CHUNK_CIPHERTEXT_LEN).contains(&chunk_bytes.len()) {
        return Err(Error::CorruptFile("invalid chunk length"));
    }
    let seq_bytes: [u8; NONCE_SEQ_LEN] = chunk_bytes[..NONCE_SEQ_LEN]
        .try_into()
        .map_err(|_| Error::CorruptFile("missing chunk nonce_seq"))?;
    let nonce_seq = u32::from_be_bytes(seq_bytes);
    let nonce = if version == LEGACY_FORMAT_VERSION {
        build_nonce_v1(file_id, nonce_seq)
    } else {
        build_nonce(file_id, chunk_index, nonce_seq)
    };
    let aad = build_aad(header_prefix, chunk_index);
    let plaintext = aead::decrypt(content_key, &nonce, &aad, &chunk_bytes[NONCE_SEQ_LEN..])?;
    if plaintext.is_empty() || plaintext.len() > DEFAULT_CHUNK_SIZE {
        return Err(Error::CorruptFile("decrypted chunk has invalid length"));
    }
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 32] = [0x0Au8; 32];
    const FILE_ID: [u8; 16] = [0x0Bu8; 16];
    const PREFIX: [u8; 24] = [0x0Cu8; 24];

    #[test]
    fn nonce_and_aad_layout() {
        let nonce = build_nonce(&FILE_ID, 0x0A0B0C0D, 0x01020304);
        assert_eq!(nonce.len(), 12);
        assert_eq!(&nonce[..4], &FILE_ID[..4]);
        assert_eq!(&nonce[4..8], &[0x0A, 0x0B, 0x0C, 0x0D]);
        assert_eq!(&nonce[8..], &[1, 2, 3, 4]);

        // Legacy v1 nonce layout remains available for reading old files.
        assert_ne!(
            build_nonce(&FILE_ID, 0x0A0B0C0D, 0x01020304),
            build_nonce(&FILE_ID, 0x0A0B0C0E, 0x01020304),
            "different chunks must never share a nonce"
        );

        let legacy = build_nonce_v1(&FILE_ID, 0x01020304);
        assert_eq!(&legacy[..8], &FILE_ID[..8]);
        assert_eq!(&legacy[8..], &[1, 2, 3, 4]);

        let aad = build_aad(&PREFIX, 0x01020304);
        assert_eq!(aad.len(), 32);
        assert_eq!(&aad[..24], &PREFIX);
        assert_eq!(&aad[24..], &[0, 0, 0, 0, 1, 2, 3, 4]);
    }

    #[test]
    fn roundtrip_for_various_lengths() {
        for len in [1usize, 2, 100, 4095, 4096] {
            let pt = vec![0x5Au8; len];
            let ct = encrypt_chunk(&KEY, &FILE_ID, &PREFIX, 0, 42, &pt).unwrap();
            assert_eq!(ct.len(), len + 20);
            assert_eq!(&ct[..4], &42u32.to_be_bytes());
            let dec = decrypt_chunk(&KEY, &FILE_ID, &PREFIX, 0, &ct).unwrap();
            assert_eq!(dec, pt);
        }
        // Empty and oversized plaintext rejected.
        assert!(encrypt_chunk(&KEY, &FILE_ID, &PREFIX, 0, 1, &[]).is_err());
        assert!(encrypt_chunk(&KEY, &FILE_ID, &PREFIX, 0, 1, &vec![0u8; 4097]).is_err());
    }

    #[test]
    fn authentication_binds_everything() {
        let pt = b"chunk data";
        let ct = encrypt_chunk(&KEY, &FILE_ID, &PREFIX, 3, 7, pt).unwrap();
        assert!(decrypt_chunk(&KEY, &FILE_ID, &PREFIX, 3, &ct).is_ok());
        // Different chunk index -> AAD mismatch.
        assert!(decrypt_chunk(&KEY, &FILE_ID, &PREFIX, 4, &ct).is_err());
        // Different header prefix -> AAD mismatch.
        let mut prefix2 = PREFIX;
        prefix2[0] ^= 1;
        assert!(decrypt_chunk(&KEY, &FILE_ID, &prefix2, 3, &ct).is_err());
        // Different file_id -> nonce mismatch.
        let mut fid2 = FILE_ID;
        fid2[0] ^= 1;
        assert!(decrypt_chunk(&KEY, &fid2, &PREFIX, 3, &ct).is_err());
        // Different key.
        assert!(decrypt_chunk(&[0x0Bu8; 32], &FILE_ID, &PREFIX, 3, &ct).is_err());
        // Moving a chunk to another file fails nonce+prefix checks.
        let mut other_file = FILE_ID;
        other_file[0] ^= 1;
        assert!(decrypt_chunk(&KEY, &other_file, &PREFIX, 3, &ct).is_err());
        // Tamper seq -> nonce changes and tag fails.
        let mut bad = ct.clone();
        bad[0] ^= 1;
        assert!(decrypt_chunk(&KEY, &FILE_ID, &PREFIX, 3, &bad).is_err());
        // Tamper body.
        let mut bad = ct.clone();
        bad[5] ^= 1;
        assert!(decrypt_chunk(&KEY, &FILE_ID, &PREFIX, 3, &bad).is_err());
        // Truncated chunk.
        assert!(decrypt_chunk(&KEY, &FILE_ID, &PREFIX, 3, &ct[..20]).is_err());
    }

    #[test]
    fn fresh_seq_avoids_previous_value() {
        let prev = 123u32;
        for _ in 0..100 {
            let next = fresh_nonce_seq(Some(prev));
            assert_ne!(next, prev);
        }
        let _ = fresh_nonce_seq(None);
    }

    #[test]
    fn storage_len_validation() {
        assert!(validate_chunk_storage_len(21, true).is_ok());
        assert!(validate_chunk_storage_len(4116, true).is_ok());
        assert!(validate_chunk_storage_len(4116, false).is_ok());
        assert!(validate_chunk_storage_len(20, true).is_err());
        assert!(validate_chunk_storage_len(4117, true).is_err());
        assert!(validate_chunk_storage_len(21, false).is_err());
        assert!(validate_chunk_storage_len(4115, false).is_err());
    }
}
