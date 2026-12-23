//! Encrypted file header (40 bytes) and size/offset arithmetic.

use crate::constants::{
    CHUNK_OVERHEAD, DEFAULT_CHUNK_EXP, DEFAULT_CHUNK_SIZE, FILE_HEADER_LEN, FILE_MAGIC,
    FORMAT_VERSION, FULL_CHUNK_CIPHERTEXT_LEN, HEADER_PREFIX_LEN, LEGACY_FILE_MAGIC,
    LEGACY_FORMAT_VERSION, MAC_LEN, MAX_CHUNK_INDEX, MAX_PLAINTEXT_SIZE, MIN_CHUNK_CIPHERTEXT_LEN,
};
use crate::crypto::mac::{hmac_sha256_16, verify_mac_16};
use crate::error::{Error, Result};

/// Parsed file header fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHeader {
    prefix: [u8; HEADER_PREFIX_LEN],
    file_id: [u8; 16],
    chunk_exp: u8,
    format_version: u8,
}

impl FileHeader {
    /// The authenticated 24-byte header prefix, bound into every chunk's AAD.
    pub fn prefix(&self) -> &[u8; HEADER_PREFIX_LEN] {
        &self.prefix
    }

    /// Random per-file identifier (nonce prefix / header binding).
    pub fn file_id(&self) -> &[u8; 16] {
        &self.file_id
    }

    /// log2 of the plaintext chunk size.
    pub fn chunk_exp(&self) -> u8 {
        self.chunk_exp
    }

    /// Parsed file format version (1 legacy, 2 current).
    pub fn format_version(&self) -> u8 {
        self.format_version
    }
}

fn encode_header_version(
    version: u8,
    mac_key: &[u8; 32],
    file_id: &[u8; 16],
    chunk_exp: u8,
) -> Result<[u8; FILE_HEADER_LEN]> {
    if chunk_exp != DEFAULT_CHUNK_EXP {
        return Err(Error::InvalidArgument("chunk_exp must be 12"));
    }
    let (magic, version_byte) = match version {
        LEGACY_FORMAT_VERSION => (LEGACY_FILE_MAGIC, LEGACY_FORMAT_VERSION),
        FORMAT_VERSION => (FILE_MAGIC, FORMAT_VERSION),
        _ => return Err(Error::InvalidArgument("unsupported file format version")),
    };
    let mut out = [0u8; FILE_HEADER_LEN];
    out[..4].copy_from_slice(&magic);
    out[4] = version_byte;
    out[5] = 0; // flags
    out[6] = chunk_exp;
    out[7] = 0; // reserved
    out[8..24].copy_from_slice(file_id);
    let mac = hmac_sha256_16(mac_key, &out[..HEADER_PREFIX_LEN]);
    out[HEADER_PREFIX_LEN..HEADER_PREFIX_LEN + MAC_LEN].copy_from_slice(&mac);
    Ok(out)
}

/// Encode a 40-byte current-format (v2) file header
/// (prefix + truncated HMAC-SHA256).
pub fn encode_header(
    mac_key: &[u8; 32],
    file_id: &[u8; 16],
    chunk_exp: u8,
) -> Result<[u8; FILE_HEADER_LEN]> {
    encode_header_version(FORMAT_VERSION, mac_key, file_id, chunk_exp)
}

/// Encode a legacy v1 header (fixtures and backward-compatibility tests).
pub fn encode_header_v1(
    mac_key: &[u8; 32],
    file_id: &[u8; 16],
    chunk_exp: u8,
) -> Result<[u8; FILE_HEADER_LEN]> {
    encode_header_version(LEGACY_FORMAT_VERSION, mac_key, file_id, chunk_exp)
}

