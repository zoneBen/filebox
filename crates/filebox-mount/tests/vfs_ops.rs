mod common;

use std::time::{Duration, UNIX_EPOCH};

use common::{p, TestVault};
use filebox_mount::{
    FileKind, OpenFlags, PathChangeKind, RenameFlags, SetAttr, Target, VfsConfig, VfsError, VfsOps,
    ROOT_INO,
};

fn assert_not_found<T: std::fmt::Debug>(result: Result<T, VfsError>) {
    assert!(matches!(result, Err(VfsError::NotFound)), "got {result:?}");
}

#[test]
fn root_lookup_special_names_and_reserved_names() {
    let tv = TestVault::new();
    let root = tv.root();
    let root_attr = tv.vfs.getattr(root).unwrap();
    assert_eq!(root_attr.ino, ROOT_INO);
    assert_eq!(root_attr.kind, FileKind::Directory);
    assert_eq!(root_attr.perm, 0o755);
    assert_eq!(root_attr.nlink, 2);
    assert_eq!(root_attr.uid, 1000);
    assert_eq!(root_attr.gid, 1000);
    assert_eq!(tv.vfs.parent_ino(root).unwrap(), root);

    let dot = tv.vfs.lookup(root, ".").unwrap();
    assert_eq!(dot.ino, root);
    let dotdot = tv.vfs.lookup(root, "..").unwrap();
    assert_eq!(dotdot.ino, root);

    assert_not_found(tv.vfs.lookup(root, "missing"));
    assert_not_found(tv.vfs.lookup(root, ".filebox"));
    assert_not_found(tv.vfs.lookup(root, ".filebox-dir"));
    assert!(matches!(
        tv.vfs.lookup(root, "a/b"),
        Err(VfsError::InvalidName)
    ));
    assert!(matches!(
        tv.vfs.lookup(root, "a\0b"),
        Err(VfsError::InvalidName)
    ));
    let long = "a".repeat(175);
    assert!(matches!(
        tv.vfs.lookup(root, &long),
        Err(VfsError::NameTooLong)
    ));

    // Reserved and invalid names are rejected on creation.
    assert!(matches!(
        tv.vfs
            .create(root, ".filebox", OpenFlags::read_write(), 0o644),
        Err(VfsError::PermissionDenied)
    ));
    assert!(matches!(
        tv.vfs
            .create(root, ".filebox-dir", OpenFlags::read_write(), 0o644),
        Err(VfsError::PermissionDenied)
    ));
    assert!(matches!(
        tv.vfs.mkdir(root, ".filebox", 0o755),
        Err(VfsError::PermissionDenied)
    ));
    assert!(matches!(
        tv.vfs.create(root, "a/b", OpenFlags::read_write(), 0o644),
        Err(VfsError::InvalidName)
    ));
    assert!(matches!(
        tv.vfs.create(root, &long, OpenFlags::read_write(), 0o644),
        Err(VfsError::NameTooLong)
    ));
    assert!(tv.vfs.readdir(root).unwrap().is_empty());

    // getattr on unknown inode is NotFound.
    assert_not_found(tv.vfs.getattr(999_999));
}

