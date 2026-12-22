//! File name encryption wrapper: `base64url(0x01 || AES-256-SIV(name))`.

use crate::constants::{
    MAX_NAME_ENCODED_LEN, MAX_NAME_PLAINTEXT_LEN, NAME_KEY_LEN, NAME_VERSION, RESERVED_NAMES,
    SIV_TAG_LEN,
};
use crate::crypto::siv::{decrypt_name_raw, encrypt_name_raw};
use crate::encoding::{b64_decode, b64_encode};
use crate::error::{Error, Result};

/// Validate a plaintext path component for use in the FileBox namespace.
///
/// Enforces UTF-8 name rules from the format spec: non-empty, not `.`/`..`,
/// no `/` or NUL, not a reserved FileBox name, and <= 174 UTF-8 bytes.
pub fn validate_plaintext_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(Error::InvalidName("name must not be empty"));
    }
    if name == "." || name == ".." {
        return Err(Error::InvalidName("'.' and '..' are not allowed"));
    }
    if name.contains('/') || name.contains('\0') {
        return Err(Error::InvalidName("name contains '/' or NUL"));
    }
    if RESERVED_NAMES.contains(&name) {
        return Err(Error::InvalidName("name is reserved by FileBox"));
    }
    if name.len() > MAX_NAME_PLAINTEXT_LEN {
        return Err(Error::NameTooLong {
            len: name.len(),
            max: MAX_NAME_PLAINTEXT_LEN,
        });
    }
    Ok(())
}

/// Encrypt a plaintext name for storage under a directory with `dir_id`.
pub fn encrypt_name(
    name_key: &[u8; NAME_KEY_LEN],
    dir_id: &[u8; 16],
    name: &str,
) -> Result<String> {
    validate_plaintext_name(name)?;
    let raw = encrypt_name_raw(name_key, dir_id, name.as_bytes())?;
    let mut payload = Vec::with_capacity(1 + raw.len());
    payload.push(NAME_VERSION);
    payload.extend_from_slice(&raw);
    let encoded = b64_encode(&payload);
    if encoded.len() > MAX_NAME_ENCODED_LEN {
        return Err(Error::NameTooLong {
            len: name.len(),
            max: MAX_NAME_PLAINTEXT_LEN,
        });
    }
    Ok(encoded)
}

