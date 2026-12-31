mod common;

use std::time::Duration;

use common::{fast_kdf, DaemonFixture};
use filebox_core::config::AppPaths;
use filebox_daemon::AppState;
use filebox_daemon::Daemon;
use filebox_ipc::events::EVENT_VAULT;
use filebox_ipc::methods::*;
use filebox_ipc::protocol::error_codes;
use serde_json::{json, Value};

#[tokio::test]
async fn ping_app_info_config_and_errors() {
    let mut fixture = DaemonFixture::start().await;

    let ping: PingResult = fixture.client.call(SYSTEM_PING).await.unwrap();
    assert!(!ping.version.is_empty());
    assert_eq!(ping.pid, std::process::id());

    let info: AppInfoResult = fixture.client.call(SYSTEM_APP_INFO).await.unwrap();
    assert_eq!(info.os, std::env::consts::OS);
    assert_eq!(info.home, fixture.home.to_string_lossy());
    assert_eq!(info.socket, fixture.endpoint.as_str());
    assert!(AppPaths::with_root(&fixture.home)
        .config_dir()
        .ends_with("config"));
    assert!(info.config_dir.ends_with("config"));

    // Unknown method -> -32601.
    let err = fixture
        .client
        .request_raw("no.such.method", None)
        .await
        .unwrap_err();
    let rpc = err.rpc().expect("RPC error");
    assert_eq!(rpc.code, error_codes::METHOD_NOT_FOUND);
    assert_eq!(rpc.kind(), Some("METHOD_NOT_FOUND"));

    // Invalid params -> -32602.
    let err = fixture
        .client
        .request_raw(VAULT_UNLOCK, Some(json!({"vault_id": 5})))
        .await
        .unwrap_err();
    let rpc = err.rpc().expect("RPC error");
    assert_eq!(rpc.code, error_codes::INVALID_PARAMS);
    assert_eq!(rpc.kind(), Some("INVALID_PARAMS"));

    // Config defaults and update.
    let config: ConfigGetResult = fixture.client.call(CONFIG_GET).await.unwrap();
    assert_eq!(config.version, 1);
    assert_eq!(config.attr_ttl_ms, 1000);
    assert_eq!(config.web_port, 24119);

    let updated: ConfigGetResult = fixture
        .client
        .call_with_params(
            CONFIG_UPDATE,
            &json!({"language": "en-US", "attr_ttl_ms": 250, "web_port": 25000}),
        )
        .await
        .unwrap();
    assert_eq!(updated.language, "en-US");
    assert_eq!(updated.attr_ttl_ms, 250);
    assert_eq!(updated.web_port, 25000);
    let config: ConfigGetResult = fixture.client.call(CONFIG_GET).await.unwrap();
    assert_eq!(config.language, "en-US");
    assert!(fixture.home.join("config").join("config.toml").exists());

    let temp = fixture.shutdown().await;
    assert!(!temp.path().join("nonexistent").exists());
}