#[test]
fn mkdir_readdir_and_lookup_inode_stability() {
    let tv = TestVault::new();
    let root = tv.root();
    let docs = tv.vfs.mkdir(root, "docs", 0o755).unwrap();
    assert_eq!(docs.kind, FileKind::Directory);
    assert_ne!(docs.ino, ROOT_INO);
    assert_eq!(docs.perm, 0o755);
    assert_eq!(tv.vfs.parent_ino(docs.ino).unwrap(), root);

    let looked = tv.vfs.lookup(root, "docs").unwrap();
    assert_eq!(looked.ino, docs.ino);
    let entries = tv.vfs.readdir(root).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].ino, docs.ino);
    assert_eq!(entries[0].name, "docs");
    assert_eq!(entries[0].kind, FileKind::Directory);
    assert!(tv.vfs.readdir(docs.ino).unwrap().is_empty());

    assert!(matches!(
        tv.vfs.mkdir(root, "docs", 0o755),
        Err(VfsError::AlreadyExists)
    ));
    assert!(matches!(
        tv.vfs.mkdir(root, ".filebox-dir", 0o755),
        Err(VfsError::PermissionDenied)
    ));
    assert!(matches!(tv.vfs.lookup(docs.ino, "..").unwrap().ino, 1));

    // A file inside the directory gets a stable inode and attributes.
    let (attr, fh) = tv
        .vfs
        .create(docs.ino, "note.txt", OpenFlags::read_write(), 0o644)
        .unwrap();
    assert_eq!(attr.kind, FileKind::File);
    assert_eq!(attr.size, 0);
    assert_eq!(attr.perm, 0o644);
    assert_eq!(tv.vfs.write(fh, 0, b"hello").unwrap(), 5);
    tv.vfs.flush(fh).unwrap();
    tv.vfs.fsync(fh).unwrap();
    tv.vfs.release(fh).unwrap();

    let looked = tv.vfs.lookup(docs.ino, "note.txt").unwrap();
    assert_eq!(looked.ino, attr.ino);
    assert_eq!(looked.size, 5);
    let entries = tv.vfs.readdir(docs.ino).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].ino, attr.ino);
    assert_eq!(entries[0].name, "note.txt");
    assert_eq!(entries[0].kind, FileKind::File);
}

#[test]
fn open_read_write_truncate_and_handles() {
    let tv = TestVault::new();
    let root = tv.root();
    let (attr, fh) = tv
        .vfs
        .create(root, "data.bin", OpenFlags::read_write(), 0o644)
        .unwrap();

    let data: Vec<u8> = (0..9000).map(|i| (i % 251) as u8).collect();
    assert_eq!(tv.vfs.write(fh, 0, &data).unwrap(), data.len() as u32);
    assert_eq!(tv.vfs.getattr(attr.ino).unwrap().size, 9000);

    // Reads at various offsets/sizes.
    assert_eq!(tv.vfs.read(fh, 0, 10).unwrap(), data[..10]);
    assert_eq!(tv.vfs.read(fh, 4090, 20).unwrap(), data[4090..4110]);
    assert_eq!(tv.vfs.read(fh, 8990, 100).unwrap(), data[8990..]);
    assert!(tv.vfs.read(fh, 9000, 10).unwrap().is_empty());
    assert!(tv.vfs.read(fh, 999_999, 10).unwrap().is_empty());
    assert!(tv.vfs.read(fh, 0, 0).unwrap().is_empty());
    assert!(matches!(
        tv.vfs.read(fh, -1, 10),
        Err(VfsError::InvalidArgument(_))
    ));
    assert!(matches!(
        tv.vfs.write(fh, -1, b"x"),
        Err(VfsError::InvalidArgument(_))
    ));

    // Shared handle sees writes; truncate through another open handle.
    let fh2 = tv.vfs.open(attr.ino, OpenFlags::read_write()).unwrap();
    assert_eq!(tv.vfs.write(fh2, 4096, b"XYZ").unwrap(), 3);
    assert_eq!(tv.vfs.read(fh, 4096, 3).unwrap(), b"XYZ");
    tv.vfs.truncate(Target::Handle(fh2), 5000).unwrap();
    assert_eq!(tv.vfs.getattr(attr.ino).unwrap().size, 5000);
    assert_eq!(tv.vfs.read(fh, 4999, 10).unwrap().len(), 1);

    // Truncate by inode.
    tv.vfs.truncate(Target::Inode(attr.ino), 100).unwrap();
    assert_eq!(tv.vfs.getattr(attr.ino).unwrap().size, 100);

    tv.vfs.release(fh).unwrap();
    tv.vfs.release(fh2).unwrap();
    assert_eq!(tv.vfs.active_handle_count(), 0);

    // Released handles are invalid.
    assert!(matches!(
        tv.vfs.read(fh, 0, 10),
        Err(VfsError::InvalidHandle)
    ));
    assert!(matches!(
        tv.vfs.write(fh, 0, b"x"),
        Err(VfsError::InvalidHandle)
    ));
    assert!(matches!(tv.vfs.flush(fh), Err(VfsError::InvalidHandle)));
    assert!(matches!(tv.vfs.fsync(fh), Err(VfsError::InvalidHandle)));
    assert!(matches!(tv.vfs.release(fh), Err(VfsError::InvalidHandle)));

    // Reopen read-only: reading works, writing/truncating is denied.
    let ro = tv.vfs.open(attr.ino, OpenFlags::read_only()).unwrap();
    assert_eq!(tv.vfs.read(ro, 0, 100).unwrap().len(), 100);
    assert!(matches!(
        tv.vfs.write(ro, 0, b"x"),
        Err(VfsError::PermissionDenied)
    ));
    assert!(matches!(
        tv.vfs.truncate(Target::Handle(ro), 1),
        Err(VfsError::PermissionDenied)
    ));
    tv.vfs.release(ro).unwrap();

    // Open with O_TRUNC resets the file size.
    let trunc = tv
        .vfs
        .open(
            attr.ino,
            OpenFlags {
                write: true,
                read: true,
                truncate: true,
                ..OpenFlags::default()
            },
        )
        .unwrap();
    assert_eq!(tv.vfs.getattr(attr.ino).unwrap().size, 0);
    tv.vfs.release(trunc).unwrap();
}

