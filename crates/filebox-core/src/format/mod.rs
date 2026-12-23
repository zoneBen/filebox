//! Custom FileBox ciphertext format (v1).
//!
//! See `docs/03-crypto-format.md` for the authoritative specification.

pub mod chunk;
pub mod dir_meta;
pub mod header;
pub mod name;

pub use chunk::{
    decrypt_chunk, decrypt_chunk_version, encrypt_chunk, encrypt_chunk_version, fresh_nonce_seq,
    validate_chunk_storage_len,
};
pub use dir_meta::{encode_dir_meta, generate_dir_meta, parse_dir_meta, DirMeta};
pub use header::{
    chunk_ciphertext_offset, ciphertext_size_from_plaintext_len, encode_header, parse_header,
    plaintext_size_from_ciphertext_len, FileHeader,
};
pub use name::{decrypt_name, encrypt_name, validate_plaintext_name};
