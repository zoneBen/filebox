mod common;

use common::{fast_options, find_cipher_file, p, TestVault};
use filebox_core::constants::{FILE_HEADER_LEN, MAX_PLAINTEXT_SIZE};
use filebox_core::error::Error;
use filebox_core::format::ciphertext_size_from_plaintext_len;
use filebox_core::repo::{EntryKind, OpenOptions};

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

#[test]
fn create_write_read_roundtrip_and_ciphertext_layout() {
    let vault = TestVault::new();
    let path = vault.path("hello.txt");

    let handle = vault.repo.create_file(&path).unwrap();
    assert_eq!(handle.path(), path);
    assert_eq!(handle.size().unwrap(), 0);
    assert_eq!(handle.write_at(0, b"hello").unwrap(), 5);
    handle.sync_all().unwrap();
    handle.close().unwrap();

    let info = vault.repo.stat(&path).unwrap();
    assert_eq!(info.kind, EntryKind::File);
    assert_eq!(info.size, 5);
    assert_eq!(info.ciphertext_size, 40 + 5 + 20);
    assert_eq!(vault.repo.read_file(&path).unwrap(), b"hello");

    // Ciphertext on disk is opaque, authentic-looking, and correctly sized.
    let cipher_path = find_cipher_file(&vault.root);
    let raw = std::fs::read(&cipher_path).unwrap();
    assert!(raw.starts_with(b"FBX1"));
    assert_eq!(raw.len() as u64, 65);
    assert!(!raw.windows(5).any(|w| w == b"hello"));

    // A fresh repository over a re-unlocked session sees the same data.
    let session = filebox_core::vault::VaultManager::unlock(&vault.root, "test-password").unwrap();
    let repo2 = filebox_core::repo::VaultRepo::new(session);
    assert_eq!(repo2.read_file(&path).unwrap(), b"hello");
}

#[test]
fn empty_file_and_zero_length_operations() {
    let vault = TestVault::new();
    let path = vault.path("empty.bin");
    let handle = vault.repo.create_file(&path).unwrap();
    assert_eq!(handle.size().unwrap(), 0);
    let mut buf = [0u8; 8];
    assert_eq!(handle.read_at(0, &mut buf).unwrap(), 0);
    assert_eq!(handle.write_at(0, b"").unwrap(), 0);
    assert_eq!(handle.size().unwrap(), 0);
    handle.close().unwrap();

    let info = vault.repo.stat(&path).unwrap();
    assert_eq!(info.size, 0);
    assert_eq!(info.ciphertext_size, FILE_HEADER_LEN as u64);
    assert_eq!(vault.repo.read_file(&path).unwrap(), Vec::<u8>::new());

    let cipher_path = find_cipher_file(&vault.root);
    assert_eq!(std::fs::read(&cipher_path).unwrap().len(), 40);
}

#[test]
fn write_across_chunks_and_random_reads() {
    let vault = TestVault::new();
    let path = vault.path("big.bin");
    let data = pattern(10_000);

    vault.repo.write_file(&path, &data).unwrap();
    let info = vault.repo.stat(&path).unwrap();
    assert_eq!(info.size, 10_000);
    assert_eq!(
        info.ciphertext_size,
        ciphertext_size_from_plaintext_len(10_000).unwrap()
    );
    assert_eq!(info.ciphertext_size, 40 + 10_000 + 3 * 20);
    assert_eq!(vault.repo.read_file(&path).unwrap(), data);

    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_only())
        .unwrap();
    for offset in [
        0usize, 1, 100, 4095, 4096, 4097, 8191, 8192, 9999, 10_000, 50_000,
    ] {
        let mut buf = [0u8; 128];
        let n = handle.read_at(offset as u64, &mut buf).unwrap();
        let expected_end = (offset + 128).min(data.len());
        let expected_start = offset.min(data.len());
        let expected = if expected_start >= expected_end {
            &[][..]
        } else {
            &data[expected_start..expected_end]
        };
        assert_eq!(n, expected.len(), "offset {offset}");
        assert_eq!(&buf[..n], expected, "offset {offset}");
    }
    // Zero-length read buffer always yields 0.
    let mut empty: [u8; 0] = [];
    assert_eq!(handle.read_at(0, &mut empty).unwrap(), 0);
    drop(handle);

    // Unaligned overwrite crossing the first chunk boundary.
    let overwrite = vec![0xEEu8; 200];
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    assert_eq!(handle.write_at(4000, &overwrite).unwrap(), 200);
    drop(handle);
    let mut expected = data.clone();
    expected[4000..4200].copy_from_slice(&overwrite);
    assert_eq!(vault.repo.read_file(&path).unwrap(), expected);
    assert_eq!(vault.repo.stat(&path).unwrap().size, 10_000);

    // Extend beyond the current end with a non-aligned tail.
    let tail = vec![0x77u8; 5000];
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    assert_eq!(handle.write_at(10_000, &tail).unwrap(), 5000);
    handle.close().unwrap();
    expected.extend_from_slice(&tail);
    assert_eq!(vault.repo.read_file(&path).unwrap(), expected);
    assert_eq!(vault.repo.stat(&path).unwrap().size, 15_000);
}