#[test]
fn write_only_read_only_and_append_create_flags() {
    let tv = TestVault::new();
    let root = tv.root();

    // Create with a write-only handle: writes work, reads are denied.
    let (attr, wo) = tv
        .vfs
        .create(root, "wo.bin", OpenFlags::write_only(), 0o644)
        .unwrap();
    assert_eq!(tv.vfs.write(wo, 0, b"abc").unwrap(), 3);
    assert!(matches!(
        tv.vfs.read(wo, 0, 10),
        Err(VfsError::PermissionDenied)
    ));
    tv.vfs.release(wo).unwrap();

    // Create with a read-only handle: creation works, writes are denied.
    let (_ro_attr, ro) = tv
        .vfs
        .create(root, "ro.bin", OpenFlags::read_only(), 0o644)
        .unwrap();
    assert!(tv.vfs.read(ro, 0, 10).unwrap().is_empty());
    assert!(matches!(
        tv.vfs.write(ro, 0, b"x"),
        Err(VfsError::PermissionDenied)
    ));
    tv.vfs.release(ro).unwrap();

    // Append flag writes at EOF regardless of the offset argument.
    let app = tv
        .vfs
        .open(
            attr.ino,
            OpenFlags {
                write: true,
                append: true,
                ..OpenFlags::default()
            },
        )
        .unwrap();
    tv.vfs.write(app, 0, b"def").unwrap();
    tv.vfs.write(app, 999, b"ghi").unwrap();
    tv.vfs.release(app).unwrap();
    let ro = tv.vfs.open(attr.ino, OpenFlags::read_only()).unwrap();
    assert_eq!(tv.vfs.read(ro, 0, 100).unwrap(), b"abcdefghi");
    tv.vfs.release(ro).unwrap();

    // Open on a missing inode/name is rejected, create on existing too.
    assert!(matches!(
        tv.vfs
            .create(root, "wo.bin", OpenFlags::read_write(), 0o644),
        Err(VfsError::AlreadyExists)
    ));
    assert!(matches!(
        tv.vfs.open(999_999, OpenFlags::read_only()),
        Err(VfsError::NotFound)
    ));
    // Invalid flags on open/create.
    assert!(matches!(
        tv.vfs.open(attr.ino, OpenFlags::default()),
        Err(VfsError::InvalidArgument(_))
    ));
    assert!(matches!(
        tv.vfs.create(root, "badflags", OpenFlags::default(), 0o644),
        Err(VfsError::InvalidArgument(_))
    ));
    // Opening a directory as a file.
    let dir = tv.vfs.mkdir(root, "dir", 0o755).unwrap();
    assert!(matches!(
        tv.vfs.open(dir.ino, OpenFlags::read_only()),
        Err(VfsError::IsADirectory)
    ));
}

