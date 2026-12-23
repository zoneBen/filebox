//! Recovery key export / import (`.fbkey` JSON format v1).
//!
//! See `docs/08-key-management.md` and `docs/03-crypto-format.md` §6.

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::constants::{
    KEY_EXPORT_AAD_PREFIX, KEY_EXPORT_CHECKSUM_LEN, KEY_EXPORT_CHECKSUM_PREFIX, KEY_FILE_FORMAT,
    KEY_FILE_VERSION, KEY_LEN, WRAPPED_KEY_LEN, WRAP_ALGORITHM, WRAP_NONCE_LEN,
};
use crate::crypto::kdf::KdfParams;
use crate::crypto::master_key::MasterKey;
use crate::crypto::wrap::{open_32, seal_32};
use crate::encoding::{b64_decode_exact, b64_encode, hex_decode, hex_encode};
use crate::error::{Error, Result};
use crate::util::{is_valid_rfc3339, now_rfc3339};

/// How the master key is protected inside an exported key file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyProtection {
    /// Master key is wrapped with a KEK derived from a recovery passphrase.
    Passphrase,
    /// Master key is stored base64url-encoded in plaintext (explicit opt-in).
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyWrap {
    algorithm: String,
    kdf: KdfParams,
    #[serde(with = "crate::encoding::b64")]
    nonce: Vec<u8>,
    #[serde(with = "crate::encoding::b64")]
    ciphertext: Vec<u8>,
}

