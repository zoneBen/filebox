mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use common::fast_options;
use filebox_core::repo::VaultRepo;
use filebox_core::vault::VaultManager;
use filebox_mount::{OpenFlags, Vfs, VfsConfig, VfsOps, ROOT_INO};

fn shared_vfs() -> (tempfile::TempDir, Arc<Vfs>) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("vault");
    let session = VaultManager::create(&root, "concurrency-pass", fast_options()).unwrap();
    let repo = VaultRepo::new(session);
    let vfs = Arc::new(Vfs::new(repo, VfsConfig::default()));
    (tmp, vfs)
}

#[test]
fn concurrent_writes_through_vfs_handles() {
    let (_tmp, vfs) = shared_vfs();
    let (attr, fh) = vfs
        .create(ROOT_INO, "shared.bin", OpenFlags::read_write(), 0o644)
        .unwrap();
    vfs.release(fh).unwrap();
    let ino = attr.ino;

    let mut threads = Vec::new();
    for worker in 0u8..8 {
        let vfs = vfs.clone();
        threads.push(thread::spawn(move || {
            let fh = vfs.open(ino, OpenFlags::read_write()).unwrap();
            let payload = vec![worker + 1; 4096];
            let written = vfs.write(fh, worker as i64 * 4096, &payload).unwrap();
            assert_eq!(written, 4096);
            vfs.flush(fh).unwrap();
            vfs.release(fh).unwrap();
        }));
    }
    for thread in threads {
        thread.join().unwrap();
    }

    let info = vfs.getattr(ino).unwrap();
    assert_eq!(info.size, 8 * 4096);
    let reader = vfs.open(ino, OpenFlags::read_only()).unwrap();
    for worker in 0u8..8 {
        let chunk = vfs.read(reader, worker as i64 * 4096, 4096).unwrap();
        assert_eq!(chunk.len(), 4096);
        assert!(chunk.iter().all(|&b| b == worker + 1), "chunk {worker}");
    }
    vfs.release(reader).unwrap();
    assert_eq!(vfs.active_handle_count(), 0);
}

#[test]
fn concurrent_create_and_readdir_are_consistent() {
    let (_tmp, vfs) = shared_vfs();
    let dir = vfs.mkdir(ROOT_INO, "work", 0o755).unwrap();
    let dir_ino = dir.ino;

    let done = Arc::new(AtomicBool::new(false));
    let reader_vfs = vfs.clone();
    let reader_done = done.clone();
    let reader = thread::spawn(move || {
        let mut last_count = 0usize;
        while !reader_done.load(Ordering::SeqCst) {
            let entries = reader_vfs.readdir(dir_ino).unwrap();
            assert!(entries.len() >= last_count);
            last_count = entries.len();
            // Every listed entry must be lookuppable while it exists.
            for entry in entries {
                if let Ok(attr) = reader_vfs.lookup(dir_ino, &entry.name) {
                    assert_eq!(attr.ino, entry.ino);
                }
            }
        }
        last_count
    });

    let mut writers = Vec::new();
    for worker in 0..6u8 {
        let vfs = vfs.clone();
        writers.push(thread::spawn(move || {
            for index in 0..8u8 {
                let name = format!("f-{worker}-{index}.txt");
                let (attr, fh) = vfs
                    .create(dir_ino, &name, OpenFlags::read_write(), 0o644)
                    .unwrap();
                let payload = vec![worker.wrapping_mul(13).wrapping_add(index); 100];
                assert_eq!(vfs.write(fh, 0, &payload).unwrap(), payload.len() as u32);
                vfs.release(fh).unwrap();
                let looked = vfs.lookup(dir_ino, &name).unwrap();
                assert_eq!(looked.ino, attr.ino);
            }
        }));
    }
    for writer in writers {
        writer.join().unwrap();
    }
    done.store(true, Ordering::SeqCst);
    let _ = reader.join().unwrap();

    let entries = vfs.readdir(dir_ino).unwrap();
    assert_eq!(entries.len(), 48);
    for worker in 0..6u8 {
        for index in 0..8u8 {
            let name = format!("f-{worker}-{index}.txt");
            let attr = vfs.lookup(dir_ino, &name).unwrap();
            assert_eq!(attr.size, 100);
            let fh = vfs.open(attr.ino, OpenFlags::read_only()).unwrap();
            let data = vfs.read(fh, 0, 100).unwrap();
            let expected = vec![worker.wrapping_mul(13).wrapping_add(index); 100];
            assert_eq!(data, expected);
            vfs.release(fh).unwrap();
        }
    }
}

#[test]
fn concurrent_create_same_name_has_single_winner() {
    let (_tmp, vfs) = shared_vfs();
    let barrier = Arc::new(std::sync::Barrier::new(4));
    let mut threads = Vec::new();
    for _ in 0..4 {
        let vfs = vfs.clone();
        let barrier = barrier.clone();
        threads.push(thread::spawn(move || {
            barrier.wait();
            match vfs.create(ROOT_INO, "race.txt", OpenFlags::read_write(), 0o644) {
                Ok((_attr, fh)) => {
                    let _ = vfs.write(fh, 0, b"winner");
                    let _ = vfs.release(fh);
                    true
                }
                Err(filebox_mount::VfsError::AlreadyExists) => false,
                Err(other) => panic!("unexpected error: {other:?}"),
            }
        }));
    }
    let winners = threads
        .into_iter()
        .map(|t| t.join().unwrap())
        .filter(|won| *won)
        .count();
    assert_eq!(winners, 1);
    let attr = vfs.lookup(ROOT_INO, "race.txt").unwrap();
    assert_eq!(attr.size, 6);
}