#[test]
fn write_beyond_eof_zero_fills_gap() {
    let vault = TestVault::new();
    let path = vault.path("sparseish.bin");

    // From empty file with non-zero offset.
    let handle = vault.repo.create_file(&path).unwrap();
    handle.write_at(5000, b"tail").unwrap();
    handle.close().unwrap();
    let data = vault.repo.read_file(&path).unwrap();
    assert_eq!(data.len(), 5004);
    assert!(data[..5000].iter().all(|&b| b == 0));
    assert_eq!(&data[5000..], b"tail");

    // From an existing short final chunk (size 100 -> write at 5000).
    let path2 = vault.path("gap.bin");
    vault.repo.write_file(&path2, &[1u8; 100]).unwrap();
    let handle = vault
        .repo
        .open_file(&path2, OpenOptions::read_write())
        .unwrap();
    handle.write_at(5000, b"z").unwrap();
    handle.close().unwrap();
    let data = vault.repo.read_file(&path2).unwrap();
    assert_eq!(data.len(), 5001);
    assert!(data[..100].iter().all(|&b| b == 1));
    assert!(data[100..5000].iter().all(|&b| b == 0));
    assert_eq!(data[5000], b'z');

    // Writing at an exact 4096 boundary from a short file pads the old chunk.
    let path3 = vault.path("boundary.bin");
    vault.repo.write_file(&path3, &[2u8; 100]).unwrap();
    let handle = vault
        .repo
        .open_file(&path3, OpenOptions::read_write())
        .unwrap();
    handle.write_at(4096, b"x").unwrap();
    handle.close().unwrap();
    let data = vault.repo.read_file(&path3).unwrap();
    assert_eq!(data.len(), 4097);
    assert!(data[..100].iter().all(|&b| b == 2));
    assert!(data[100..4096].iter().all(|&b| b == 0));
    assert_eq!(data[4096], b'x');

    // Empty file, exact boundary write.
    let path4 = vault.path("empty-boundary.bin");
    let handle = vault.repo.create_file(&path4).unwrap();
    handle.write_at(4096, b"q").unwrap();
    handle.close().unwrap();
    let data = vault.repo.read_file(&path4).unwrap();
    assert_eq!(data.len(), 4097);
    assert!(data[..4096].iter().all(|&b| b == 0));
    assert_eq!(data[4096], b'q');
}

#[test]
fn truncate_unaligned_boundaries_and_extend() {
    let vault = TestVault::new();
    let path = vault.path("trunc.bin");
    let data = pattern(10_000);
    vault.repo.write_file(&path, &data).unwrap();

    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    // Shrink inside a chunk.
    handle.set_len(5000).unwrap();
    assert_eq!(handle.size().unwrap(), 5000);
    drop(handle);
    assert_eq!(vault.repo.read_file(&path).unwrap(), data[..5000]);
    assert_eq!(
        vault.repo.stat(&path).unwrap().ciphertext_size,
        40 + 5000 + 2 * 20
    );

    // Shrink to an exact chunk boundary.
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    handle.set_len(4096).unwrap();
    drop(handle);
    assert_eq!(vault.repo.read_file(&path).unwrap(), data[..4096]);
    assert_eq!(vault.repo.stat(&path).unwrap().ciphertext_size, 4156);

    // Shrink to zero.
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    handle.set_len(0).unwrap();
    drop(handle);
    assert_eq!(vault.repo.read_file(&path).unwrap(), Vec::<u8>::new());
    assert_eq!(vault.repo.stat(&path).unwrap().ciphertext_size, 40);

    // Grow from zero fills zeros.
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    handle.set_len(4095).unwrap();
    drop(handle);
    assert_eq!(vault.repo.read_file(&path).unwrap(), vec![0u8; 4095]);
    assert_eq!(vault.repo.stat(&path).unwrap().ciphertext_size, 4155);

    // Extend past chunk boundaries from a non-aligned size.
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    handle.set_len(9000).unwrap();
    handle.write_at(0, b"abc").unwrap();
    handle.close().unwrap();
    let mut expected = vec![0u8; 9000];
    expected[..3].copy_from_slice(b"abc");
    assert_eq!(vault.repo.read_file(&path).unwrap(), expected);

    // Truncating to no-op size keeps data.
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    handle.set_len(9000).unwrap();
    drop(handle);
    assert_eq!(vault.repo.read_file(&path).unwrap(), expected);

    // Read-only handle cannot truncate.
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_only())
        .unwrap();
    assert!(matches!(
        handle.set_len(10),
        Err(Error::PermissionDenied(_))
    ));
}

