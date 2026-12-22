mod common;

use std::time::Duration;

use common::DaemonFixture;
use filebox_ipc::methods::*;
use filebox_ipc::ClientError;
use serde_json::{json, Value};

async fn wait_until(mut predicate: impl FnMut() -> bool, timeout: Duration) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        if predicate() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    predicate()
}

#[cfg(windows)]
fn pick_free_drive() -> Option<String> {
    for letter in [
        'Z', 'Y', 'X', 'W', 'V', 'U', 'T', 'S', 'R', 'Q', 'P', 'O', 'N', 'M',
    ] {
        let root = format!("{letter}:\\");
        if std::fs::metadata(&root).is_err() {
            return Some(format!("{letter}:"));
        }
    }
    None
}

#[cfg(windows)]
#[tokio::test]
async fn windows_dokan_mount_read_write_rename_delete_and_read_only() {
    let mut fixture = DaemonFixture::start().await;
    let storage = fixture.temp.path().join("vault-mount");
    let summary = fixture.create_vault("MountTest", storage).await;

    let Some(drive) = pick_free_drive() else {
        eprintln!("skipping Dokan mount test: no free drive letter");
        let _ = fixture.shutdown().await;
        return;
    };
    let root = format!("{drive}\\");
    let mount_params = MountParams {
        vault_id: summary.id.clone(),
        mount_point: drive.clone(),
        read_only: false,
        allow_other: false,
    };
    let mounted: MountInfo = match fixture
        .client
        .call_with_params(MOUNT_MOUNT, &mount_params)
        .await
    {
        Ok(info) => info,
        Err(ClientError::Rpc(err)) if err.kind() == Some("MOUNT_DRIVER_MISSING") => {
            eprintln!("skipping Dokan mount test: {err}");
            let _ = fixture.shutdown().await;
            return;
        }
        Err(err) => panic!("mount failed: {err}"),
    };
    assert_eq!(mounted.status, MountStatus::Mounted);
    assert_eq!(mounted.vault_id, summary.id);
    assert_eq!(mounted.mount_point, drive);
    assert!(!mounted.read_only);

    assert!(
        wait_until(|| std::fs::metadata(&root).is_ok(), Duration::from_secs(5)).await,
        "mounted drive {drive} did not become accessible"
    );

    let mounts: Vec<MountInfo> = fixture.client.call(MOUNT_LIST).await.unwrap();
    assert_eq!(mounts.len(), 1);
    assert_eq!(mounts[0].mount_id, mounted.mount_id);

    // Write/read a file.
    let hello = format!("{root}hello.txt");
    std::fs::write(&hello, b"hello from filebox").unwrap();
    assert_eq!(std::fs::read(&hello).unwrap(), b"hello from filebox");

    // Directory + nested multi-chunk file.
    let folder = format!("{root}folder");
    std::fs::create_dir(&folder).unwrap();
    let nested = format!("{folder}\\nested.bin");
    let payload: Vec<u8> = (0..9000).map(|i| (i % 251) as u8).collect();
    std::fs::write(&nested, &payload).unwrap();
    assert_eq!(std::fs::read(&nested).unwrap(), payload);
    assert_eq!(
        std::fs::metadata(&nested).unwrap().len(),
        payload.len() as u64
    );

    // Rename file within a directory.
    let renamed = format!("{folder}\\renamed.bin");
    std::fs::rename(&nested, &renamed).unwrap();
    assert!(std::fs::metadata(&nested).is_err());
    assert_eq!(std::fs::read(&renamed).unwrap(), payload);

    // Directory listing hides internal FileBox metadata.
    let names: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.contains(&"hello.txt".to_string()));
    assert!(names.contains(&"folder".to_string()));
    assert!(!names.iter().any(|n| n.starts_with(".filebox")));

    // Truncate/overwrite and append.
    std::fs::write(&hello, b"hi").unwrap();
    assert_eq!(std::fs::read(&hello).unwrap(), b"hi");
    {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&hello)
            .unwrap();
        file.write_all(b"!").unwrap();
    }
    assert_eq!(std::fs::read(&hello).unwrap(), b"hi!");

    // Delete file and directory.
    std::fs::remove_file(&renamed).unwrap();
    std::fs::remove_dir(&folder).unwrap();
    assert!(std::fs::metadata(&folder).is_err());
    std::fs::write(format!("{root}keep.txt"), b"keep me").unwrap();

    // Unmount via RPC.
    let _: Value = fixture
        .client
        .call_with_params(MOUNT_UNMOUNT, &json!({"mount_id": mounted.mount_id}))
        .await
        .unwrap();
    assert!(
        wait_until(|| std::fs::metadata(&root).is_err(), Duration::from_secs(5)).await,
        "drive {drive} was still accessible after unmount"
    );
    let mounts: Vec<MountInfo> = fixture.client.call(MOUNT_LIST).await.unwrap();
    assert!(mounts.is_empty());

    // Remount read-only and verify reads succeed while writes fail.
    let ro_params = MountParams {
        vault_id: summary.id.clone(),
        mount_point: drive.clone(),
        read_only: true,
        allow_other: false,
    };
    let ro_mounted: MountInfo = fixture
        .client
        .call_with_params(MOUNT_MOUNT, &ro_params)
        .await
        .unwrap();
    assert!(ro_mounted.read_only);
    assert!(
        wait_until(|| std::fs::metadata(&root).is_ok(), Duration::from_secs(5)).await,
        "read-only drive {drive} did not become accessible"
    );
    assert_eq!(
        std::fs::read(format!("{root}keep.txt")).unwrap(),
        b"keep me"
    );
    assert!(std::fs::write(format!("{root}new.txt"), b"nope").is_err());
    assert!(std::fs::remove_file(format!("{root}keep.txt")).is_err());
    assert!(std::fs::create_dir(format!("{root}newdir")).is_err());

    let _: Value = fixture
        .client
        .call_with_params(MOUNT_UNMOUNT, &json!({"mount_id": ro_mounted.mount_id}))
        .await
        .unwrap();
    assert!(wait_until(|| std::fs::metadata(&root).is_err(), Duration::from_secs(5)).await);

    // Vault can be locked again once unmounted.
    let _: Value = fixture
        .client
        .call_with_params(VAULT_LOCK, &json!({"vault_id": summary.id}))
        .await
        .unwrap();
    let status: VaultStatusResult = fixture
        .client
        .call_with_params(VAULT_STATUS, &json!({"vault_id": summary.id}))
        .await
        .unwrap();
    assert!(status.locked);
    assert!(status.mounts.is_empty());

    let _ = fixture.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn linux_fuse_mount_read_write_and_unmount() {
    use std::os::unix::fs::PermissionsExt as _;

    if !std::path::Path::new("/dev/fuse").exists() {
        eprintln!("skipping FUSE mount test: /dev/fuse is not available");
        return;
    }
    let mut fixture = DaemonFixture::start().await;
    let storage = fixture.temp.path().join("vault-mount");
    let summary = fixture.create_vault("MountTest", storage).await;
    let mount_dir = fixture.temp.path().join("mnt");
    std::fs::create_dir_all(&mount_dir).unwrap();

    let params = MountParams {
        vault_id: summary.id.clone(),
        mount_point: mount_dir.to_string_lossy().into_owned(),
        read_only: false,
        allow_other: false,
    };
    let mounted: MountInfo = match fixture.client.call_with_params(MOUNT_MOUNT, &params).await {
        Ok(info) => info,
        Err(ClientError::Rpc(err)) if err.kind() == Some("MOUNT_DRIVER_MISSING") => {
            eprintln!("skipping FUSE mount test: {err}");
            let _ = fixture.shutdown().await;
            return;
        }
        Err(err) => panic!("FUSE mount failed: {err}"),
    };
    assert_eq!(mounted.status, MountStatus::Mounted);

    let file = mount_dir.join("hello.txt");
    std::fs::write(&file, b"hello fuse").unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"hello fuse");
    let nested_dir = mount_dir.join("dir");
    std::fs::create_dir(&nested_dir).unwrap();
    let nested = nested_dir.join("nested.txt");
    std::fs::write(&nested, b"nested").unwrap();
    assert_eq!(std::fs::read(&nested).unwrap(), b"nested");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o644);

    let _: Value = fixture
        .client
        .call_with_params(MOUNT_UNMOUNT, &json!({"mount_id": mounted.mount_id}))
        .await
        .unwrap();
    assert!(wait_until(|| std::fs::metadata(&file).is_err(), Duration::from_secs(5)).await);
    let _ = fixture.shutdown().await;
}