/// Parse and authenticate a 40-byte file header (accepts current v2 and
/// legacy v1 headers so existing vault files remain readable/upgradable).
pub fn parse_header(mac_key: &[u8; 32], bytes: &[u8]) -> Result<FileHeader> {
    if bytes.len() != FILE_HEADER_LEN {
        return Err(Error::CorruptFile("file header must be 40 bytes"));
    }
    let format_version = if bytes[..4] == FILE_MAGIC && bytes[4] == FORMAT_VERSION {
        FORMAT_VERSION
    } else if bytes[..4] == LEGACY_FILE_MAGIC && bytes[4] == LEGACY_FORMAT_VERSION {
        LEGACY_FORMAT_VERSION
    } else if bytes[..4] == FILE_MAGIC || bytes[..4] == LEGACY_FILE_MAGIC {
        return Err(Error::CorruptFile("unsupported file format version"));
    } else {
        return Err(Error::CorruptFile("invalid file magic"));
    };
    if bytes[5] != 0 {
        return Err(Error::CorruptFile("unsupported file flags"));
    }
    if bytes[6] != DEFAULT_CHUNK_EXP {
        return Err(Error::CorruptFile("unsupported chunk size exponent"));
    }
    if bytes[7] != 0 {
        return Err(Error::CorruptFile("non-zero reserved header byte"));
    }
    let tag = &bytes[HEADER_PREFIX_LEN..HEADER_PREFIX_LEN + MAC_LEN];
    if !verify_mac_16(mac_key, &bytes[..HEADER_PREFIX_LEN], tag) {
        return Err(Error::CorruptFile("header MAC verification failed"));
    }
    let mut prefix = [0u8; HEADER_PREFIX_LEN];
    prefix.copy_from_slice(&bytes[..HEADER_PREFIX_LEN]);
    let mut file_id = [0u8; 16];
    file_id.copy_from_slice(&bytes[8..24]);
    Ok(FileHeader {
        prefix,
        file_id,
        chunk_exp: bytes[6],
        format_version,
    })
}

/// Compute exact plaintext size from an authenticated ciphertext file length.
///
/// Layout: 40-byte header, then `n` chunks each 20 bytes overhead; all chunks
/// except the last have 4096 bytes of plaintext (stored size 4116), the last
/// has 1..=4096 bytes (stored size 21..=4116).
pub fn plaintext_size_from_ciphertext_len(ct_len: u64) -> Result<u64> {
    if ct_len == FILE_HEADER_LEN as u64 {
        return Ok(0);
    }
    if ct_len < (FILE_HEADER_LEN + MIN_CHUNK_CIPHERTEXT_LEN) as u64 {
        return Err(Error::CorruptFile(
            "ciphertext length too short for a chunk",
        ));
    }
    let body = ct_len - FILE_HEADER_LEN as u64;
    let chunk_unit = FULL_CHUNK_CIPHERTEXT_LEN as u64;
    let n = body.div_ceil(chunk_unit);
    if n == 0 || n > MAX_CHUNK_INDEX + 1 {
        return Err(Error::CorruptFile("too many chunks"));
    }
    let last = body - (n - 1) * chunk_unit;
    if !(MIN_CHUNK_CIPHERTEXT_LEN as u64..=chunk_unit).contains(&last) {
        return Err(Error::CorruptFile("invalid final chunk length"));
    }
    let plaintext_last = last - CHUNK_OVERHEAD as u64;
    let plaintext = (n - 1) * DEFAULT_CHUNK_SIZE as u64 + plaintext_last;
    if plaintext > MAX_PLAINTEXT_SIZE {
        return Err(Error::CorruptFile("plaintext size exceeds format limit"));
    }
    Ok(plaintext)
}

/// Compute exact ciphertext file length for a given plaintext size.
pub fn ciphertext_size_from_plaintext_len(plaintext_len: u64) -> Result<u64> {
    if plaintext_len == 0 {
        return Ok(FILE_HEADER_LEN as u64);
    }
    if plaintext_len > MAX_PLAINTEXT_SIZE {
        return Err(Error::FileTooLarge);
    }
    let chunks = plaintext_len.div_ceil(DEFAULT_CHUNK_SIZE as u64);
    let total = (FILE_HEADER_LEN as u64)
        .checked_add(plaintext_len)
        .and_then(|v| v.checked_add(chunks.checked_mul(CHUNK_OVERHEAD as u64)?))
        .ok_or(Error::FileTooLarge)?;
    Ok(total)
}