#[test]
fn append_mode_writes_at_eof() {
    let vault = TestVault::new();
    let path = vault.path("append.log");
    vault.repo.write_file(&path, b"abc").unwrap();

    let handle = vault
        .repo
        .open_file(
            &path,
            OpenOptions {
                write: true,
                append: true,
                ..OpenOptions::default()
            },
        )
        .unwrap();
    handle.write_at(0, b"def").unwrap();
    handle.write_at(999, b"ghi").unwrap();
    handle.close().unwrap();
    assert_eq!(vault.repo.read_file(&path).unwrap(), b"abcdefghi");
}

#[test]
fn handle_permission_and_open_errors() {
    let vault = TestVault::new();
    let path = vault.path("perm.txt");
    vault.repo.write_file(&path, b"data").unwrap();

    let ro = vault
        .repo
        .open_file(&path, OpenOptions::read_only())
        .unwrap();
    assert!(matches!(
        ro.write_at(0, b"x"),
        Err(Error::PermissionDenied(_))
    ));
    assert!(matches!(ro.set_len(1), Err(Error::PermissionDenied(_))));
    let mut buf = [0u8; 4];
    assert_eq!(ro.read_at(0, &mut buf).unwrap(), 4);
    drop(ro);

    let wo = vault
        .repo
        .open_file(&path, OpenOptions::write_only())
        .unwrap();
    assert!(matches!(
        wo.read_at(0, &mut buf),
        Err(Error::PermissionDenied(_))
    ));
    assert!(matches!(wo.read_to_end(), Err(Error::PermissionDenied(_))));
    assert_eq!(wo.size().unwrap(), 4);
    wo.write_at(0, b"DATA").unwrap();
    drop(wo);
    assert_eq!(vault.repo.read_file(&path).unwrap(), b"DATA");

    assert!(matches!(
        vault
            .repo
            .open_file(&p("missing.txt"), OpenOptions::read_only()),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        vault.repo.create_file(&path),
        Err(Error::AlreadyExists)
    ));
    assert!(matches!(
        vault.repo.open_file(&p(""), OpenOptions::read_only()),
        Err(Error::IsADirectory)
    ));
    assert!(matches!(
        vault
            .repo
            .open_file(&p("missing/child.txt"), OpenOptions::read_only()),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        vault.repo.open_file(
            &p("missing/child.txt"),
            OpenOptions {
                read: true,
                write: true,
                create: true,
                ..OpenOptions::default()
            }
        ),
        Err(Error::NotFound)
    ));

    // Parent is a file -> NotADirectory.
    assert!(matches!(
        vault
            .repo
            .open_file(&p("perm.txt/child"), OpenOptions::read_only()),
        Err(Error::NotADirectory)
    ));

    // Opening a directory path as a file.
    vault.repo.create_dir(&p("dir")).unwrap();
    assert!(matches!(
        vault.repo.open_file(&p("dir"), OpenOptions::read_only()),
        Err(Error::IsADirectory)
    ));

    // Default OpenOptions is invalid.
    assert!(matches!(
        vault.repo.open_file(&path, OpenOptions::default()),
        Err(Error::InvalidArgument(_))
    ));
}