/// Decrypt an encoded on-disk name back to its UTF-8 plaintext name.
pub fn decrypt_name(
    name_key: &[u8; NAME_KEY_LEN],
    dir_id: &[u8; 16],
    encoded: &str,
) -> Result<String> {
    if encoded.is_empty() || encoded.len() > MAX_NAME_ENCODED_LEN {
        return Err(Error::CorruptFile("encoded name has invalid length"));
    }
    let payload =
        b64_decode(encoded).map_err(|_| Error::CorruptFile("encoded name is not base64url"))?;
    if payload.is_empty() {
        return Err(Error::CorruptFile("encoded name is empty"));
    }
    if payload[0] != NAME_VERSION {
        return Err(Error::CorruptFile("unsupported encoded name version"));
    }
    let raw = &payload[1..];
    if raw.len() <= SIV_TAG_LEN {
        return Err(Error::CorruptFile(
            "encrypted name shorter than authentication tag",
        ));
    }
    let plaintext = decrypt_name_raw(name_key, dir_id, raw)?;
    let name = String::from_utf8(plaintext)
        .map_err(|_| Error::CorruptFile("decrypted name is not valid UTF-8"))?;
    validate_plaintext_name(&name)
        .map_err(|_| Error::CorruptFile("decrypted name is not a valid FileBox name"))?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: [u8; 64] = [0x31u8; 64];
    const DIR: [u8; 16] = [0x32u8; 16];

    #[test]
    fn roundtrip_and_length_bounds() {
        for name in ["a", "todo.txt", "中文文件名.md", "with space", ".hidden"] {
            let enc = encrypt_name(&KEY, &DIR, name).unwrap();
            assert!(enc.len() <= MAX_NAME_ENCODED_LEN);
            assert!(!enc.contains('.'));
            assert_eq!(decrypt_name(&KEY, &DIR, &enc).unwrap(), name);
        }

        // 174-byte ASCII name fits and encodes to exactly 255 chars.
        let max_name = "a".repeat(MAX_NAME_PLAINTEXT_LEN);
        let enc = encrypt_name(&KEY, &DIR, &max_name).unwrap();
        assert_eq!(enc.len(), MAX_NAME_ENCODED_LEN);
        assert_eq!(decrypt_name(&KEY, &DIR, &enc).unwrap(), max_name);

        // 175 bytes is rejected.
        let too_long = "b".repeat(MAX_NAME_PLAINTEXT_LEN + 1);
        assert!(matches!(
            encrypt_name(&KEY, &DIR, &too_long),
            Err(Error::NameTooLong { len: 175, max: 174 })
        ));
        // Multi-byte UTF-8 boundary: 58 * 3 = 174 bytes allowed, 59 * 3 = 177 rejected.
        let ok = "中".repeat(58);
        assert!(encrypt_name(&KEY, &DIR, &ok).is_ok());
        let bad = "中".repeat(59);
        assert!(matches!(
            encrypt_name(&KEY, &DIR, &bad),
            Err(Error::NameTooLong { .. })
        ));
    }

    #[test]
    fn invalid_plaintext_names_are_rejected() {
        for bad in ["", ".", "..", "a/b", "a\0b", ".filebox", ".filebox-dir"] {
            assert!(
                matches!(validate_plaintext_name(bad), Err(Error::InvalidName(_))),
                "expected invalid: {bad:?}"
            );
            assert!(encrypt_name(&KEY, &DIR, bad).is_err());
        }
        // Backslash is allowed in the core layer (platform layer handles it).
        assert!(validate_plaintext_name("a\\b").is_ok());
    }

    #[test]
    fn deterministic_and_bound_to_dir() {
        let a = encrypt_name(&KEY, &DIR, "report.pdf").unwrap();
        let b = encrypt_name(&KEY, &DIR, "report.pdf").unwrap();
        assert_eq!(a, b);
        let enc_other_dir = encrypt_name(&KEY, &[0x99u8; 16], "report.pdf").unwrap();
        assert_ne!(a, enc_other_dir);
        assert!(decrypt_name(&KEY, &DIR, &enc_other_dir).is_err());
    }

    #[test]
    fn decrypt_rejects_malformed_or_tampered_encoded_names() {
        let enc = encrypt_name(&KEY, &DIR, "notes.txt").unwrap();
        // Wrong key.
        assert!(decrypt_name(&[0x41u8; 64], &DIR, &enc).is_err());
        // Bad base64.
        assert!(matches!(
            decrypt_name(&KEY, &DIR, "!!!not-base64!!!"),
            Err(Error::CorruptFile(_))
        ));
        // Empty and oversized.
        assert!(decrypt_name(&KEY, &DIR, "").is_err());
        assert!(decrypt_name(&KEY, &DIR, &"A".repeat(256)).is_err());
        // Wrong version byte.
        let payload = b64_decode(&enc).unwrap();
        let mut bad_payload = payload.clone();
        bad_payload[0] = 0x02;
        assert!(decrypt_name(&KEY, &DIR, &b64_encode(&bad_payload)).is_err());
        // Truncated payload.
        let bad = b64_encode(&payload[..10]);
        assert!(decrypt_name(&KEY, &DIR, &bad).is_err());
        let bad = b64_encode(&payload[..1]);
        assert!(decrypt_name(&KEY, &DIR, &bad).is_err());
        // Tampered ciphertext.
        let mut tampered = payload;
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(decrypt_name(&KEY, &DIR, &b64_encode(&tampered)).is_err());
    }
}
