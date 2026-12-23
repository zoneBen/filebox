//! Golden-vector tests pinning format v1 behavior to `fixtures/format_vectors/v1.json`.

use filebox_core::constants::FORMAT_VERSION;
use filebox_core::crypto::kdf::KdfParams;
use filebox_core::crypto::mac::hmac_sha256_16;
use filebox_core::crypto::master_key::MasterKey;
use filebox_core::encoding::{b64_decode, hex_decode, hex_encode};
use filebox_core::format::chunk::{
    decrypt_chunk, decrypt_chunk_version, encrypt_chunk, encrypt_chunk_version,
};
use filebox_core::format::dir_meta::{encode_dir_meta, parse_dir_meta};
use filebox_core::format::header::{encode_header, encode_header_v1, parse_header};
use filebox_core::format::name::{decrypt_name, encrypt_name};

const VECTORS_JSON_V1: &str = include_str!("../../../fixtures/format_vectors/v1.json");
const VECTORS_JSON: &str = include_str!("../../../fixtures/format_vectors/v2.json");

fn hex_to_array<const N: usize>(value: &serde_json::Value, field: &str) -> [u8; N] {
    let text = value[field].as_str().expect("hex string");
    let bytes = hex_decode(text).expect("valid hex");
    bytes
        .as_slice()
        .try_into()
        .unwrap_or_else(|_| panic!("{field} must be {N} bytes"))
}

fn hex(value: &serde_json::Value) -> Vec<u8> {
    hex_decode(value.as_str().expect("hex string")).expect("valid hex")
}

#[test]
fn format_version_matches_fixture() {
    let root: serde_json::Value = serde_json::from_str(VECTORS_JSON).expect("fixture JSON");
    assert_eq!(FORMAT_VERSION, 2);
    assert_eq!(root["format_version"], FORMAT_VERSION);
    let legacy: serde_json::Value = serde_json::from_str(VECTORS_JSON_V1).expect("v1 fixture JSON");
    assert_eq!(legacy["format_version"], 1);
}

#[test]
fn subkey_derivation_matches_vector() {
    let root: serde_json::Value = serde_json::from_str(VECTORS_JSON).unwrap();
    let master_bytes = hex_to_array::<32>(&root, "master_key_hex");
    let vault_id = hex_to_array::<16>(&root, "vault_id_hex");
    let subkeys = MasterKey::from_bytes(master_bytes)
        .derive_subkeys(&vault_id)
        .unwrap();
    let expected = &root["subkeys"];
    assert_eq!(hex_encode(subkeys.content_key()), expected["content_hex"]);
    assert_eq!(hex_encode(subkeys.name_key()), expected["name_hex"]);
    assert_eq!(hex_encode(subkeys.mac_key()), expected["mac_hex"]);
    assert_eq!(hex_encode(subkeys.meta_key()), expected["meta_hex"]);
}

#[test]
fn kdf_kek_matches_vector() {
    let root: serde_json::Value = serde_json::from_str(VECTORS_JSON).unwrap();
    let vector = &root["kdf_vector"];
    let params: KdfParams = serde_json::from_value(vector["params"].clone()).expect("params");
    let kek = params
        .derive_kek(vector["password"].as_str().unwrap().as_bytes())
        .unwrap();
    let expected = b64_decode(vector["kek_b64"].as_str().unwrap()).unwrap();
    assert_eq!(&kek[..], expected.as_slice());
}

