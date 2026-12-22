mod common;

use std::collections::BTreeMap;

use common::{p, TestVault};
use filebox_core::error::Error;
use filebox_core::repo::OpenOptions;
use proptest::prelude::*;

const PATHS: [&str; 4] = ["a.bin", "b.bin", "d/c.bin", "d/e/f.bin"];

#[derive(Debug, Clone)]
enum Op {
    Write {
        slot: usize,
        offset: u16,
        data: Vec<u8>,
    },
    Truncate {
        slot: usize,
        len: u16,
    },
    Remove {
        slot: usize,
    },
    Rename {
        from: usize,
        to: usize,
    },
}

fn op_strategy() -> impl Strategy<Value = Op> {
    let slot = 0usize..PATHS.len();
    let slot2 = slot.clone();
    prop_oneof![
        (
            slot.clone(),
            0u16..9000,
            proptest::collection::vec(any::<u8>(), 0..1500),
        )
            .prop_map(|(slot, offset, data)| Op::Write { slot, offset, data }),
        (slot.clone(), 0u16..12000).prop_map(|(slot, len)| Op::Truncate { slot, len }),
        slot.clone().prop_map(|slot| Op::Remove { slot }),
        (slot, slot2).prop_map(|(from, to)| Op::Rename { from, to }),
    ]
}

fn model_write(entry: &mut Vec<u8>, offset: usize, data: &[u8]) {
    let end = offset + data.len();
    if entry.len() < end {
        entry.resize(end, 0);
    }
    entry[offset..end].copy_from_slice(data);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn random_file_operations_match_in_memory_model(ops in proptest::collection::vec(op_strategy(), 1..=14)) {
        let vault = TestVault::new();
        vault.repo.create_dir(&p("d")).unwrap();
        vault.repo.create_dir(&p("d/e")).unwrap();
        let repo = &vault.repo;
        let mut model: BTreeMap<usize, Vec<u8>> = BTreeMap::new();

        for op in ops {
            match op {
                Op::Write { slot, offset, data } => {
                    let path = p(PATHS[slot]);
                    let handle = repo.open_file(
                        &path,
                        OpenOptions {
                            read: true,
                            write: true,
                            create: true,
                            ..OpenOptions::default()
                        },
                    )?;
                    let written = handle.write_at(offset as u64, &data)?;
                    prop_assert_eq!(written, data.len());
                    handle.close()?;
                    let entry = model.entry(slot).or_default();
                    model_write(entry, offset as usize, &data);
                }
                Op::Truncate { slot, len } => {
                    let path = p(PATHS[slot]);
                    let len = len as usize;
                    if let Some(entry) = model.get_mut(&slot) {
                        let handle = repo.open_file(&path, OpenOptions::read_write())?;
                        handle.set_len(len as u64)?;
                        drop(handle);
                        entry.resize(len, 0);
                    } else {
                        let result = repo.open_file(&path, OpenOptions::read_only());
                        prop_assert!(matches!(result, Err(Error::NotFound)));
                    }
                }
                Op::Remove { slot } => {
                    let path = p(PATHS[slot]);
                    if model.remove(&slot).is_some() {
                        repo.remove_file(&path)?;
                    } else {
                        let result = repo.remove_file(&path);
                        prop_assert!(matches!(result, Err(Error::NotFound)));
                    }
                }
                Op::Rename { from, to } => {
                    let from_path = p(PATHS[from]);
                    let to_path = p(PATHS[to]);
                    if from == to {
                        if model.contains_key(&from) {
                            repo.rename(&from_path, &to_path)?;
                        } else {
                            let result = repo.rename(&from_path, &to_path);
                            prop_assert!(matches!(result, Err(Error::NotFound)));
                        }
                    } else if let Some(data) = model.remove(&from) {
                        repo.rename(&from_path, &to_path)?;
                        model.insert(to, data);
                    } else {
                        let result = repo.rename(&from_path, &to_path);
                        prop_assert!(matches!(result, Err(Error::NotFound)));
                    }
                }
            }

            // After every operation, all tracked files must match the model.
            for (slot, path_str) in PATHS.iter().enumerate() {
                let path = p(path_str);
                match model.get(&slot) {
                    Some(expected) => {
                        let info = repo.stat(&path)?;
                        prop_assert_eq!(info.size, expected.len() as u64);
                        let actual = repo.read_file(&path)?;
                        prop_assert_eq!(&actual, expected);
                    }
                    None => {
                        let result = repo.stat(&path);
                        prop_assert!(matches!(result, Err(Error::NotFound)));
                    }
                }
            }
        }
    }
}