impl KeyWrap {
    fn validate(&self) -> Result<()> {
        if self.algorithm != WRAP_ALGORITHM {
            return Err(Error::InvalidKeyFile("unsupported wrap algorithm"));
        }
        self.kdf
            .validate()
            .map_err(|_| Error::InvalidKeyFile("invalid KDF parameters"))?;
        if self.nonce.len() != WRAP_NONCE_LEN {
            return Err(Error::InvalidKeyFile("invalid wrap nonce length"));
        }
        if self.ciphertext.len() != WRAPPED_KEY_LEN {
            return Err(Error::InvalidKeyFile("invalid wrapped key length"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyFile {
    format: String,
    version: u8,
    vault_id: String,
    protection: KeyProtection,
    master_key: Option<String>,
    wrap: Option<KeyWrap>,
    created_at: String,
    checksum: String,
}

/// Successfully imported recovery key material.
pub struct ImportedKey {
    /// 16-byte vault identifier from the key file.
    pub vault_id: [u8; 16],
    /// Imported master key.
    pub master_key: MasterKey,
}

impl fmt::Debug for ImportedKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImportedKey")
            .field("vault_id", &hex_encode(&self.vault_id))
            .field("master_key", &"<redacted>")
            .finish()
    }
}

fn compute_checksum(vault_id: &[u8; 16], master: &MasterKey) -> [u8; KEY_EXPORT_CHECKSUM_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(KEY_EXPORT_CHECKSUM_PREFIX);
    hasher.update([KEY_FILE_VERSION]);
    hasher.update(vault_id);
    hasher.update(master.expose());
    let digest = hasher.finalize();
    let mut out = [0u8; KEY_EXPORT_CHECKSUM_LEN];
    out.copy_from_slice(&digest[..KEY_EXPORT_CHECKSUM_LEN]);
    out
}

fn export_aad(vault_id: &[u8; 16]) -> [u8; KEY_EXPORT_AAD_PREFIX.len() + 16] {
    let mut aad = [0u8; KEY_EXPORT_AAD_PREFIX.len() + 16];
    aad[..KEY_EXPORT_AAD_PREFIX.len()].copy_from_slice(KEY_EXPORT_AAD_PREFIX);
    aad[KEY_EXPORT_AAD_PREFIX.len()..].copy_from_slice(vault_id);
    aad
}

/// Export a recovery key file using the default production Argon2id costs
/// when passphrase protection is requested.
pub fn export_key(
    master: &MasterKey,
    vault_id: &[u8; 16],
    protection: KeyProtection,
    passphrase: Option<&str>,
) -> Result<String> {
    export_key_with_kdf(
        master,
        vault_id,
        protection,
        passphrase,
        None,
        &now_rfc3339(),
    )
}

/// Export a recovery key file with injectable KDF params / timestamp
/// (tests and tooling). `kdf_override` only applies to passphrase protection.
pub fn export_key_with_kdf(
    master: &MasterKey,
    vault_id: &[u8; 16],
    protection: KeyProtection,
    passphrase: Option<&str>,
    kdf_override: Option<KdfParams>,
    created_at: &str,
) -> Result<String> {
    if !is_valid_rfc3339(created_at) {
        return Err(Error::InvalidArgument("created_at must be RFC 3339"));
    }
    let checksum = b64_encode(&compute_checksum(vault_id, master));

    let (master_key_field, wrap_field) = match protection {
        KeyProtection::Passphrase => {
            let passphrase = passphrase.ok_or(Error::InvalidArgument(
                "passphrase required for protected key file",
            ))?;
            if passphrase.is_empty() {
                return Err(Error::InvalidArgument("passphrase must not be empty"));
            }
            if passphrase.chars().count() < 8 {
                return Err(Error::InvalidArgument(
                    "passphrase must be at least 8 characters",
                ));
            }
            if passphrase.len() > 1024 {
                return Err(Error::InvalidArgument(
                    "passphrase must be at most 1024 bytes",
                ));
            }
            if passphrase.chars().all(char::is_whitespace) {
                return Err(Error::InvalidArgument(
                    "passphrase must not consist only of whitespace",
                ));
            }
            let kdf = kdf_override.unwrap_or_else(KdfParams::generate_default);
            kdf.validate()?;
            let kek = kdf.derive_kek(passphrase.as_bytes())?;
            let aad = export_aad(vault_id);
            let (nonce, ciphertext) = seal_32(&kek, master.expose(), &aad)?;
            (
                None,
                Some(KeyWrap {
                    algorithm: WRAP_ALGORITHM.to_string(),
                    kdf,
                    nonce: nonce.to_vec(),
                    ciphertext: ciphertext.to_vec(),
                }),
            )
        }
        KeyProtection::None => {
            if passphrase.is_some() {
                return Err(Error::InvalidArgument(
                    "passphrase must be omitted for unprotected key file",
                ));
            }
            (Some(b64_encode(master.expose())), None)
        }
    };

    let file = KeyFile {
        format: KEY_FILE_FORMAT.to_string(),
        version: KEY_FILE_VERSION,
        vault_id: hex_encode(vault_id),
        protection,
        master_key: master_key_field,
        wrap: wrap_field,
        created_at: created_at.to_string(),
        checksum,
    };
    Ok(serde_json::to_string_pretty(&file)?)
}

/// Parse and validate a recovery key file, returning the master key material.
pub fn import_key(json: &str, passphrase: Option<&str>) -> Result<ImportedKey> {
    let file: KeyFile = serde_json::from_str(json)
        .map_err(|_| Error::InvalidKeyFile("malformed JSON or unknown fields"))?;
    if file.format != KEY_FILE_FORMAT {
        return Err(Error::InvalidKeyFile("unexpected format identifier"));
    }
    if file.version != KEY_FILE_VERSION {
        return Err(Error::InvalidKeyFile("unsupported key file version"));
    }
    if !is_valid_rfc3339(&file.created_at) {
        return Err(Error::InvalidKeyFile("invalid created_at timestamp"));
    }
    let vault_id_vec = hex_decode(&file.vault_id)
        .map_err(|_| Error::InvalidKeyFile("vault_id must be 32 hex characters"))?;
    let vault_id: [u8; 16] = vault_id_vec
        .as_slice()
        .try_into()
        .map_err(|_| Error::InvalidKeyFile("vault_id must be 16 bytes"))?;

    let master = match file.protection {
        KeyProtection::Passphrase => {
            if file.master_key.is_some() {
                return Err(Error::InvalidKeyFile(
                    "plaintext master_key is not allowed with passphrase protection",
                ));
            }
            let wrap = file
                .wrap
                .ok_or(Error::InvalidKeyFile("missing wrap section"))?;
            wrap.validate()?;
            let passphrase = passphrase.ok_or(Error::InvalidArgument(
                "passphrase required to import protected key file",
            ))?;
            if passphrase.is_empty() {
                return Err(Error::InvalidArgument("passphrase must not be empty"));
            }
            let kek = wrap.kdf.derive_kek(passphrase.as_bytes())?;
            let opened: Zeroizing<[u8; KEY_LEN]> =
                open_32(&kek, &wrap.nonce, &wrap.ciphertext, &export_aad(&vault_id))?;
            MasterKey::from_bytes(*opened)
        }
        KeyProtection::None => {
            if file.wrap.is_some() {
                return Err(Error::InvalidKeyFile(
                    "wrap section is not allowed for unprotected key file",
                ));
            }
            let encoded = file
                .master_key
                .ok_or(Error::InvalidKeyFile("missing master_key"))?;
            let bytes: [u8; KEY_LEN] =
                b64_decode_exact::<KEY_LEN>(&encoded, "master_key must be 32 bytes")
                    .map_err(|_| Error::InvalidKeyFile("master_key must be 32 base64url bytes"))?;
            MasterKey::from_bytes(bytes)
        }
    };

    let expected = compute_checksum(&vault_id, &master);
    let actual: [u8; KEY_EXPORT_CHECKSUM_LEN] =
        b64_decode_exact::<KEY_EXPORT_CHECKSUM_LEN>(&file.checksum, "checksum must be 16 bytes")
            .map_err(|_| Error::InvalidKeyFile("checksum must be 16 base64url bytes"))?;
    if !bool::from(expected.ct_eq(&actual)) {
        return Err(Error::InvalidKeyFile("checksum mismatch"));
    }

    Ok(ImportedKey {
        vault_id,
        master_key: master,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast_kdf() -> KdfParams {
        KdfParams::from_salt(64, 1, 1, [0x5Au8; 16])
    }

    fn vault_id() -> [u8; 16] {
        [0x11u8; 16]
    }

    #[test]
    fn unprotected_roundtrip() {
        let master = MasterKey::from_bytes([0x22u8; 32]);
        let json = export_key_with_kdf(
            &master,
            &vault_id(),
            KeyProtection::None,
            None,
            None,
            "2026-12-22T08:00:00Z",
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["format"], "filebox-key");
        assert_eq!(value["version"], 1);
        assert_eq!(value["protection"], "none");
        assert!(value["wrap"].is_null());
        assert_eq!(value["vault_id"], hex_encode(&vault_id()));

        let imported = import_key(&json, None).unwrap();
        assert_eq!(imported.vault_id, vault_id());
        assert_eq!(imported.master_key.expose(), master.expose());
    }

    #[test]
    fn passphrase_protected_roundtrip_and_wrong_passphrase() {
        let master = MasterKey::from_bytes([0x33u8; 32]);
        let json = export_key_with_kdf(
            &master,
            &vault_id(),
            KeyProtection::Passphrase,
            Some("recovery-secret"),
            Some(fast_kdf()),
            "2026-12-22T08:00:00Z",
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(value["master_key"].is_null());
        assert_eq!(value["wrap"]["algorithm"], "aes-256-gcm");
        assert_eq!(value["wrap"]["kdf"]["algorithm"], "argon2id");

        let imported = import_key(&json, Some("recovery-secret")).unwrap();
        assert_eq!(imported.vault_id, vault_id());
        assert_eq!(imported.master_key.expose(), master.expose());

        assert!(matches!(
            import_key(&json, Some("wrong")),
            Err(Error::KeyFileDecryptFailed)
        ));
        assert!(matches!(
            import_key(&json, None),
            Err(Error::InvalidArgument(_))
        ));
    }

    #[test]
    fn tampered_fields_are_rejected() {
        let master = MasterKey::from_bytes([0x33u8; 32]);
        let json = export_key_with_kdf(
            &master,
            &vault_id(),
            KeyProtection::None,
            None,
            None,
            "2026-12-22T08:00:00Z",
        )
        .unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();

        // Flip a bit in master_key -> checksum mismatch or length change.
        let key_text = value["master_key"].as_str().unwrap().to_string();
        let mut key_bytes = crate::encoding::b64_decode(&key_text).unwrap();
        key_bytes[0] ^= 1;
        value["master_key"] = serde_json::Value::String(b64_encode(&key_bytes));
        let tampered = serde_json::to_string(&value).unwrap();
        assert!(matches!(
            import_key(&tampered, None),
            Err(Error::InvalidKeyFile(_))
        ));

        // Tampered checksum.
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value["checksum"] = serde_json::Value::String(b64_encode(&[0u8; 16]));
        assert!(matches!(
            import_key(&serde_json::to_string(&value).unwrap(), None),
            Err(Error::InvalidKeyFile(_))
        ));

        // Wrong format / version / unknown field.
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value["format"] = "gocryptfs-key".into();
        assert!(matches!(
            import_key(&serde_json::to_string(&value).unwrap(), None),
            Err(Error::InvalidKeyFile(_))
        ));

        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value["version"] = 2.into();
        assert!(matches!(
            import_key(&serde_json::to_string(&value).unwrap(), None),
            Err(Error::InvalidKeyFile(_))
        ));

        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value["extra"] = true.into();
        assert!(matches!(
            import_key(&serde_json::to_string(&value).unwrap(), None),
            Err(Error::InvalidKeyFile(_))
        ));
    }

    #[test]
    fn protection_field_must_match_payload_shape() {
        let master = MasterKey::from_bytes([0x44u8; 32]);
        let plain_json = export_key_with_kdf(
            &master,
            &vault_id(),
            KeyProtection::None,
            None,
            None,
            "2026-12-22T08:00:00Z",
        )
        .unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&plain_json).unwrap();
        value["protection"] = "passphrase".into();
        assert!(matches!(
            import_key(&serde_json::to_string(&value).unwrap(), Some("x")),
            Err(Error::InvalidKeyFile(_))
        ));

        let protected_json = export_key_with_kdf(
            &master,
            &vault_id(),
            KeyProtection::Passphrase,
            Some("passphrase-pw"),
            Some(fast_kdf()),
            "2026-12-22T08:00:00Z",
        )
        .unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&protected_json).unwrap();
        value["master_key"] = serde_json::Value::String(b64_encode(&[0u8; 32]));
        assert!(matches!(
            import_key(
                &serde_json::to_string(&value).unwrap(),
                Some("passphrase-pw")
            ),
            Err(Error::InvalidKeyFile(_))
        ));
    }

    #[test]
    fn export_argument_validation() {
        let master = MasterKey::from_bytes([0x55u8; 32]);
        assert!(matches!(
            export_key_with_kdf(
                &master,
                &vault_id(),
                KeyProtection::Passphrase,
                None,
                Some(fast_kdf()),
                "2026-12-22T08:00:00Z"
            ),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            export_key_with_kdf(
                &master,
                &vault_id(),
                KeyProtection::Passphrase,
                Some(""),
                Some(fast_kdf()),
                "2026-12-22T08:00:00Z"
            ),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            export_key_with_kdf(
                &master,
                &vault_id(),
                KeyProtection::None,
                Some("unexpected"),
                None,
                "2026-12-22T08:00:00Z"
            ),
            Err(Error::InvalidArgument(_))
        ));
        assert!(matches!(
            export_key_with_kdf(
                &master,
                &vault_id(),
                KeyProtection::None,
                None,
                None,
                "bad time"
            ),
            Err(Error::InvalidArgument(_))
        ));
    }

    #[test]
    fn malformed_json_is_key_file_error() {
        assert!(matches!(
            import_key("not json", None),
            Err(Error::InvalidKeyFile(_))
        ));
        // Wrong vault_id length.
        let master = MasterKey::from_bytes([0x66u8; 32]);
        let json = export_key_with_kdf(
            &master,
            &vault_id(),
            KeyProtection::None,
            None,
            None,
            "2026-12-22T08:00:00Z",
        )
        .unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        value["vault_id"] = "abcd".into();
        assert!(matches!(
            import_key(&serde_json::to_string(&value).unwrap(), None),
            Err(Error::InvalidKeyFile(_))
        ));
    }
}