#[test]
fn mac_name_header_dir_meta_and_chunk_match_vectors() {
    let root: serde_json::Value = serde_json::from_str(VECTORS_JSON).unwrap();
    let master = MasterKey::from_bytes(hex_to_array::<32>(&root, "master_key_hex"));
    let vault_id = hex_to_array::<16>(&root, "vault_id_hex");
    let subkeys = master.derive_subkeys(&vault_id).unwrap();

    // HMAC vector
    let mac_vec = &root["mac_vector"];
    let data = mac_vec["data_ascii"].as_str().unwrap().as_bytes();
    assert_eq!(
        hex_encode(&hmac_sha256_16(subkeys.mac_key(), data)),
        mac_vec["tag_hex"]
    );

    // Directory metadata vector
    let dir_id: [u8; 16] = hex_to_array(&root["dir_meta"], "dir_id_hex");
    let dir_meta_bytes = hex(&root["dir_meta"]["bytes_hex"]);
    assert_eq!(
        encode_dir_meta(subkeys.mac_key(), &dir_id),
        dir_meta_bytes.as_slice()
    );
    assert_eq!(
        parse_dir_meta(subkeys.mac_key(), &dir_meta_bytes)
            .unwrap()
            .dir_id(),
        &dir_id
    );

    // File name vector
    let name_plaintext = root["name"]["plaintext"].as_str().unwrap();
    let name_encoded = root["name"]["encoded"].as_str().unwrap();
    assert_eq!(
        encrypt_name(subkeys.name_key(), &dir_id, name_plaintext).unwrap(),
        name_encoded
    );
    assert_eq!(
        decrypt_name(subkeys.name_key(), &dir_id, name_encoded).unwrap(),
        name_plaintext
    );

    // Legacy v1 file header vector (kept readable for upgrade compatibility).
    let legacy: serde_json::Value = serde_json::from_str(VECTORS_JSON_V1).unwrap();
    let file_id: [u8; 16] = hex_to_array(&legacy["file"], "file_id_hex");
    let chunk_exp = legacy["file"]["chunk_exp"].as_u64().unwrap() as u8;
    let header_bytes = hex(&legacy["file"]["header_hex"]);
    assert_eq!(
        encode_header_v1(subkeys.mac_key(), &file_id, chunk_exp).unwrap(),
        header_bytes.as_slice()
    );
    let header = parse_header(subkeys.mac_key(), &header_bytes).unwrap();
    assert_eq!(header.format_version(), 1);
    assert_eq!(header.file_id(), &file_id);
    assert_eq!(header.chunk_exp(), chunk_exp);
    assert_eq!(
        hex_encode(header.prefix()),
        legacy["file"]["header_prefix_hex"]
    );

    // Legacy v1 chunk vector.
    let chunk = &legacy["chunk"];
    let index = chunk["index"].as_u64().unwrap() as u32;
    let nonce_seq = chunk["nonce_seq"].as_u64().unwrap() as u32;
    let plaintext = chunk["plaintext_ascii"].as_str().unwrap().as_bytes();
    let ciphertext = hex(&chunk["ciphertext_hex"]);
    let prefix: [u8; 24] = hex_to_array(&legacy["file"], "header_prefix_hex");
    assert_eq!(
        encrypt_chunk_version(
            1,
            subkeys.content_key(),
            &file_id,
            &prefix,
            index,
            nonce_seq,
            plaintext
        )
        .unwrap(),
        ciphertext
    );
    assert_eq!(
        decrypt_chunk_version(
            1,
            subkeys.content_key(),
            &file_id,
            &prefix,
            index,
            &ciphertext
        )
        .unwrap(),
        plaintext
    );
}

#[test]
fn v2_header_and_chunk_match_vectors() {
    let root: serde_json::Value = serde_json::from_str(VECTORS_JSON).unwrap();
    let master = MasterKey::from_bytes(hex_to_array::<32>(&root, "master_key_hex"));
    let vault_id = hex_to_array::<16>(&root, "vault_id_hex");
    let subkeys = master.derive_subkeys(&vault_id).unwrap();
    let file_id: [u8; 16] = hex_to_array(&root["file"], "file_id_hex");
    let chunk_exp = root["file"]["chunk_exp"].as_u64().unwrap() as u8;
    let header_bytes = hex(&root["file"]["header_hex"]);
    assert_eq!(
        encode_header(subkeys.mac_key(), &file_id, chunk_exp).unwrap(),
        header_bytes.as_slice()
    );
    let header = parse_header(subkeys.mac_key(), &header_bytes).unwrap();
    assert_eq!(header.format_version(), FORMAT_VERSION);
    assert_eq!(header.file_id(), &file_id);
    assert_eq!(
        hex_encode(header.prefix()),
        root["file"]["header_prefix_hex"]
    );

    let chunk = &root["chunk"];
    let index = chunk["index"].as_u64().unwrap() as u32;
    let nonce_seq = chunk["nonce_seq"].as_u64().unwrap() as u32;
    let plaintext = chunk["plaintext_ascii"].as_str().unwrap().as_bytes();
    let ciphertext = hex(&chunk["ciphertext_hex"]);
    let prefix: [u8; 24] = hex_to_array(&root["file"], "header_prefix_hex");
    assert_eq!(
        encrypt_chunk(
            subkeys.content_key(),
            &file_id,
            &prefix,
            index,
            nonce_seq,
            plaintext
        )
        .unwrap(),
        ciphertext
    );
    assert_eq!(
        decrypt_chunk(subkeys.content_key(), &file_id, &prefix, index, &ciphertext).unwrap(),
        plaintext
    );

    // Moving the same ciphertext to another chunk index must fail (nonce + AAD).
    assert!(decrypt_chunk(
        subkeys.content_key(),
        &file_id,
        &prefix,
        index + 1,
        &ciphertext
    )
    .is_err());
}