#[tokio::test]
async fn vault_lifecycle_events_errors_and_restart() {
    let mut fixture = DaemonFixture::start().await;
    let storage = fixture.temp.path().join("vault-a");

    let summary = fixture.create_vault("Work", storage.clone()).await;
    assert_eq!(summary.name, "Work");
    assert!(!summary.locked);
    assert_eq!(summary.id.len(), 32);
    assert!(summary.mounts.is_empty());
    assert!(storage.join(".filebox").join("vault.json").exists());

    // Event for vault creation/unlock.
    let event = tokio::time::timeout(Duration::from_secs(2), fixture.client.read_event())
        .await
        .expect("event timeout")
        .unwrap();
    assert_eq!(event.method, EVENT_VAULT);
    assert_eq!(event.params["state"], "unlocked");
    assert_eq!(event.params["vault_id"], summary.id);

    let list: Vec<VaultSummary> = fixture.client.call(VAULT_LIST).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, summary.id);
    assert!(!list[0].locked);

    // Duplicate create on same path fails.
    let duplicate = VaultCreateParams {
        name: "Dup".into(),
        storage_path: storage.to_string_lossy().into_owned(),
        password: "test-password".into(),
        kdf: Some(fast_kdf()),
    };
    let err = fixture
        .client
        .call_with_params::<_, Value>(VAULT_CREATE, &duplicate)
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().kind(), Some("ALREADY_EXISTS"));

    // Status and lock.
    let status: VaultStatusResult = fixture
        .client
        .call_with_params(VAULT_STATUS, &json!({"vault_id": summary.id}))
        .await
        .unwrap();
    assert!(!status.locked);
    assert!(status.mounts.is_empty());

    let _: Value = fixture
        .client
        .call_with_params(VAULT_LOCK, &json!({"vault_id": summary.id}))
        .await
        .unwrap();
    let locked_event = tokio::time::timeout(Duration::from_secs(2), fixture.client.read_event())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(locked_event.params["state"], "locked");

    let status: VaultStatusResult = fixture
        .client
        .call_with_params(VAULT_STATUS, &json!({"vault_id": summary.id}))
        .await
        .unwrap();
    assert!(status.locked);

    // Locking again is idempotent.
    let _: Value = fixture
        .client
        .call_with_params(VAULT_LOCK, &json!({"vault_id": summary.id}))
        .await
        .unwrap();

    // Wrong password -> INVALID_PASSWORD.
    let err = fixture
        .unlock(&summary.id, "wrong-password")
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().code, error_codes::SERVER_ERROR);
    assert_eq!(err.rpc().unwrap().kind(), Some("INVALID_PASSWORD"));

    // Unknown vault -> NOT_FOUND.
    let err = fixture
        .unlock("ffffffffffffffffffffffffffffffff", "x")
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().kind(), Some("NOT_FOUND"));

    // Correct unlock.
    let unlocked: VaultUnlockResult = fixture
        .client
        .call_with_params(
            VAULT_UNLOCK,
            &json!({"vault_id": summary.id, "password": "test-password"}),
        )
        .await
        .unwrap();
    assert!(unlocked.mountable);
    let unlocked_event = tokio::time::timeout(Duration::from_secs(2), fixture.client.read_event())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unlocked_event.params["state"], "unlocked");

    // Change password and verify persistence semantics.
    let err = fixture
        .client
        .call_with_params::<_, Value>(
            KEY_CHANGE_PASSWORD,
            &json!({
                "vault_id": summary.id,
                "old_password": "wrong",
                "new_password": "new-password"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().kind(), Some("INVALID_PASSWORD"));

    let _: Value = fixture
        .client
        .call_with_params(
            KEY_CHANGE_PASSWORD,
            &json!({
                "vault_id": summary.id,
                "old_password": "test-password",
                "new_password": "new-password"
            }),
        )
        .await
        .unwrap();

    // Shut down and restart on the same home: vault is persisted but locked.
    let home = fixture.home.clone();
    let temp = fixture.shutdown().await;
    let mut restarted = DaemonFixture::start_at(temp, home).await;
    let list: Vec<VaultSummary> = restarted.client.call(VAULT_LIST).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, summary.id);
    assert!(list[0].locked);
    assert!(list[0].mounts.is_empty());

    // Old password fails; new password unlocks.
    assert!(restarted
        .unlock(&summary.id, "test-password")
        .await
        .is_err());
    let unlocked: VaultUnlockResult = restarted
        .client
        .call_with_params(
            VAULT_UNLOCK,
            &json!({"vault_id": summary.id, "password": "new-password"}),
        )
        .await
        .unwrap();
    assert!(unlocked.mountable);

    // Remove registration; encrypted data is retained by default.
    let _: Value = restarted
        .client
        .call_with_params(VAULT_REMOVE, &json!({"vault_id": summary.id}))
        .await
        .unwrap();
    assert!(storage.join(".filebox").join("vault.json").exists());
    let list: Vec<VaultSummary> = restarted.client.call(VAULT_LIST).await.unwrap();
    assert!(list.is_empty());

    // Re-register the existing encrypted directory (GUI onboarding "open existing vault").
    let registered: VaultSummary = restarted
        .client
        .call_with_params(
            VAULT_REGISTER,
            &json!({"name": "Reopened", "storage_path": storage.to_string_lossy()}),
        )
        .await
        .unwrap();
    assert_eq!(registered.id, summary.id);
    assert_eq!(registered.name, "Reopened");
    assert!(registered.locked);
    let unlocked: VaultUnlockResult = restarted
        .client
        .call_with_params(
            VAULT_UNLOCK,
            &json!({"vault_id": summary.id, "password": "new-password"}),
        )
        .await
        .unwrap();
    assert!(unlocked.mountable);
    let _ = restarted.shutdown().await;
}

