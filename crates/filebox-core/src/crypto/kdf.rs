//! Password-based key derivation (Argon2id).

use argon2::{Algorithm, Argon2, Params, Version};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::constants::{
    DEFAULT_KDF_M_COST_KIB, DEFAULT_KDF_P_COST, DEFAULT_KDF_T_COST, KDF_ALGORITHM, KDF_SALT_LEN,
    KEY_LEN,
};
use crate::error::{Error, Result};

/// Upper bound on memory cost (1 GiB) to reject hostile configs that could
/// otherwise exhaust memory during unlock.
const MAX_KDF_M_COST_KIB: u32 = 1024 * 1024;
/// Upper bound on iterations to reject hostile configs.
const MAX_KDF_T_COST: u32 = 16;
/// Upper bound on parallelism; Argon2 also requires m_cost >= 8 * p_cost.
const MAX_KDF_P_COST: u32 = 16;

/// Serializable Argon2id parameters stored in `vault.json` and key files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KdfParams {
    /// Must equal [`KDF_ALGORITHM`] (`"argon2id"`).
    pub algorithm: String,
    /// Memory cost in KiB.
    pub m_cost_kib: u32,
    /// Iterations (time cost).
    pub t_cost: u32,
    /// Parallelism (lanes).
    pub p_cost: u32,
    /// 16-byte random salt (base64url in JSON).
    #[serde(with = "crate::encoding::b64")]
    pub salt: Vec<u8>,
}

impl KdfParams {
    /// Generate parameters with the default production costs and a random salt.
    pub fn generate_default() -> Self {
        Self::generate_with_costs(
            DEFAULT_KDF_M_COST_KIB,
            DEFAULT_KDF_T_COST,
            DEFAULT_KDF_P_COST,
        )
        .expect("default Argon2id parameters are valid")
    }

    /// Generate parameters with custom costs and a fresh random salt.
    pub fn generate_with_costs(m_cost_kib: u32, t_cost: u32, p_cost: u32) -> Result<Self> {
        let mut salt = [0u8; KDF_SALT_LEN];
        OsRng.fill_bytes(&mut salt);
        let params = Self {
            algorithm: KDF_ALGORITHM.to_string(),
            m_cost_kib,
            t_cost,
            p_cost,
            salt: salt.to_vec(),
        };
        params.validate()?;
        Ok(params)
    }

    /// Construct with a caller-supplied salt (tests / deterministic vectors).
    pub fn from_salt(m_cost_kib: u32, t_cost: u32, p_cost: u32, salt: [u8; 16]) -> Self {
        Self {
            algorithm: KDF_ALGORITHM.to_string(),
            m_cost_kib,
            t_cost,
            p_cost,
            salt: salt.to_vec(),
        }
    }

    /// Validate algorithm name, salt length and Argon2 cost bounds.
    pub fn validate(&self) -> Result<()> {
        if self.algorithm != KDF_ALGORITHM {
            return Err(Error::InvalidConfig("unsupported KDF algorithm"));
        }
        if self.salt.len() != KDF_SALT_LEN {
            return Err(Error::InvalidConfig("KDF salt must be 16 bytes"));
        }
        if self.t_cost == 0 || self.p_cost == 0 {
            return Err(Error::InvalidConfig(
                "KDF time/parallelism costs must be >= 1",
            ));
        }
        if self.t_cost > MAX_KDF_T_COST {
            return Err(Error::InvalidConfig("KDF time cost too large"));
        }
        if self.p_cost > MAX_KDF_P_COST {
            return Err(Error::InvalidConfig("KDF parallelism cost too large"));
        }
        if self.m_cost_kib < 8 * self.p_cost || self.m_cost_kib > MAX_KDF_M_COST_KIB {
            return Err(Error::InvalidConfig("KDF memory cost out of range"));
        }
        // Also let argon2 validate its own parameter combination.
        Params::new(self.m_cost_kib, self.t_cost, self.p_cost, Some(KEY_LEN))
            .map_err(|_| Error::InvalidConfig("invalid Argon2 parameters"))?;
        Ok(())
    }

    /// Derive the 256-bit key-encryption key (KEK) from a password.
    pub fn derive_kek(&self, password: &[u8]) -> Result<Zeroizing<[u8; KEY_LEN]>> {
        self.validate()?;
        if password.is_empty() {
            return Err(Error::InvalidArgument("password must not be empty"));
        }
        let params = Params::new(self.m_cost_kib, self.t_cost, self.p_cost, Some(KEY_LEN))
            .map_err(|_| Error::InvalidConfig("invalid Argon2 parameters"))?;
        let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
        let mut out = Zeroizing::new([0u8; KEY_LEN]);
        argon2
            .hash_password_into(password, &self.salt, &mut *out)
            .map_err(|_| Error::Crypto("Argon2 key derivation failed"))?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast_params(salt: [u8; 16]) -> KdfParams {
        KdfParams::from_salt(64, 1, 1, salt)
    }

    #[test]
    fn derivation_is_deterministic() {
        let params = fast_params([1u8; 16]);
        let a = params.derive_kek(b"correct horse battery staple").unwrap();
        let b = params.derive_kek(b"correct horse battery staple").unwrap();
        assert_eq!(*a, *b);
    }

    #[test]
    fn password_and_salt_change_output() {
        let p1 = fast_params([1u8; 16]);
        let p2 = fast_params([2u8; 16]);
        let base = p1.derive_kek(b"password-one").unwrap();
        assert_ne!(*base, *p1.derive_kek(b"password-two").unwrap());
        assert_ne!(*base, *p2.derive_kek(b"password-one").unwrap());
    }

    #[test]
    fn rejects_invalid_parameters() {
        let mut p = fast_params([0u8; 16]);
        p.algorithm = "scrypt".into();
        assert!(p.validate().is_err());

        let mut p = fast_params([0u8; 16]);
        p.salt = vec![0u8; 8];
        assert!(p.validate().is_err());

        let mut p = fast_params([0u8; 16]);
        p.t_cost = 0;
        assert!(p.validate().is_err());

        let mut p = fast_params([0u8; 16]);
        p.p_cost = 0;
        assert!(p.validate().is_err());

        let mut p = fast_params([0u8; 16]);
        p.m_cost_kib = 4;
        assert!(p.validate().is_err());

        let mut p = fast_params([0u8; 16]);
        p.m_cost_kib = u32::MAX;
        assert!(p.validate().is_err());

        let mut p = fast_params([0u8; 16]);
        p.t_cost = MAX_KDF_T_COST + 1;
        assert!(p.validate().is_err());

        let mut p = fast_params([0u8; 16]);
        p.p_cost = MAX_KDF_P_COST + 1;
        assert!(p.validate().is_err());
    }

    #[test]
    fn rejects_empty_password() {
        let params = fast_params([0u8; 16]);
        assert!(matches!(
            params.derive_kek(b""),
            Err(Error::InvalidArgument(_))
        ));
    }

    #[test]
    fn json_roundtrip_uses_base64url_salt() {
        let params = fast_params([0xABu8; 16]);
        let json = serde_json::to_value(&params).unwrap();
        assert_eq!(json["algorithm"], "argon2id");
        assert_eq!(json["m_cost_kib"], 64);
        assert_eq!(json["salt"], crate::encoding::b64_encode(&[0xABu8; 16]));
        let parsed: KdfParams = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, params);
    }
}
