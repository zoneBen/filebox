mod common;

use std::time::{Duration, UNIX_EPOCH};

use common::{p, raw_entries, TestVault};
use filebox_core::error::Error;
use filebox_core::repo::{DirEntry, EntryKind, OpenOptions};

fn names(entries: &[DirEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.name.as_str()).collect()
}

#[test]
fn encrypted_tree_structure_and_visibility() {
    let vault = TestVault::new();
    let root = p("");
    assert_eq!(vault.repo.read_dir(&root).unwrap(), Vec::<DirEntry>::new());
    let root_stat = vault.repo.stat(&root).unwrap();
    assert_eq!(root_stat.kind, EntryKind::Directory);
    assert_eq!(root_stat.path, root);

    // Raw root contains vault bookkeeping and root dir metadata.
    let raw_root_names: Vec<String> = std::fs::read_dir(&vault.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(raw_root_names.contains(&".filebox".to_string()));
    assert!(raw_root_names.contains(&".filebox-dir".to_string()));
    assert_eq!(raw_root_names.len(), 2);

    vault.repo.create_dir(&p("docs")).unwrap();
    vault
        .repo
        .write_file(&p("docs/note.txt"), b"secret content")
        .unwrap();

    // Directory name on disk is encrypted (not literal "docs").
    let raw_root_names: Vec<String> = std::fs::read_dir(&vault.root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != ".filebox" && n != ".filebox-dir")
        .collect();
    assert_eq!(raw_root_names.len(), 1);
    assert_ne!(raw_root_names[0], "docs");
    assert!(!raw_root_names[0].contains("docs"));

    let dir_entries = vault.repo.read_dir(&p("docs")).unwrap();
    assert_eq!(names(&dir_entries), vec!["note.txt"]);
    assert_eq!(dir_entries[0].kind, EntryKind::File);
    let file_entries = vault.repo.read_dir(&p("")).unwrap();
    assert_eq!(names(&file_entries), vec!["docs"]);
    assert_eq!(file_entries[0].kind, EntryKind::Directory);

    let stat = vault.repo.stat(&p("docs/note.txt")).unwrap();
    assert_eq!(stat.kind, EntryKind::File);
    assert_eq!(stat.size, b"secret content".len() as u64);
    assert!(stat.modified.is_some());

    // Read raw encrypted file name inside docs: not "note.txt".
    let dir_path = raw_entries(&vault.root)
        .into_iter()
        .find(|path| path.is_dir())
        .expect("encrypted docs directory");
    let inner: Vec<String> = std::fs::read_dir(&dir_path)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(inner.contains(&".filebox-dir".to_string()));
    assert_eq!(inner.len(), 2);
    assert!(!inner
        .iter()
        .any(|name| name == "note.txt" || name.contains("note")));
}

#[test]
fn mkdir_and_rmdir_semantics() {
    let vault = TestVault::new();
    vault.repo.create_dir(&p("a")).unwrap();
    vault.repo.create_dir(&p("a/b")).unwrap();
    assert!(matches!(
        vault.repo.create_dir(&p("a")),
        Err(Error::AlreadyExists)
    ));
    assert!(matches!(
        vault.repo.create_dir(&p("missing/child")),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        vault.repo.create_dir(&p("")),
        Err(Error::AlreadyExists)
    ));

    vault.repo.write_file(&p("file"), b"x").unwrap();
    assert!(matches!(
        vault.repo.create_dir(&p("file")),
        Err(Error::AlreadyExists)
    ));
    assert!(matches!(
        vault.repo.create_dir(&p("file/child")),
        Err(Error::NotADirectory)
    ));

    assert!(matches!(
        vault.repo.remove_dir(&p("a")),
        Err(Error::DirectoryNotEmpty)
    ));
    assert!(matches!(
        vault.repo.remove_dir(&p("file")),
        Err(Error::NotADirectory)
    ));
    assert!(matches!(
        vault.repo.remove_dir(&p("")),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        vault.repo.remove_dir(&p("nope")),
        Err(Error::NotFound)
    ));

    vault.repo.remove_dir(&p("a/b")).unwrap();
    assert!(matches!(vault.repo.stat(&p("a/b")), Err(Error::NotFound)));
    assert_eq!(
        vault.repo.read_dir(&p("a")).unwrap(),
        Vec::<DirEntry>::new()
    );
    vault.repo.remove_dir(&p("a")).unwrap();
    assert_eq!(names(&vault.repo.read_dir(&p("")).unwrap()), vec!["file"]);

    // Removing an empty directory leaves no ciphertext directory behind.
    let raw_dirs = raw_entries(&vault.root)
        .into_iter()
        .filter(|p| p.is_dir())
        .count();
    assert_eq!(raw_dirs, 0);
}

#[test]
fn file_operations_and_errors() {
    let vault = TestVault::new();
    vault.repo.write_file(&p("a.txt"), b"one").unwrap();
    assert!(matches!(
        vault.repo.create_file(&p("a.txt")),
        Err(Error::AlreadyExists)
    ));
    assert!(matches!(
        vault.repo.remove_file(&p("missing")),
        Err(Error::NotFound)
    ));
    vault.repo.create_dir(&p("dir")).unwrap();
    assert!(matches!(
        vault.repo.remove_file(&p("dir")),
        Err(Error::IsADirectory)
    ));
    assert!(matches!(
        vault.repo.remove_file(&p("")),
        Err(Error::IsADirectory)
    ));
    vault.repo.remove_file(&p("a.txt")).unwrap();
    assert!(matches!(vault.repo.stat(&p("a.txt")), Err(Error::NotFound)));
    assert_eq!(
        vault.repo.read_dir(&p("")).unwrap(),
        vec![DirEntry {
            name: "dir".into(),
            kind: EntryKind::Directory
        }]
    );
}

#[test]
fn rename_files_directories_and_overwrite() {
    let vault = TestVault::new();
    vault.repo.create_dir(&p("src")).unwrap();
    vault.repo.create_dir(&p("dst")).unwrap();
    vault.repo.write_file(&p("src/a.txt"), b"alpha").unwrap();

    // Same-directory rename.
    vault.repo.rename(&p("src/a.txt"), &p("src/b.txt")).unwrap();
    assert_eq!(vault.repo.read_file(&p("src/b.txt")).unwrap(), b"alpha");
    assert!(matches!(
        vault.repo.stat(&p("src/a.txt")),
        Err(Error::NotFound)
    ));
    assert_eq!(
        names(&vault.repo.read_dir(&p("src")).unwrap()),
        vec!["b.txt"]
    );

    // Cross-directory rename.
    vault.repo.rename(&p("src/b.txt"), &p("dst/c.txt")).unwrap();
    assert_eq!(vault.repo.read_file(&p("dst/c.txt")).unwrap(), b"alpha");
    assert_eq!(vault.repo.read_dir(&p("src")).unwrap(), vec![]);

    // Overwrite an existing file.
    vault.repo.write_file(&p("dst/x.txt"), b"old").unwrap();
    vault.repo.write_file(&p("src/y.txt"), b"new").unwrap();
    vault.repo.rename(&p("src/y.txt"), &p("dst/x.txt")).unwrap();
    assert_eq!(vault.repo.read_file(&p("dst/x.txt")).unwrap(), b"new");
    assert!(matches!(
        vault.repo.stat(&p("src/y.txt")),
        Err(Error::NotFound)
    ));

    // Missing source / root / type mismatches.
    assert!(matches!(
        vault.repo.rename(&p("nope"), &p("dst/z")),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        vault.repo.rename(&p(""), &p("dst/z")),
        Err(Error::InvalidArgument(_))
    ));
    vault.repo.create_dir(&p("dst/dir")).unwrap();
    assert!(matches!(
        vault.repo.rename(&p("dst/x.txt"), &p("dst/dir")),
        Err(Error::IsADirectory)
    ));
    assert!(matches!(
        vault.repo.rename(&p("src"), &p("dst/x.txt")),
        Err(Error::NotADirectory)
    ));
    // Rename to identical path succeeds.
    vault.repo.rename(&p("dst/x.txt"), &p("dst/x.txt")).unwrap();

    // Directory rename with subtree, including into itself rejection.
    vault.repo.create_dir(&p("src/sub")).unwrap();
    vault
        .repo
        .write_file(&p("src/sub/deep.txt"), b"deep value")
        .unwrap();
    assert!(matches!(
        vault.repo.rename(&p("src"), &p("src/inner")),
        Err(Error::InvalidArgument(_))
    ));
    vault.repo.rename(&p("src"), &p("moved")).unwrap();
    assert_eq!(
        vault.repo.read_file(&p("moved/sub/deep.txt")).unwrap(),
        b"deep value"
    );
    assert!(matches!(
        vault.repo.stat(&p("src/sub/deep.txt")),
        Err(Error::NotFound)
    ));
    assert_eq!(
        names(&vault.repo.read_dir(&p("moved")).unwrap()),
        vec!["sub"]
    );
    // Cache was cleared for renamed directory; old ciphertext path must not resolve.
    assert!(matches!(
        vault.repo.read_dir(&p("src")),
        Err(Error::NotFound)
    ));

    // Directory onto non-empty directory fails; onto empty directory works.
    vault.repo.create_dir(&p("empty-dst")).unwrap();
    vault.repo.create_dir(&p("full-dst")).unwrap();
    vault.repo.write_file(&p("full-dst/f"), b"data").unwrap();
    assert!(matches!(
        vault.repo.rename(&p("moved/sub"), &p("full-dst")),
        Err(Error::DirectoryNotEmpty)
    ));
    vault.repo.rename(&p("moved/sub"), &p("empty-dst")).unwrap();
    assert_eq!(
        vault.repo.read_file(&p("empty-dst/deep.txt")).unwrap(),
        b"deep value"
    );
    assert_eq!(vault.repo.read_dir(&p("moved")).unwrap(), vec![]);
}

#[test]
fn rename_while_open_tracks_path() {
    let vault = TestVault::new();
    vault.repo.write_file(&p("open.txt"), b"initial").unwrap();
    let handle = vault
        .repo
        .open_file(&p("open.txt"), OpenOptions::read_write())
        .unwrap();
    vault
        .repo
        .rename(&p("open.txt"), &p("renamed.txt"))
        .unwrap();
    assert_eq!(handle.path(), p("renamed.txt"));
    handle.write_at(0, b"X").unwrap();
    drop(handle);
    assert_eq!(vault.repo.read_file(&p("renamed.txt")).unwrap(), b"Xnitial");
    assert!(matches!(
        vault.repo.stat(&p("open.txt")),
        Err(Error::NotFound)
    ));
}

#[test]
fn lazy_delete_with_open_handles() {
    let vault = TestVault::new();
    let path = p("del.txt");
    vault.repo.write_file(&path, b"keep me").unwrap();
    let h1 = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();
    let h2 = vault
        .repo
        .open_file(&path, OpenOptions::read_only())
        .unwrap();

    vault.repo.remove_file(&path).unwrap();

    // Entry is hidden immediately.
    assert!(matches!(vault.repo.stat(&path), Err(Error::NotFound)));
    assert!(matches!(vault.repo.read_file(&path), Err(Error::NotFound)));
    assert_eq!(vault.repo.read_dir(&p("")).unwrap(), vec![]);
    assert!(matches!(
        vault.repo.remove_file(&path),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        vault.repo.rename(&path, &p("other.txt")),
        Err(Error::NotFound)
    ));
    // Creating the same name while pending is rejected.
    assert!(matches!(
        vault.repo.create_file(&path),
        Err(Error::AlreadyExists)
    ));
    // Renaming onto a pending-deleted destination is rejected.
    vault.repo.write_file(&p("other.txt"), b"other").unwrap();
    assert!(matches!(
        vault.repo.rename(&p("other.txt"), &path),
        Err(Error::AlreadyExists)
    ));

    // Existing handles remain usable and share state.
    let mut buf = [0u8; 7];
    assert_eq!(h1.read_at(0, &mut buf).unwrap(), 7);
    assert_eq!(&buf, b"keep me");
    h1.write_at(7, b"!").unwrap();
    assert_eq!(h2.size().unwrap(), 8);

    // One handle still open: ciphertext still present on disk.
    drop(h1);
    assert_eq!(vault.repo.read_dir(&p("")).unwrap().len(), 1); // other.txt only
    let raw_after_one_drop = common::find_cipher_files(&vault.root);
    assert_eq!(raw_after_one_drop.len(), 2);

    // Last handle closes: ciphertext is physically removed.
    drop(h2);
    let raw_after_last = common::find_cipher_files(&vault.root);
    assert_eq!(raw_after_last.len(), 1); // only other.txt remains

    // Name can now be recreated.
    vault.repo.write_file(&path, b"fresh").unwrap();
    assert_eq!(vault.repo.read_file(&path).unwrap(), b"fresh");
}

#[test]
fn pending_delete_blocks_rmdir_and_cleans_up() {
    let vault = TestVault::new();
    vault.repo.create_dir(&p("pd")).unwrap();
    let file = p("pd/f.txt");
    vault.repo.write_file(&file, b"pending").unwrap();
    let handle = vault
        .repo
        .open_file(&file, OpenOptions::read_only())
        .unwrap();
    vault.repo.remove_file(&file).unwrap();

    assert!(matches!(
        vault.repo.remove_dir(&p("pd")),
        Err(Error::DirectoryNotEmpty)
    ));
    assert_eq!(vault.repo.read_dir(&p("pd")).unwrap(), vec![]);

    drop(handle);

    // Pending deletion is cleaned up when the last handle closes.
    let cipher_dirs: Vec<_> = raw_entries(&vault.root)
        .into_iter()
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(cipher_dirs.len(), 1);
    let inside: Vec<String> = std::fs::read_dir(&cipher_dirs[0])
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(inside, vec![".filebox-dir".to_string()]);

    vault.repo.remove_dir(&p("pd")).unwrap();
    assert_eq!(vault.repo.read_dir(&p("")).unwrap(), vec![]);
}

#[cfg(unix)]
#[test]
fn pending_delete_survives_dir_rename() {
    let vault = TestVault::new();
    vault.repo.create_dir(&p("pd")).unwrap();
    let file = p("pd/f.txt");
    vault.repo.write_file(&file, b"pending").unwrap();
    let handle = vault
        .repo
        .open_file(&file, OpenOptions::read_only())
        .unwrap();
    vault.repo.remove_file(&file).unwrap();

    // Rename the parent directory while the file is pending deletion.
    vault.repo.rename(&p("pd"), &p("pd2")).unwrap();
    assert_eq!(handle.path(), p("pd2/f.txt"));
    assert_eq!(vault.repo.read_dir(&p("pd2")).unwrap(), vec![]);
    drop(handle);

    // Pending deletion cleaned up at the new ciphertext location.
    assert_eq!(vault.repo.read_dir(&p("pd2")).unwrap(), vec![]);
    let cipher_dirs: Vec<_> = raw_entries(&vault.root)
        .into_iter()
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(cipher_dirs.len(), 1);
    let inside: Vec<String> = std::fs::read_dir(&cipher_dirs[0])
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(inside, vec![".filebox-dir".to_string()]);

    vault.repo.remove_dir(&p("pd2")).unwrap();
    assert_eq!(vault.repo.read_dir(&p("")).unwrap(), vec![]);
}

#[cfg(unix)]
#[test]
fn open_file_inside_directory_tracks_directory_rename() {
    let vault = TestVault::new();
    vault.repo.create_dir(&p("d1")).unwrap();
    let path = p("d1/g.txt");
    vault.repo.write_file(&path, b"hello").unwrap();
    let handle = vault
        .repo
        .open_file(&path, OpenOptions::read_write())
        .unwrap();

    vault.repo.rename(&p("d1"), &p("d2")).unwrap();
    assert_eq!(handle.path(), p("d2/g.txt"));
    handle.write_at(5, b" world").unwrap();
    drop(handle);
    assert_eq!(
        vault.repo.read_file(&p("d2/g.txt")).unwrap(),
        b"hello world"
    );
    assert!(matches!(
        vault.repo.stat(&p("d1/g.txt")),
        Err(Error::NotFound)
    ));

    // Deleting through the renamed path while a handle is open works too.
    let handle = vault
        .repo
        .open_file(&p("d2/g.txt"), OpenOptions::read_only())
        .unwrap();
    vault.repo.remove_file(&p("d2/g.txt")).unwrap();
    assert!(matches!(
        vault.repo.stat(&p("d2/g.txt")),
        Err(Error::NotFound)
    ));
    drop(handle);
    assert_eq!(vault.repo.read_dir(&p("d2")).unwrap(), vec![]);
}

#[test]
fn long_and_non_ascii_names_roundtrip() {
    let vault = TestVault::new();
    let max_name = "a".repeat(174);
    let max_path = p(&max_name);
    vault.repo.write_file(&max_path, b"max").unwrap();
    assert_eq!(vault.repo.read_file(&max_path).unwrap(), b"max");
    assert_eq!(
        names(&vault.repo.read_dir(&p("")).unwrap()),
        vec![max_name.as_str()]
    );

    let dir_name = "中".repeat(58); // 174 UTF-8 bytes
    let dir = p(&dir_name);
    vault.repo.create_dir(&dir).unwrap();
    let file = p(&format!("{dir_name}/中文 文件.txt"));
    vault.repo.write_file(&file, "内容".as_bytes()).unwrap();
    assert_eq!(vault.repo.read_file(&file).unwrap(), "内容".as_bytes());
    assert_eq!(
        names(&vault.repo.read_dir(&dir).unwrap()),
        vec!["中文 文件.txt"]
    );

    let too_long = "b".repeat(175);
    assert!(filebox_core::repo::PlainRelPath::parse(&too_long).is_err());
    for bad in [".filebox", ".filebox-dir", "a\0b", "a//b", "a/../b"] {
        assert!(
            filebox_core::repo::PlainRelPath::parse(bad).is_err(),
            "expected rejection: {bad:?}"
        );
    }
}

#[test]
fn corrupt_dir_meta_and_unknown_ciphertext_names_are_reported() {
    let vault = TestVault::new();
    vault.repo.create_dir(&p("c")).unwrap();
    vault.repo.write_file(&p("c/f.txt"), b"data").unwrap();

    // Corrupt the nested directory metadata, clear the cache, then observe failure.
    let raw_dirs: Vec<_> = raw_entries(&vault.root)
        .into_iter()
        .filter(|p| p.is_dir())
        .collect();
    assert_eq!(raw_dirs.len(), 1);
    let meta_path = raw_dirs[0].join(".filebox-dir");
    let mut meta = std::fs::read(&meta_path).unwrap();
    meta[10] ^= 1;
    std::fs::write(&meta_path, &meta).unwrap();
    vault.repo.clear_dir_cache();

    assert!(matches!(
        vault.repo.read_dir(&p("c")),
        Err(Error::CorruptFile(_))
    ));
    assert!(matches!(
        vault.repo.stat(&p("c")),
        Err(Error::CorruptFile(_))
    ));
    assert!(matches!(
        vault.repo.read_file(&p("c/f.txt")),
        Err(Error::CorruptFile(_))
    ));

    // Unknown raw ciphertext-name entries are skipped (and logged) so one
    // corrupt/foreign entry cannot break the whole directory listing.
    let vault2 = TestVault::new();
    vault2.repo.write_file(&p("good.txt"), b"ok").unwrap();
    std::fs::write(vault2.root.join("not!valid"), b"junk").unwrap();
    std::fs::write(vault2.root.join("AAAA"), b"junk").unwrap();
    assert_eq!(
        names(&vault2.repo.read_dir(&p("")).unwrap()),
        vec!["good.txt"]
    );
    let vault3 = TestVault::new();
    std::fs::write(vault3.root.join("AAAA"), b"junk").unwrap();
    assert!(vault3.repo.read_dir(&p("")).unwrap().is_empty());
}

#[test]
fn set_times_updates_underlying_metadata() {
    let vault = TestVault::new();
    let path = p("times.txt");
    vault.repo.write_file(&path, b"timestamped").unwrap();

    let atime = UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    let mtime = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    vault
        .repo
        .set_times(&path, Some(atime), Some(mtime))
        .unwrap();
    let info = vault.repo.stat(&path).unwrap();
    assert_eq!(info.modified, Some(mtime));
    assert_eq!(info.accessed, Some(atime));

    // Updating only mtime preserves the access time.
    let mtime2 = UNIX_EPOCH + Duration::from_secs(1_650_000_000);
    vault.repo.set_times(&path, None, Some(mtime2)).unwrap();
    let info = vault.repo.stat(&path).unwrap();
    assert_eq!(info.modified, Some(mtime2));
    assert_eq!(info.accessed, Some(atime));

    // Updating only atime preserves the modification time.
    let atime2 = UNIX_EPOCH + Duration::from_secs(1_550_000_000);
    vault.repo.set_times(&path, Some(atime2), None).unwrap();
    let info = vault.repo.stat(&path).unwrap();
    assert_eq!(info.modified, Some(mtime2));
    assert_eq!(info.accessed, Some(atime2));

    // No-op update succeeds; missing path is NotFound.
    vault.repo.set_times(&path, None, None).unwrap();
    assert!(matches!(
        vault
            .repo
            .set_times(&p("missing"), Some(atime), Some(mtime)),
        Err(Error::NotFound)
    ));
}
