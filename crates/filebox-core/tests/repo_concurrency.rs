mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use common::{p, TestVault};
use filebox_core::error::Error;
use filebox_core::repo::{OpenOptions, VaultRepo};

#[test]
fn concurrent_writes_to_shared_file_are_serialized() {
    let vault = TestVault::new();
    let path = p("shared.bin");
    vault.repo.create_file(&path).unwrap();
    let repo: VaultRepo = vault.repo.clone();

    let mut handles = Vec::new();
    for worker in 0u8..8 {
        let repo = repo.clone();
        let path = path.clone();
        handles.push(thread::spawn(move || {
            let handle = repo.open_file(&path, OpenOptions::read_write()).unwrap();
            let chunk = vec![worker + 1; 4096];
            handle.write_at(worker as u64 * 4096, &chunk).unwrap();
            handle.flush().unwrap();
            handle.close().unwrap();
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }

    let data = repo.read_file(&path).unwrap();
    assert_eq!(data.len(), 8 * 4096);
    for worker in 0u8..8 {
        let start = worker as usize * 4096;
        assert!(
            data[start..start + 4096].iter().all(|&b| b == worker + 1),
            "chunk {worker} was corrupted"
        );
    }
}

#[test]
fn concurrent_create_same_path_has_single_winner() {
    let vault = TestVault::new();
    let repo = vault.repo.clone();
    let path = p("race.bin");
    let barrier = Arc::new(Barrier::new(2));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let repo = repo.clone();
        let path = path.clone();
        let barrier = barrier.clone();
        handles.push(thread::spawn(move || {
            barrier.wait();
            match repo.create_file(&path) {
                Ok(handle) => {
                    handle.write_at(0, b"winner").unwrap();
                    handle.close().unwrap();
                    Ok(())
                }
                Err(err) => Err(err),
            }
        }));
    }
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let ok_count = results.iter().filter(|r| r.is_ok()).count();
    let exists_count = results
        .iter()
        .filter(|r| matches!(r, Err(Error::AlreadyExists)))
        .count();
    assert_eq!(ok_count, 1);
    assert_eq!(exists_count, 1);
    assert_eq!(repo.read_file(&path).unwrap(), b"winner");
}

#[test]
fn concurrent_tree_mutations_and_reads() {
    let vault = TestVault::new();
    let repo = vault.repo.clone();
    repo.create_dir(&p("work")).unwrap();

    let done = Arc::new(AtomicBool::new(false));
    let reader_done = done.clone();
    let reader_repo = repo.clone();
    let reader = thread::spawn(move || {
        let dir = p("work");
        let mut saw_error = false;
        while !reader_done.load(Ordering::SeqCst) {
            if reader_repo.read_dir(&dir).is_err() {
                saw_error = true;
                break;
            }
            if reader_repo.stat(&p("work")).is_err() {
                saw_error = true;
                break;
            }
        }
        saw_error
    });

    let mut writers = Vec::new();
    for worker in 0..6u8 {
        let repo = repo.clone();
        writers.push(thread::spawn(move || {
            for index in 0..15u8 {
                let path = p(&format!("work/f-{worker}-{index}.txt"));
                let payload = vec![worker.wrapping_mul(17).wrapping_add(index); 128];
                repo.write_file(&path, &payload).unwrap();
                assert_eq!(repo.read_file(&path).unwrap(), payload);
            }
        }));
    }
    for writer in writers {
        writer.join().unwrap();
    }
    done.store(true, Ordering::SeqCst);
    let reader_saw_error = reader.join().unwrap();
    assert!(!reader_saw_error, "reader observed an error during writes");

    let entries = repo.read_dir(&p("work")).unwrap();
    assert_eq!(entries.len(), 90);
    for worker in 0..6u8 {
        for index in 0..15u8 {
            let path = p(&format!("work/f-{worker}-{index}.txt"));
            let expected = vec![worker.wrapping_mul(17).wrapping_add(index); 128];
            assert_eq!(repo.read_file(&path).unwrap(), expected);
        }
    }
}

#[test]
fn parallel_writes_to_distinct_files() {
    let vault = TestVault::new();
    let repo = vault.repo.clone();
    repo.create_dir(&p("many")).unwrap();
    let mut handles = Vec::new();
    for worker in 0..8u16 {
        let repo = repo.clone();
        handles.push(thread::spawn(move || {
            for j in 0..10u16 {
                let path = p(&format!("many/{worker}-{j}.bin"));
                let data: Vec<u8> = (0..5000)
                    .map(|i| ((i as u16 + worker * 10 + j) % 251) as u8)
                    .collect();
                repo.write_file(&path, &data).unwrap();
                assert_eq!(repo.read_file(&path).unwrap(), data);
            }
        }));
    }
    for handle in handles {
        handle.join().unwrap();
    }
    let entries = repo.read_dir(&p("many")).unwrap();
    assert_eq!(entries.len(), 80);
}
