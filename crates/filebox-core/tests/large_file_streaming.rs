mod common;

use common::TestVault;
use filebox_core::repo::OpenOptions;

/// Moderate multi-megabyte round-trip guarding against 32-bit size math,
/// chunk-boundary bugs and accidental full-file buffering regressions.
#[test]
fn multi_megabyte_file_roundtrip_and_ciphertext_overhead() {
    let vault = TestVault::new();
    let path = vault.path("large.bin");
    let total: usize = 4 * 1024 * 1024 + 123;
    let block: Vec<u8> = (0..64 * 1024).map(|i| ((i * 31) % 251) as u8).collect();

    let handle = vault.repo.create_file(&path).unwrap();
    let mut written = 0usize;
    while written < total {
        let chunk_len = (total - written).min(block.len());
        let n = handle
            .write_at(written as u64, &block[..chunk_len])
            .unwrap();
        assert_eq!(n, chunk_len);
        written += n;
    }
    handle.sync_all().unwrap();
    handle.close().unwrap();

    let info = vault.repo.stat(&path).unwrap();
    assert_eq!(info.size, total as u64);
    let chunks = (total as u64).div_ceil(4096);
    assert_eq!(info.ciphertext_size, 40 + total as u64 + chunks * 20);

    // Read across a chunk boundary.
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_only())
        .unwrap();
    let mut buf = vec![0u8; 9000];
    let read = handle.read_at(4090, &mut buf).unwrap();
    assert_eq!(read, 9000);
    let expected: Vec<u8> = (4090..4090 + 9000)
        .map(|offset| block[offset % block.len()])
        .collect();
    assert_eq!(&buf[..read], expected.as_slice());

    // Reopen from a fresh unlock and verify size/head/tail.
    let session = filebox_core::vault::VaultManager::unlock(&vault.root, "test-password").unwrap();
    let repo2 = filebox_core::repo::VaultRepo::new(session);
    let head = repo2.read_file(&path).unwrap();
    assert_eq!(head.len(), total);
    assert_eq!(&head[..block.len()], block.as_slice());
    let tail_start = total - 1024;
    let expected_tail: Vec<u8> = (tail_start..total)
        .map(|offset| block[offset % block.len()])
        .collect();
    assert_eq!(&head[tail_start..], expected_tail.as_slice());
}
