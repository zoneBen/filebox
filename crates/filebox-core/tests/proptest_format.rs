//! Property-based tests for format arithmetic, encryption and names.

use filebox_core::constants::{
    DEFAULT_CHUNK_EXP, FULL_CHUNK_CIPHERTEXT_LEN, MAX_NAME_ENCODED_LEN, MAX_NAME_PLAINTEXT_LEN,
};
use filebox_core::crypto::master_key::MasterKey;
use filebox_core::format::chunk::{decrypt_chunk, encrypt_chunk};
use filebox_core::format::dir_meta::{encode_dir_meta, parse_dir_meta};
use filebox_core::format::header::{
    ciphertext_size_from_plaintext_len, encode_header, parse_header,
    plaintext_size_from_ciphertext_len,
};
use filebox_core::format::name::{decrypt_name, encrypt_name, validate_plaintext_name};
use proptest::prelude::*;

fn valid_name_strategy() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            proptest::char::range('a', 'z'),
            proptest::char::range('A', 'Z'),
            proptest::char::range('0', '9'),
            Just(' '),
            Just('.'),
            Just('-'),
            Just('_'),
            Just('é'),
            Just('中'),
        ],
        1..=40,
    )
    .prop_map(|chars| chars.into_iter().collect::<String>())
    .prop_filter("valid FileBox plaintext name", |s| {
        s.len() <= MAX_NAME_PLAINTEXT_LEN && validate_plaintext_name(s).is_ok()
    })
}

proptest! {
    #[test]
    fn names_roundtrip_and_fit_disk_limit(
        name in valid_name_strategy(),
        key in any::<[u8; 64]>(),
        dir_id in any::<[u8; 16]>(),
    ) {
        let encoded = encrypt_name(&key, &dir_id, &name).unwrap();
        prop_assert!(encoded.len() <= MAX_NAME_ENCODED_LEN);
        prop_assert_eq!(decrypt_name(&key, &dir_id, &encoded).unwrap(), name.clone());
        // Deterministic.
        prop_assert_eq!(encrypt_name(&key, &dir_id, &name).unwrap(), encoded.clone());
        // Crossing a directory boundary fails.
        let mut other_dir = dir_id;
        other_dir[0] ^= 1;
        prop_assert!(decrypt_name(&key, &other_dir, &encoded).is_err());
    }

    #[test]
    fn chunk_encrypt_decrypt_roundtrip_and_tamper_detection(
        content_key in any::<[u8; 32]>(),
        file_id in any::<[u8; 16]>(),
        prefix in any::<[u8; 24]>(),
        chunk_index in any::<u32>(),
        nonce_seq in any::<u32>(),
        plaintext in proptest::collection::vec(any::<u8>(), 1..=4096),
        tamper_pos in any::<prop::sample::Index>(),
        tamper_bit in 0u8..8,
    ) {
        let ciphertext = encrypt_chunk(
            &content_key, &file_id, &prefix, chunk_index, nonce_seq, &plaintext,
        ).unwrap();
        prop_assert_eq!(ciphertext.len(), plaintext.len() + 20);
        prop_assert_eq!(
            decrypt_chunk(&content_key, &file_id, &prefix, chunk_index, &ciphertext).unwrap(),
            plaintext
        );

        // Any single-bit flip anywhere in the stored chunk must fail authentication.
        let mut tampered = ciphertext.clone();
        let pos = tamper_pos.index(tampered.len());
        tampered[pos] ^= 1 << tamper_bit;
        prop_assert!(decrypt_chunk(&content_key, &file_id, &prefix, chunk_index, &tampered).is_err());
    }

    #[test]
    fn header_roundtrip_and_single_bit_tamper_detection(
        mac_key in any::<[u8; 32]>(),
        file_id in any::<[u8; 16]>(),
        tamper_pos in any::<prop::sample::Index>(),
        tamper_bit in 0u8..8,
    ) {
        let bytes = encode_header(&mac_key, &file_id, DEFAULT_CHUNK_EXP).unwrap();
        let parsed = parse_header(&mac_key, &bytes).unwrap();
        prop_assert_eq!(parsed.file_id(), &file_id);
        prop_assert_eq!(parsed.chunk_exp(), DEFAULT_CHUNK_EXP);
        let expected_prefix: [u8; 24] = bytes[..24].try_into().unwrap();
        prop_assert_eq!(parsed.prefix(), &expected_prefix);

        let mut tampered = bytes;
        let pos = tamper_pos.index(tampered.len());
        tampered[pos] ^= 1 << tamper_bit;
        prop_assert!(parse_header(&mac_key, &tampered).is_err());
    }

    #[test]
    fn dir_meta_roundtrip_and_single_bit_tamper_detection(
        mac_key in any::<[u8; 32]>(),
        dir_id in any::<[u8; 16]>(),
        tamper_pos in any::<prop::sample::Index>(),
        tamper_bit in 0u8..8,
    ) {
        let bytes = encode_dir_meta(&mac_key, &dir_id);
        let parsed = parse_dir_meta(&mac_key, &bytes).unwrap();
        prop_assert_eq!(parsed.dir_id(), &dir_id);

        let mut tampered = bytes;
        let pos = tamper_pos.index(tampered.len());
        tampered[pos] ^= 1 << tamper_bit;
        prop_assert!(parse_dir_meta(&mac_key, &tampered).is_err());
    }

    #[test]
    fn ciphertext_size_roundtrips_for_arbitrary_plaintext_lengths(
        plaintext_len in 0u64..=2_000_000,
    ) {
        let ct_len = ciphertext_size_from_plaintext_len(plaintext_len).unwrap();
        prop_assert_eq!(plaintext_size_from_ciphertext_len(ct_len).unwrap(), plaintext_len);
        if plaintext_len > 0 {
            let chunks = plaintext_len.div_ceil(4096);
            prop_assert_eq!(ct_len, 40 + plaintext_len + chunks * 20);
            prop_assert!(ct_len - 40 >= 21);
            // Non-final chunks are full-sized.
            if chunks > 1 {
                prop_assert!(ct_len >= 40 + (FULL_CHUNK_CIPHERTEXT_LEN as u64) * (chunks - 1) + 21);
            }
        }
    }

    #[test]
    fn master_key_subkeys_are_deterministic(
        key in any::<[u8; 32]>(),
        vault_id in any::<[u8; 16]>(),
    ) {
        let master = MasterKey::from_bytes(key);
        let a = master.derive_subkeys(&vault_id).unwrap();
        let b = master.derive_subkeys(&vault_id).unwrap();
        prop_assert_eq!(a.content_key(), b.content_key());
        prop_assert_eq!(a.name_key(), b.name_key());
        prop_assert_eq!(a.mac_key(), b.mac_key());
        prop_assert_eq!(a.meta_key(), b.meta_key());
        // Subkeys are distinct from each other.
        prop_assert_ne!(a.content_key(), a.mac_key());
        prop_assert_ne!(a.mac_key(), a.meta_key());
        prop_assert_ne!(&a.name_key()[..32], a.content_key());
    }
}