#[test]
fn rename_and_overwrite_semantics() {
    let tv = TestVault::new();
    let root = tv.root();
    let dir_a = tv.vfs.mkdir(root, "a", 0o755).unwrap();
    let dir_b = tv.vfs.mkdir(root, "b", 0o755).unwrap();
    let (file_attr, fh) = tv
        .vfs
        .create(dir_a.ino, "f.txt", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(fh, 0, b"alpha").unwrap();
    tv.vfs.release(fh).unwrap();

    tv.vfs
        .rename(
            dir_a.ino,
            "f.txt",
            dir_a.ino,
            "g.txt",
            RenameFlags::default(),
        )
        .unwrap();
    assert_not_found(tv.vfs.lookup(dir_a.ino, "f.txt"));
    let g = tv.vfs.lookup(dir_a.ino, "g.txt").unwrap();
    assert_eq!(g.ino, file_attr.ino);
    assert_eq!(g.size, 5);

    // Cross-directory rename preserves inode and content.
    tv.vfs
        .rename(
            dir_a.ino,
            "g.txt",
            dir_b.ino,
            "h.txt",
            RenameFlags::default(),
        )
        .unwrap();
    let h = tv.vfs.lookup(dir_b.ino, "h.txt").unwrap();
    assert_eq!(h.ino, file_attr.ino);
    let fh = tv.vfs.open(h.ino, OpenFlags::read_only()).unwrap();
    assert_eq!(tv.vfs.read(fh, 0, 100).unwrap(), b"alpha");
    tv.vfs.release(fh).unwrap();

    // Directory rename updates descendant inode mappings.
    let sub = tv.vfs.mkdir(dir_b.ino, "sub", 0o755).unwrap();
    let (leaf, leaf_fh) = tv
        .vfs
        .create(sub.ino, "leaf.bin", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(leaf_fh, 0, b"leaf").unwrap();
    tv.vfs.release(leaf_fh).unwrap();
    tv.vfs
        .rename(root, "b", root, "moved", RenameFlags::default())
        .unwrap();
    // The inode mapping now resolves through the new directory path.
    let moved_sub = tv.vfs.lookup(ROOT_INO, "moved").unwrap();
    assert_eq!(moved_sub.ino, dir_b.ino);
    let moved_sub_lookup = tv.vfs.lookup(moved_sub.ino, "sub").unwrap();
    assert_eq!(moved_sub_lookup.ino, sub.ino);
    let leaf_lookup = tv.vfs.lookup(moved_sub_lookup.ino, "leaf.bin").unwrap();
    assert_eq!(leaf_lookup.ino, leaf.ino);
    let fh = tv.vfs.open(leaf.ino, OpenFlags::read_only()).unwrap();
    assert_eq!(tv.vfs.read(fh, 0, 100).unwrap(), b"leaf");
    tv.vfs.release(fh).unwrap();
    assert_not_found(tv.vfs.lookup(root, "b"));

    // RENAME_NOREPLACE fails when destination exists.
    let (x, xh) = tv
        .vfs
        .create(root, "x.txt", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(xh, 0, b"old").unwrap();
    tv.vfs.release(xh).unwrap();
    let (y, yh) = tv
        .vfs
        .create(root, "y.txt", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(yh, 0, b"new").unwrap();
    tv.vfs.release(yh).unwrap();
    assert!(matches!(
        tv.vfs.rename(
            root,
            "y.txt",
            root,
            "x.txt",
            RenameFlags {
                noreplace: true,
                ..RenameFlags::default()
            }
        ),
        Err(VfsError::AlreadyExists)
    ));
    // Overwrite without NOREPLACE succeeds; the destination path now refers
    // to the source inode, and the old destination inode is gone.
    tv.vfs
        .rename(root, "y.txt", root, "x.txt", RenameFlags::default())
        .unwrap();
    let x_new = tv.vfs.lookup(root, "x.txt").unwrap();
    assert_eq!(x_new.ino, y.ino);
    assert_ne!(x_new.ino, x.ino);
    assert_not_found(tv.vfs.getattr(x.ino));
    let fh = tv.vfs.open(x_new.ino, OpenFlags::read_only()).unwrap();
    assert_eq!(tv.vfs.read(fh, 0, 100).unwrap(), b"new");
    tv.vfs.release(fh).unwrap();
    assert_not_found(tv.vfs.lookup(root, "y.txt"));

    // Error cases.
    assert!(matches!(
        tv.vfs.rename(
            root,
            "missing",
            root,
            "z",
            RenameFlags {
                noreplace: false,
                exchange: false
            }
        ),
        Err(VfsError::NotFound)
    ));
    assert!(matches!(
        tv.vfs.rename(
            root,
            "moved",
            root,
            "z",
            RenameFlags {
                noreplace: false,
                exchange: true
            }
        ),
        Err(VfsError::Unsupported(_))
    ));
    assert!(matches!(
        tv.vfs
            .rename(root, "moved", root, "moved", RenameFlags::default()),
        Ok(())
    ));
    // Directory into itself.
    let moved = tv.vfs.lookup(root, "moved").unwrap();
    assert!(matches!(
        tv.vfs
            .rename(root, "moved", moved.ino, "inner", RenameFlags::default()),
        Err(VfsError::InvalidArgument(_))
    ));
    // Reserved target / source names.
    assert!(matches!(
        tv.vfs
            .rename(root, "x.txt", root, ".filebox", RenameFlags::default()),
        Err(VfsError::PermissionDenied)
    ));
    assert_not_found(
        tv.vfs
            .rename(root, ".filebox", root, "whatever", RenameFlags::default()),
    );
}

#[test]
fn unlink_rmdir_and_lazy_delete_through_vfs() {
    let tv = TestVault::new();
    let root = tv.root();
    let dir = tv.vfs.mkdir(root, "dir", 0o755).unwrap();
    let (file, fh) = tv
        .vfs
        .create(dir.ino, "file.txt", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(fh, 0, b"content").unwrap();

    // Non-empty rmdir fails; type mismatches map correctly.
    assert!(matches!(
        tv.vfs.rmdir(root, "dir"),
        Err(VfsError::DirectoryNotEmpty)
    ));
    assert!(matches!(
        tv.vfs.unlink(root, "dir"),
        Err(VfsError::IsADirectory)
    ));
    assert_not_found(tv.vfs.rmdir(root, "missing"));
    assert_not_found(tv.vfs.unlink(root, "missing"));
    assert_not_found(tv.vfs.unlink(root, ".filebox"));
    assert_not_found(tv.vfs.rmdir(root, ".filebox"));
    assert!(matches!(tv.vfs.rmdir(root, ""), Err(VfsError::InvalidName)));

    // Open a second handle and unlink while both handles are open.
    let fh2 = tv.vfs.open(file.ino, OpenFlags::read_only()).unwrap();
    tv.vfs.unlink(dir.ino, "file.txt").unwrap();
    assert_not_found(tv.vfs.lookup(dir.ino, "file.txt"));
    assert_not_found(tv.vfs.getattr(file.ino));
    assert!(tv.vfs.readdir(dir.ino).unwrap().is_empty());
    assert!(matches!(
        tv.vfs
            .create(dir.ino, "file.txt", OpenFlags::read_write(), 0o644),
        Err(VfsError::AlreadyExists)
    ));

    // Handles remain usable.
    assert_eq!(tv.vfs.read(fh, 0, 100).unwrap(), b"content");
    assert_eq!(tv.vfs.read(fh2, 0, 7).unwrap(), b"content");
    tv.vfs.write(fh, 7, b"!").unwrap();
    assert_eq!(tv.vfs.read(fh2, 0, 100).unwrap(), b"content!");
    tv.vfs.release(fh).unwrap();
    assert_not_found(tv.vfs.getattr(file.ino));
    assert_not_found(tv.vfs.lookup(dir.ino, "file.txt"));
    tv.vfs.release(fh2).unwrap();
    assert_not_found(tv.vfs.getattr(file.ino));

    // Name can be recreated after the last handle closed, then rmdir succeeds.
    let (_again, again_fh) = tv
        .vfs
        .create(dir.ino, "file.txt", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.release(again_fh).unwrap();
    tv.vfs.unlink(dir.ino, "file.txt").unwrap();
    tv.vfs.rmdir(root, "dir").unwrap();
    assert_not_found(tv.vfs.lookup(root, "dir"));
    assert_not_found(tv.vfs.getattr(dir.ino));
    assert!(tv.vfs.readdir(root).unwrap().is_empty());
}

#[test]
fn setattr_truncate_times_and_permissions() {
    let tv = TestVault::new();
    let root = tv.root();
    let (attr, fh) = tv
        .vfs
        .create(root, "meta.bin", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(fh, 0, &[7u8; 5000]).unwrap();
    tv.vfs.release(fh).unwrap();

    let resized = tv
        .vfs
        .setattr(
            attr.ino,
            SetAttr {
                size: Some(1234),
                ..SetAttr::default()
            },
        )
        .unwrap();
    assert_eq!(resized.size, 1234);
    assert_eq!(tv.vfs.getattr(attr.ino).unwrap().size, 1234);

    let mtime = UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    let atime = UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    let changed = tv
        .vfs
        .setattr(
            attr.ino,
            SetAttr {
                atime: Some(atime),
                mtime: Some(mtime),
                mode: Some(0o600),
                uid: Some(1234),
                gid: Some(5678),
                ..SetAttr::default()
            },
        )
        .unwrap();
    assert_eq!(changed.perm, 0o600);
    assert_eq!(changed.uid, 1234);
    assert_eq!(changed.gid, 5678);
    assert_eq!(changed.mtime, mtime);

    let fetched = tv.vfs.getattr(attr.ino).unwrap();
    assert_eq!(fetched.perm, 0o600);
    assert_eq!(fetched.uid, 1234);
    assert_eq!(fetched.gid, 5678);
    assert_eq!(fetched.mtime, mtime);

    // Empty setattr returns current attributes without error.
    let noop = tv.vfs.setattr(attr.ino, SetAttr::default()).unwrap();
    assert_eq!(noop.ino, attr.ino);
    assert_eq!(noop.size, 1234);

    // Truncate on directory / nonexistent inode errors.
    let dir = tv.vfs.mkdir(root, "d", 0o755).unwrap();
    assert!(matches!(
        tv.vfs.truncate(Target::Inode(dir.ino), 0),
        Err(VfsError::IsADirectory)
    ));
    assert_not_found(tv.vfs.truncate(Target::Inode(999_999), 0));
    assert_not_found(tv.vfs.setattr(999_999, SetAttr::default()));
}

#[test]
fn read_only_mount_rejects_mutations() {
    let cfg = VfsConfig {
        read_only: true,
        ..VfsConfig::default()
    };
    let tv = TestVault::with_config(cfg);
    let root = tv.root();

    // Prepare content through the repository directly.
    tv.repo.write_file(&p("existing.txt"), b"hello").unwrap();

    let attr = tv.vfs.lookup(root, "existing.txt").unwrap();
    assert_eq!(attr.size, 5);

    // Reads work.
    let fh = tv.vfs.open(attr.ino, OpenFlags::read_only()).unwrap();
    assert_eq!(tv.vfs.read(fh, 0, 10).unwrap(), b"hello");
    tv.vfs.release(fh).unwrap();

    // Mutating opens, writes and namespace changes fail with EROFS.
    assert!(matches!(
        tv.vfs.open(attr.ino, OpenFlags::read_write()),
        Err(VfsError::ReadOnly)
    ));
    assert!(matches!(
        tv.vfs.rename(
            root,
            "existing.txt",
            root,
            "renamed.txt",
            RenameFlags::default()
        ),
        Err(VfsError::ReadOnly)
    ));
    assert!(matches!(
        tv.vfs.mkdir(root, "newdir", 0o755),
        Err(VfsError::ReadOnly)
    ));
    assert!(matches!(
        tv.vfs
            .create(root, "new.txt", OpenFlags::read_write(), 0o644),
        Err(VfsError::ReadOnly)
    ));
    assert!(matches!(
        tv.vfs.unlink(root, "existing.txt"),
        Err(VfsError::ReadOnly)
    ));
    assert!(matches!(
        tv.vfs.rmdir(root, "missing"),
        Err(VfsError::ReadOnly)
    ));
    assert!(matches!(
        tv.vfs.truncate(Target::Inode(attr.ino), 0),
        Err(VfsError::ReadOnly)
    ));
    assert!(matches!(
        tv.vfs.setattr(
            attr.ino,
            SetAttr {
                size: Some(0),
                ..SetAttr::default()
            }
        ),
        Err(VfsError::ReadOnly)
    ));
    // Empty setattr is allowed (effectively getattr).
    assert!(tv.vfs.setattr(attr.ino, SetAttr::default()).is_ok());

    // Data untouched.
    assert_eq!(tv.repo.read_file(&p("existing.txt")).unwrap(), b"hello");
}

#[test]
fn events_are_emitted_for_mutations() {
    let tv = TestVault::new();
    let root = tv.root();
    tv.events.clear();

    let (attr, fh) = tv
        .vfs
        .create(root, "evt.txt", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(fh, 0, b"abc").unwrap();
    tv.vfs.truncate(Target::Handle(fh), 1).unwrap();
    tv.vfs.release(fh).unwrap();
    tv.vfs
        .setattr(
            attr.ino,
            SetAttr {
                mtime: Some(UNIX_EPOCH + Duration::from_secs(10)),
                ..SetAttr::default()
            },
        )
        .unwrap();
    tv.vfs
        .rename(root, "evt.txt", root, "evt2.txt", RenameFlags::default())
        .unwrap();
    tv.vfs.unlink(root, "evt2.txt").unwrap();

    let events = tv.events.snapshot();
    assert_eq!(events[0].kind, PathChangeKind::Created);
    assert_eq!(events[0].path, p("evt.txt"));
    assert!(events
        .iter()
        .any(|e| e.kind == PathChangeKind::Modified && e.path == p("evt.txt")));
    assert!(events
        .iter()
        .any(|e| e.kind == PathChangeKind::AttributeChanged));
    let renamed = events
        .iter()
        .find(|e| e.kind == PathChangeKind::Renamed)
        .expect("rename event");
    assert_eq!(renamed.path, p("evt2.txt"));
    assert_eq!(renamed.previous_path, Some(p("evt.txt")));
    assert!(events
        .iter()
        .any(|e| { e.kind == PathChangeKind::Deleted && e.path == p("evt2.txt") }));

    tv.events.clear();
    tv.vfs.mkdir(root, "d", 0o755).unwrap();
    tv.vfs.rmdir(root, "d").unwrap();
    let kinds = tv.events.kinds();
    assert_eq!(
        kinds,
        vec![
            PathChangeKind::DirectoryCreated,
            PathChangeKind::DirectoryDeleted
        ]
    );
}

#[test]
fn readdir_skips_corrupt_and_undecryptable_entries() {
    let tv = TestVault::new();
    let root = tv.root();
    let (_attr, fh) = tv
        .vfs
        .create(root, "good.txt", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(fh, 0, b"good").unwrap();
    tv.vfs.release(fh).unwrap();

    let (_attr, fh) = tv
        .vfs
        .create(root, "bad.bin", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(fh, 0, b"bad").unwrap();
    tv.vfs.release(fh).unwrap();

    // Corrupt the encrypted header of bad.bin (ciphertext size 40+3+20 = 63).
    let mut file_corrupted = false;
    for entry in std::fs::read_dir(&tv.root_dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() && entry.metadata().unwrap().len() == 63 {
            let path = entry.path();
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[10] ^= 1;
            std::fs::write(&path, bytes).unwrap();
            file_corrupted = true;
        }
    }
    assert!(file_corrupted, "bad.bin ciphertext not found");

    tv.vfs.mkdir(root, "bad_dir", 0o755).unwrap();
    let mut dir_corrupted = false;
    for entry in std::fs::read_dir(&tv.root_dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() && entry.file_name() != ".filebox" {
            let meta = entry.path().join(".filebox-dir");
            if meta.is_file() {
                let mut bytes = std::fs::read(&meta).unwrap();
                bytes[10] ^= 1;
                std::fs::write(&meta, bytes).unwrap();
                dir_corrupted = true;
            }
        }
    }
    assert!(dir_corrupted, "child .filebox-dir not found");
    std::fs::write(tv.root_dir.join("not!valid"), b"junk").unwrap();
    std::fs::write(tv.root_dir.join("AAAA"), b"junk").unwrap();

    tv.vfs.invalidate_all();
    let entries = tv.vfs.readdir(root).unwrap();
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(names, vec!["good.txt"]);
    assert!(tv.vfs.lookup(root, "bad.bin").is_err());
    assert!(tv.vfs.lookup(root, "bad_dir").is_err());
}

#[test]
fn statfs_reports_underlying_volume() {
    let tv = TestVault::new();
    let stats = tv.vfs.statfs();
    assert!(stats.bsize > 0);
    assert!(stats.frsize > 0);
    assert_eq!(stats.namelen, 255);
    assert!(stats.blocks > 0);
    assert!(stats.bfree <= stats.blocks);
}

#[test]
fn invalidate_all_refreshes_cache_and_prunes_inodes() {
    let cfg = VfsConfig {
        attr_ttl: Duration::from_secs(300),
        ..VfsConfig::default()
    };
    let tv = TestVault::with_config(cfg);
    let root = tv.root();
    let (attr, fh) = tv
        .vfs
        .create(root, "file.bin", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(fh, 0, b"abc").unwrap();
    tv.vfs.release(fh).unwrap();
    assert_eq!(tv.vfs.getattr(attr.ino).unwrap().size, 3);

    // Out-of-band change via the repository: cache is still served.
    tv.repo
        .write_file(&p("file.bin"), b"longer content")
        .unwrap();
    assert_eq!(tv.vfs.getattr(attr.ino).unwrap().size, 3);

    // External deletion + invalidation prunes stale inode mapping.
    tv.repo.remove_file(&p("file.bin")).unwrap();
    tv.vfs.invalidate_all();
    assert!(matches!(tv.vfs.getattr(attr.ino), Err(VfsError::NotFound)));
    assert_not_found(tv.vfs.lookup(root, "file.bin"));

    // New out-of-band file becomes visible via lookup (directory entries are
    // not cached) and attributes refresh after invalidation.
    tv.repo.write_file(&p("external.txt"), b"ext").unwrap();
    let ext = tv.vfs.lookup(root, "external.txt").unwrap();
    assert_eq!(ext.size, 3);
    assert_eq!(ext.ino, tv.vfs.readdir(root).unwrap()[0].ino);
    tv.repo
        .write_file(&p("external.txt"), b"updated externally")
        .unwrap();
    // Cached attributes still report the old size until invalidated.
    assert_eq!(tv.vfs.getattr(ext.ino).unwrap().size, 3);
    tv.vfs.invalidate_all();
    assert_eq!(tv.vfs.getattr(ext.ino).unwrap().size, 18);
}

#[test]
fn file_attributes_reflect_metadata_and_blocks() {
    let tv = TestVault::new();
    let root = tv.root();
    let (attr, fh) = tv
        .vfs
        .create(root, "blocks.bin", OpenFlags::read_write(), 0o644)
        .unwrap();
    tv.vfs.write(fh, 0, &vec![0u8; 1025]).unwrap();
    tv.vfs.release(fh).unwrap();

    let info = tv.vfs.getattr(attr.ino).unwrap();
    assert_eq!(info.size, 1025);
    assert_eq!(info.blocks, 3); // ceil(1025 / 512)
    assert_eq!(info.kind, FileKind::File);
    assert_eq!(info.perm, 0o644);
    assert_eq!(info.nlink, 1);
    assert_eq!(info.ino, attr.ino);
    assert!(info.mtime >= UNIX_EPOCH);
}