#[test]
fn shared_handles_see_each_others_writes() {
    let vault = TestVault::new();
    let path = vault.path("shared.bin");
    vault.repo.create_file(&path).unwrap();

    let h1 = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    let h2 = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    h1.write_at(0, b"hello").unwrap();
    assert_eq!(h2.size().unwrap(), 5);
    let mut buf = [0u8; 5];
    assert_eq!(h2.read_at(0, &mut buf).unwrap(), 5);
    assert_eq!(&buf, b"hello");
    h2.write_at(5, b" world").unwrap();
    let mut all = [0u8; 11];
    assert_eq!(h1.read_at(0, &mut all).unwrap(), 11);
    assert_eq!(&all, b"hello world");

    // Truncating through one handle is visible via the other.
    h1.set_len(5).unwrap();
    assert_eq!(h2.size().unwrap(), 5);
    drop(h1);
    drop(h2);
    assert_eq!(vault.repo.read_file(&path).unwrap(), b"hello");
}

#[test]
fn tampered_ciphertext_is_rejected() {
    let vault = TestVault::new();
    let path = vault.path("tamper.bin");
    let data = pattern(5000);
    vault.repo.write_file(&path, &data).unwrap();
    let cipher_path = find_cipher_file(&vault.root);

    // Flip a byte inside chunk 0's ciphertext body (after header + seq).
    let mut raw = std::fs::read(&cipher_path).unwrap();
    raw[40 + 4 + 10] ^= 0x01;
    std::fs::write(&cipher_path, &raw).unwrap();

    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_only())
        .unwrap();
    // Chunk 1 (offset 4096) remains intact and readable.
    let mut buf = [0u8; 16];
    assert_eq!(handle.read_at(4096, &mut buf).unwrap(), 16);
    assert_eq!(&buf, &data[4096..4112]);
    // Chunk 0 fails authentication.
    let mut full = vec![0u8; 5000];
    assert!(matches!(
        handle.read_at(0, &mut full),
        Err(Error::CorruptFile(_))
    ));
    drop(handle);

    // Tampering the header breaks open/stat directly.
    let mut raw = std::fs::read(&cipher_path).unwrap();
    raw[10] ^= 0x01;
    std::fs::write(&cipher_path, &raw).unwrap();
    assert!(matches!(
        vault.repo.open_file(&path, OpenOptions::read_only()),
        Err(Error::CorruptFile(_))
    ));
    assert!(matches!(vault.repo.stat(&path), Err(Error::CorruptFile(_))));
}

#[test]
fn file_too_large_is_rejected() {
    let vault = TestVault::new();
    let path = vault.path("max.bin");
    let handle = vault.repo.create_file(&path).unwrap();
    assert!(matches!(
        handle.write_at(MAX_PLAINTEXT_SIZE, b"x"),
        Err(Error::FileTooLarge)
    ));
    assert!(matches!(
        handle.write_at(MAX_PLAINTEXT_SIZE - 1, b"xy"),
        Err(Error::FileTooLarge)
    ));
    assert!(matches!(
        handle.set_len(MAX_PLAINTEXT_SIZE + 1),
        Err(Error::FileTooLarge)
    ));
}

#[test]
fn name_limits_enforced_on_path_parse() {
    let long_ok = "a".repeat(174);
    assert!(p(&long_ok).file_name() == Some(long_ok.as_str()));
    let long_bad = "a".repeat(175);
    assert!(matches!(
        filebox_core::repo::PlainRelPath::parse(&long_bad),
        Err(Error::NameTooLong { len: 175, max: 174 })
    ));
}

#[test]
fn write_file_overwrites_and_truncates() {
    let vault = TestVault::new();
    let path = vault.path("overwrite.bin");
    vault.repo.write_file(&path, &[9u8; 5000]).unwrap();
    vault.repo.write_file(&path, b"short").unwrap();
    assert_eq!(vault.repo.read_file(&path).unwrap(), b"short");
    assert_eq!(vault.repo.stat(&path).unwrap().size, 5);
    // Overwriting with an empty payload leaves an empty file.
    vault.repo.write_file(&path, b"").unwrap();
    assert_eq!(vault.repo.read_file(&path).unwrap(), Vec::<u8>::new());
    assert_eq!(vault.repo.stat(&path).unwrap().size, 0);
    // Unlock/reopen sanity with cheap options.
    let _ = fast_options();
}