#[tokio::test]
async fn key_export_import_between_daemons() {
    let mut fixture = DaemonFixture::start().await;
    let storage_a = fixture.temp.path().join("vault-a");
    let summary = fixture.create_vault("Keys", storage_a.clone()).await;
    let key_path = fixture.temp.path().join("recovery.fbkey");

    // Unprotected export requires explicit confirmation.
    let err = fixture
        .client
        .call_with_params::<_, Value>(
            KEY_EXPORT,
            &json!({
                "vault_id": summary.id,
                "out_path": key_path.to_string_lossy(),
                "protection": "none"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().code, error_codes::INVALID_PARAMS);

    // Passphrase export missing passphrase.
    let err = fixture
        .client
        .call_with_params::<_, Value>(
            KEY_EXPORT,
            &json!({
                "vault_id": summary.id,
                "out_path": key_path.to_string_lossy(),
                "protection": "passphrase"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().code, error_codes::INVALID_PARAMS);

    // Protected export with a fast KDF is not injectable over IPC; use the
    // default KDF via the daemon (may take a moment) or export unprotected.
    let result: KeyExportResult = fixture
        .client
        .call_with_params(
            KEY_EXPORT,
            &json!({
                "vault_id": summary.id,
                "out_path": key_path.to_string_lossy(),
                "protection": "none",
                "confirm_insecure": true
            }),
        )
        .await
        .unwrap();
    assert_eq!(result.path, key_path.to_string_lossy());
    assert!(!result.checksum.is_empty());
    let json_text = std::fs::read_to_string(&key_path).unwrap();
    let parsed: Value = serde_json::from_str(&json_text).unwrap();
    assert_eq!(parsed["format"], "filebox-key");
    assert_eq!(parsed["protection"], "none");

    // Second daemon imports the key into a fresh storage directory.
    let mut fixture_b = DaemonFixture::start().await;
    let storage_b = fixture_b.temp.path().join("vault-b");
    let params = VaultImportParams {
        name: "Imported".into(),
        storage_path: storage_b.to_string_lossy().into_owned(),
        key_file_path: key_path.to_string_lossy().into_owned(),
        key_content: None,
        key_passphrase: None,
        new_password: "imported-password".into(),
        kdf: Some(fast_kdf()),
    };
    let imported: VaultSummary = fixture_b
        .client
        .call_with_params(VAULT_IMPORT, &params)
        .await
        .unwrap();
    assert_eq!(imported.id, summary.id);
    assert!(!imported.locked);
    assert!(storage_b.join(".filebox").join("vault.json").exists());

    // Wrong key file path maps to KEY_FILE_INVALID.
    let err = fixture_b
        .client
        .call_with_params::<_, Value>(
            VAULT_IMPORT,
            &json!({
                "name": "Bad",
                "storage_path": fixture_b.temp.path().join("bad").to_string_lossy(),
                "key_file_path": fixture_b.temp.path().join("missing.fbkey").to_string_lossy(),
                "new_password": "p",
                "kdf": fast_kdf(),
            }),
        )
        .await
        .unwrap_err();
    if let Some(rpc) = err.rpc() {
        assert!(matches!(
            rpc.kind(),
            Some("KEY_FILE_INVALID") | Some("IO_ERROR") | Some("NOT_FOUND")
        ));
    } else {
        panic!("expected RPC error, got {err}");
    }

    let _ = fixture_b.shutdown().await;
    let _ = fixture.shutdown().await;
}

#[tokio::test]
async fn shutdown_is_graceful_and_instance_lock_works() {
    let fixture = DaemonFixture::start().await;

    // Second daemon on same home/endpoint is rejected by the instance lock.
    let paths = AppPaths::with_root(&fixture.home);
    let state2 = std::sync::Arc::new(AppState::new(paths, fixture.endpoint.clone()).unwrap());
    let second = Daemon::bind(state2, &fixture.endpoint);
    assert!(second.is_err());

    // A second *state* with a fresh home but same endpoint is rejected by the
    // OS endpoint exclusivity (Windows pipe) or succeeds on Unix (socket file
    // is removed); either way there is no panic. Just verify shutdown works.
    let temp = fixture.shutdown().await;
    assert!(temp.path().exists());
}

#[tokio::test]
async fn unknown_vault_and_mount_errors() {
    let mut fixture = DaemonFixture::start().await;

    let err = fixture
        .client
        .call_with_params::<_, Value>(
            MOUNT_MOUNT,
            &json!({"vault_id": "missing", "mount_point": "Z:"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().kind(), Some("NOT_FOUND"));

    let storage = fixture.temp.path().join("vault-m");
    let summary = fixture.create_vault("Mountable", storage).await;
    let err = fixture
        .client
        .call_with_params::<_, Value>(
            MOUNT_MOUNT,
            &json!({"vault_id": summary.id, "mount_point": "  "}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().code, error_codes::INVALID_PARAMS);

    // Locked vault cannot be mounted.
    let _: Value = fixture
        .client
        .call_with_params(VAULT_LOCK, &json!({"vault_id": summary.id}))
        .await
        .unwrap();
    let err = fixture
        .client
        .call_with_params::<_, Value>(
            MOUNT_MOUNT,
            &json!({"vault_id": summary.id, "mount_point": "Z:"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().kind(), Some("VAULT_LOCKED"));

    let err = fixture
        .client
        .call_with_params::<_, Value>(MOUNT_UNMOUNT, &json!({"mount_id": "nope"}))
        .await
        .unwrap_err();
    assert_eq!(err.rpc().unwrap().kind(), Some("NOT_FOUND"));

    let mounts: Vec<MountInfo> = fixture.client.call(MOUNT_LIST).await.unwrap();
    assert!(mounts.is_empty());

    // Event subscription method is accepted.
    let _: Value = fixture
        .client
        .call_with_params(EVENTS_SUBSCRIBE, &json!({"topics": ["event.vault"]}))
        .await
        .unwrap();

    let _ = fixture.shutdown().await;
}

#[tokio::test]
async fn trust_this_machine_unlocks_vaults_on_startup() {
    let mut fixture = DaemonFixture::start().await;
    let storage = fixture.temp.path().join("vault-trust");
    let summary = fixture.create_vault("Trusted", storage).await;

    // Default: trust is off, so a restart leaves the vault locked.
    let config: ConfigGetResult = fixture.client.call(CONFIG_GET).await.unwrap();
    assert!(!config.trust_this_machine);
    let home = fixture.home.clone();
    let temp = fixture.shutdown().await;
    let mut restarted = DaemonFixture::start_at(temp, home).await;
    filebox_daemon::auto_start::auto_unlock_and_mount(&restarted.state);
    let list: Vec<VaultSummary> = restarted.client.call(VAULT_LIST).await.unwrap();
    assert!(list[0].locked);

    // Explicit "remember" on unlock stores the password for the next start.
    let _: Value = restarted
        .client
        .call_with_params(VAULT_LOCK, &json!({"vault_id": summary.id}))
        .await
        .unwrap();
    let _: VaultUnlockResult = restarted
        .client
        .call_with_params(
            VAULT_UNLOCK,
            &json!({"vault_id": summary.id, "password": "test-password", "remember": true}),
        )
        .await
        .unwrap();
    let home = restarted.home.clone();
    let temp = restarted.shutdown().await;
    let mut restarted = DaemonFixture::start_at(temp, home).await;
    filebox_daemon::auto_start::auto_unlock_and_mount(&restarted.state);
    let list: Vec<VaultSummary> = restarted.client.call(VAULT_LIST).await.unwrap();
    assert!(!list[0].locked);

    // Turning trust off clears stored passwords; the next start stays locked.
    let updated: ConfigGetResult = restarted
        .client
        .call_with_params(CONFIG_UPDATE, &json!({"trust_this_machine": false}))
        .await
        .unwrap();
    assert!(!updated.trust_this_machine);
    let home = restarted.home.clone();
    let temp = restarted.shutdown().await;
    let mut restarted = DaemonFixture::start_at(temp, home).await;
    filebox_daemon::auto_start::auto_unlock_and_mount(&restarted.state);
    let list: Vec<VaultSummary> = restarted.client.call(VAULT_LIST).await.unwrap();
    assert!(list[0].locked);

    // With trust on, unlocking stores the password and startup unlocks it.
    let updated: ConfigGetResult = restarted
        .client
        .call_with_params(CONFIG_UPDATE, &json!({"trust_this_machine": true}))
        .await
        .unwrap();
    assert!(updated.trust_this_machine);
    let _: VaultUnlockResult = restarted
        .client
        .call_with_params(
            VAULT_UNLOCK,
            &json!({"vault_id": summary.id, "password": "test-password"}),
        )
        .await
        .unwrap();
    let home = restarted.home.clone();
    let temp = restarted.shutdown().await;
    let mut restarted = DaemonFixture::start_at(temp, home).await;
    filebox_daemon::auto_start::auto_unlock_and_mount(&restarted.state);
    let list: Vec<VaultSummary> = restarted.client.call(VAULT_LIST).await.unwrap();
    assert!(!list[0].locked);
    let _ = restarted.shutdown().await;
}