/// Byte offset of a chunk in the ciphertext file (after the 40-byte header).
///
/// All chunks are addressed from this fixed-stride offset; the final chunk is
/// simply shorter.
pub fn chunk_ciphertext_offset(chunk_index: u32) -> u64 {
    FILE_HEADER_LEN as u64 + chunk_index as u64 * FULL_CHUNK_CIPHERTEXT_LEN as u64
}

/// Split a plaintext file offset into `(chunk_index, offset_within_chunk)`.
pub fn chunk_location(offset: u64) -> Result<(u32, usize)> {
    if offset > MAX_PLAINTEXT_SIZE {
        return Err(Error::FileTooLarge);
    }
    let index = offset / DEFAULT_CHUNK_SIZE as u64;
    if index > MAX_CHUNK_INDEX {
        return Err(Error::FileTooLarge);
    }
    let inner = (offset % DEFAULT_CHUNK_SIZE as u64) as usize;
    Ok((index as u32, inner))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC_KEY: [u8; 32] = [0x77u8; 32];
    const FILE_ID: [u8; 16] = [0x01u8; 16];

    #[test]
    fn header_roundtrip_and_field_layout() {
        let bytes = encode_header(&MAC_KEY, &FILE_ID, DEFAULT_CHUNK_EXP).unwrap();
        assert_eq!(bytes.len(), 40);
        assert_eq!(&bytes[..4], b"FBX2");
        assert_eq!(bytes[4], 2);
        assert_eq!(bytes[5], 0);
        assert_eq!(bytes[6], 12);
        assert_eq!(bytes[7], 0);
        assert_eq!(&bytes[8..24], &FILE_ID);
        assert_eq!(&bytes[24..], &hmac_sha256_16(&MAC_KEY, &bytes[..24]));

        let parsed = parse_header(&MAC_KEY, &bytes).unwrap();
        assert_eq!(parsed.file_id(), &FILE_ID);
        assert_eq!(parsed.chunk_exp(), 12);
        assert_eq!(parsed.format_version(), 2);
        assert_eq!(parsed.prefix(), &bytes[..24]);

        // Legacy v1 headers remain parseable for backward compatibility.
        let legacy = encode_header_v1(&MAC_KEY, &FILE_ID, DEFAULT_CHUNK_EXP).unwrap();
        assert_eq!(&legacy[..4], b"FBX1");
        assert_eq!(legacy[4], 1);
        let parsed_legacy = parse_header(&MAC_KEY, &legacy).unwrap();
        assert_eq!(parsed_legacy.format_version(), 1);
        assert_eq!(parsed_legacy.file_id(), &FILE_ID);
    }

    #[test]
    fn header_rejects_bad_inputs_and_tampering() {
        let bytes = encode_header(&MAC_KEY, &FILE_ID, DEFAULT_CHUNK_EXP).unwrap();
        assert!(parse_header(&MAC_KEY, &bytes[..39]).is_err());
        assert!(parse_header(&[0u8; 32], &bytes).is_err());

        let cases: [(usize, u8); 5] = [
            (0, b'X'), // magic
            (4, 1),    // version mismatch for FBX2 magic
            (5, 1),    // flags
            (6, 13),   // chunk_exp
            (7, 1),    // reserved
        ];
        for (idx, value) in cases {
            let mut bad = bytes;
            bad[idx] = value;
            assert!(parse_header(&MAC_KEY, &bad).is_err(), "index {idx}");
        }
        // Valid magic but MAC mismatch on file_id.
        let mut bad = bytes;
        bad[8] ^= 1;
        assert!(parse_header(&MAC_KEY, &bad).is_err());
        // Tampered MAC.
        let mut bad = bytes;
        bad[30] ^= 1;
        assert!(parse_header(&MAC_KEY, &bad).is_err());
        assert!(encode_header(&MAC_KEY, &FILE_ID, 13).is_err());
    }

    #[test]
    fn size_formulas_cover_boundaries() {
        let cases: &[(u64, u64)] = &[
            (0, 40),
            (1, 40 + 1 + 20),
            (4095, 40 + 4095 + 20),
            (4096, 40 + 4096 + 20),
            (4097, 40 + 4097 + 40),
            (8192, 40 + 8192 + 40),
            (8193, 40 + 8193 + 60),
        ];
        for &(pt, ct) in cases {
            assert_eq!(
                ciphertext_size_from_plaintext_len(pt).unwrap(),
                ct,
                "pt={pt}"
            );
            assert_eq!(
                plaintext_size_from_ciphertext_len(ct).unwrap(),
                pt,
                "ct={ct}"
            );
        }
    }

    #[test]
    fn size_formulas_reject_invalid_ciphertext_lengths() {
        // 40 is empty; 41..=60 cannot represent a partial chunk (< 21 bytes body).
        for len in 41..=60u64 {
            assert!(
                plaintext_size_from_ciphertext_len(len).is_err(),
                "len={len}"
            );
        }
        // 40 + 4116 + 20 is incomplete second chunk (last=20).
        assert!(plaintext_size_from_ciphertext_len(40 + 4116 + 20).is_err());
        // 40 + 4116 + 21 is a valid 1-byte second chunk.
        assert_eq!(
            plaintext_size_from_ciphertext_len(40 + 4116 + 21).unwrap(),
            4097
        );
    }

    #[test]
    fn max_size_bounds_are_enforced() {
        assert_eq!(
            ciphertext_size_from_plaintext_len(MAX_PLAINTEXT_SIZE).unwrap(),
            MAX_PLAINTEXT_SIZE + 40 + (MAX_PLAINTEXT_SIZE / 4096) * 20
        );
        assert!(matches!(
            ciphertext_size_from_plaintext_len(MAX_PLAINTEXT_SIZE + 1),
            Err(Error::FileTooLarge)
        ));
        let max_ct = MAX_PLAINTEXT_SIZE + 40 + (MAX_PLAINTEXT_SIZE / 4096) * 20;
        assert_eq!(
            plaintext_size_from_ciphertext_len(max_ct).unwrap(),
            MAX_PLAINTEXT_SIZE
        );
        // One more byte means more chunks than u32 indices allow.
        assert!(plaintext_size_from_ciphertext_len(max_ct + 1).is_err());
    }

    #[test]
    fn offsets_beyond_4_gib_use_64_bit_arithmetic() {
        let off = 6u64 * 1024 * 1024 * 1024;
        let (index, inner) = chunk_location(off).unwrap();
        assert_eq!(index, 1_572_864);
        assert_eq!(inner, 0);
        assert_eq!(
            chunk_ciphertext_offset(index),
            FILE_HEADER_LEN as u64 + u64::from(index) * FULL_CHUNK_CIPHERTEXT_LEN as u64
        );
        let max_off = MAX_PLAINTEXT_SIZE - 1;
        let (max_index, _) = chunk_location(max_off).unwrap();
        assert!(chunk_ciphertext_offset(max_index) > 4 * 1024 * 1024 * 1024);
    }

    #[test]
    fn chunk_offsets_and_locations() {
        assert_eq!(chunk_ciphertext_offset(0), 40);
        assert_eq!(chunk_ciphertext_offset(1), 40 + 4116);
        assert_eq!(chunk_ciphertext_offset(2), 40 + 2 * 4116);
        assert_eq!(chunk_location(0).unwrap(), (0, 0));
        assert_eq!(chunk_location(4095).unwrap(), (0, 4095));
        assert_eq!(chunk_location(4096).unwrap(), (1, 0));
        assert_eq!(chunk_location(4097).unwrap(), (1, 1));
        assert!(chunk_location(MAX_PLAINTEXT_SIZE + 1).is_err());
    }
}
