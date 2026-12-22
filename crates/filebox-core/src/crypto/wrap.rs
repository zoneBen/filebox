//! Wrap and unwrap the vault master key with AES-256-GCM.

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::constants::{KEY_LEN, WRAPPED_KEY_LEN, WRAP_ALGORITHM, WRAP_NONCE_LEN};
use crate::crypto::aead;
use crate::crypto::master_key::MasterKey;
use crate::error::{Error, Result};

/// Serialized AES-256-GCM wrapped key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrappedKey {
    /// Must equal [`WRAP_ALGORITHM`].
    pub algorithm: String,
    /// 12-byte random nonce (base64url in JSON).
    #[serde(with = "crate::encoding::b64")]
    pub nonce: Vec<u8>,
    /// 32-byte key ciphertext + 16-byte tag (base64url in JSON).
    #[serde(with = "crate::encoding::b64")]
    pub ciphertext: Vec<u8>,
}

impl WrappedKey {
    /// Validate algorithm identifier and fixed field lengths.
    pub fn validate(&self) -> Result<()> {
        if self.algorithm != WRAP_ALGORITHM {
            return Err(Error::InvalidConfig("unsupported key wrap algorithm"));
        }
        if self.nonce.len() != WRAP_NONCE_LEN {
            return Err(Error::InvalidConfig("wrap nonce must be 12 bytes"));
        }
        if self.ciphertext.len() != WRAPPED_KEY_LEN {
            return Err(Error::InvalidConfig(
                "wrapped key ciphertext must be 48 bytes",
            ));
        }
        Ok(())
    }
}

/// Wrap `master` with the KEK; AAD binds the ciphertext to `vault_id`.
pub fn wrap_master_key(
    kek: &[u8; KEY_LEN],
    master: &MasterKey,
    vault_id: &[u8; 16],
) -> Result<WrappedKey> {
    let mut nonce = [0u8; WRAP_NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    let ciphertext = aead::encrypt(kek, &nonce, vault_id, master.expose())?;
    Ok(WrappedKey {
        algorithm: WRAP_ALGORITHM.to_string(),
        nonce: nonce.to_vec(),
        ciphertext,
    })
}

/// Unwrap the master key. Any failure maps to
/// [`Error::InvalidPasswordOrCorruptConfig`] to avoid an oracle.
pub fn unwrap_master_key(
    kek: &[u8; KEY_LEN],
    wrapped: &WrappedKey,
    vault_id: &[u8; 16],
) -> Result<MasterKey> {
    if wrapped.algorithm != WRAP_ALGORITHM
        || wrapped.nonce.len() != WRAP_NONCE_LEN
        || wrapped.ciphertext.len() != WRAPPED_KEY_LEN
    {
        return Err(Error::InvalidPasswordOrCorruptConfig);
    }
    let nonce: [u8; WRAP_NONCE_LEN] = wrapped
        .nonce
        .as_slice()
        .try_into()
        .map_err(|_| Error::InvalidPasswordOrCorruptConfig)?;
    let plaintext = aead::decrypt(kek, &nonce, vault_id, &wrapped.ciphertext)
        .map_err(|_| Error::InvalidPasswordOrCorruptConfig)?;
    let bytes: [u8; KEY_LEN] = plaintext
        .as_slice()
        .try_into()
        .map_err(|_| Error::InvalidPasswordOrCorruptConfig)?;
    Ok(MasterKey::from_bytes(bytes))
}

/// Seal arbitrary 32-byte secret material with a derived KEK and explicit AAD.
/// Used by recovery key export (returns nonce and ciphertext).
pub(crate) fn seal_32(
    kek: &[u8; KEY_LEN],
    secret: &[u8; KEY_LEN],
    aad: &[u8],
) -> Result<([u8; WRAP_NONCE_LEN], Zeroizing<Vec<u8>>)> {
    let mut nonce = [0u8; WRAP_NONCE_LEN];
    OsRng.fill_bytes(&mut nonce);
    let ct = aead::encrypt(kek, &nonce, aad, secret)?;
    Ok((nonce, Zeroizing::new(ct)))
}

/// Open a 32-byte secret sealed by [`seal_32`].
pub(crate) fn open_32(
    kek: &[u8; KEY_LEN],
    nonce: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let nonce: [u8; WRAP_NONCE_LEN] = nonce.try_into().map_err(|_| Error::KeyFileDecryptFailed)?;
    let pt =
        aead::decrypt(kek, &nonce, aad, ciphertext).map_err(|_| Error::KeyFileDecryptFailed)?;
    let arr: [u8; KEY_LEN] = pt
        .as_slice()
        .try_into()
        .map_err(|_| Error::KeyFileDecryptFailed)?;
    Ok(Zeroizing::new(arr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_unwrap_roundtrip() {
        let kek = [1u8; 32];
        let master = MasterKey::from_bytes([2u8; 32]);
        let vault_id = [3u8; 16];
        let wrapped = wrap_master_key(&kek, &master, &vault_id).unwrap();
        assert_eq!(wrapped.nonce.len(), 12);
        assert_eq!(wrapped.ciphertext.len(), 48);
        wrapped.validate().unwrap();

        let unwrapped = unwrap_master_key(&kek, &wrapped, &vault_id).unwrap();
        assert_eq!(unwrapped.expose(), master.expose());
    }

    #[test]
    fn wrong_password_vault_id_or_tamper_fails() {
        let kek = [1u8; 32];
        let master = MasterKey::from_bytes([2u8; 32]);
        let vault_id = [3u8; 16];
        let wrapped = wrap_master_key(&kek, &master, &vault_id).unwrap();

        assert!(matches!(
            unwrap_master_key(&[9u8; 32], &wrapped, &vault_id),
            Err(Error::InvalidPasswordOrCorruptConfig)
        ));
        assert!(matches!(
            unwrap_master_key(&kek, &wrapped, &[4u8; 16]),
            Err(Error::InvalidPasswordOrCorruptConfig)
        ));
        let mut bad = wrapped.clone();
        bad.ciphertext[0] ^= 1;
        assert!(unwrap_master_key(&kek, &bad, &vault_id).is_err());
        let mut bad = wrapped.clone();
        bad.nonce[0] ^= 1;
        assert!(unwrap_master_key(&kek, &bad, &vault_id).is_err());
    }

    #[test]
    fn validate_rejects_bad_shapes() {
        let mut w = WrappedKey {
            algorithm: WRAP_ALGORITHM.into(),
            nonce: vec![0; 12],
            ciphertext: vec![0; 48],
        };
        assert!(w.validate().is_ok());
        w.algorithm = "aes-128-gcm".into();
        assert!(w.validate().is_err());
        w.algorithm = WRAP_ALGORITHM.into();
        w.nonce = vec![0; 11];
        assert!(w.validate().is_err());
        w.nonce = vec![0; 12];
        w.ciphertext = vec![0; 47];
        assert!(w.validate().is_err());
    }
}
