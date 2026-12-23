use std::sync::Arc;
use std::time::Duration;

use filebox_core::config::AppPaths;
use filebox_core::crypto::kdf::KdfParams;
use filebox_daemon::{AppState, DaemonWebBackend};
use filebox_ipc::IpcEndpoint;
use filebox_web::{WebServer, WebServerConfig};
use serde_json::{json, Value};
use tokio::sync::watch;

fn fast_kdf() -> Value {
    serde_json::to_value(KdfParams::from_salt(64, 1, 1, [0x5Au8; 16])).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_api_end_to_end_vault_create_export_and_upload_import() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = AppPaths::with_root(tmp.path().join("home"));
    paths.create_dirs().unwrap();
    let endpoint = IpcEndpoint::from_string("test-endpoint");
    let state = Arc::new(AppState::new(paths.clone(), endpoint).unwrap());
    let config = WebServerConfig {
        bind: "127.0.0.1".to_string(),
        port: 0,
        token_file: paths.config_dir().join("web.token"),
        data_dir: paths.data_dir(),
    };
    let server = WebServer::bind(config, Arc::new(DaemonWebBackend::new(state.clone())))
        .await
        .unwrap();
    let addr = server.local_addr();
    let token = server.token().to_string();
    let (shutdown, rx) = watch::channel(false);
    let task = tokio::spawn(server.run(rx));

    let base = format!("http://{addr}");
    let client = reqwest::Client::new();
    let login = client
        .post(format!("{base}/api/auth/login"))
        .header("content-type", "application/json")
        .header("x-filebox-request", "1")
        .json(&json!({ "token": token }))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 200);
    let cookie = login
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let mutate = |path: String, body: Value| {
        let client = client.clone();
        let cookie = cookie.clone();
        let base = base.clone();
        async move {
            client
                .post(format!("{base}{path}"))
                .header("cookie", &cookie)
                .header("content-type", "application/json")
                .header("x-filebox-request", "1")
                .json(&body)
                .send()
                .await
                .unwrap()
        }
    };

    let storage_a = tmp.path().join("vault-a");
    let created = mutate(
        "/api/vaults".to_string(),
        json!({
            "name": "Work",
            "storage_path": storage_a.to_string_lossy(),
            "password": "vault-password",
            "kdf": fast_kdf(),
        }),
    )
    .await;
    assert_eq!(created.status(), 200);
    let created_body: Value = created.json().await.unwrap();
    let vault_id = created_body["data"]["id"].as_str().unwrap().to_string();

    let usage = client
        .get(format!("{base}/api/vaults/{vault_id}/usage"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(usage.status(), 200);
    let usage_body: Value = usage.json().await.unwrap();
    assert!(usage_body["data"]["total_bytes"].as_u64().unwrap() > 0);
    assert!(usage_body["data"]["file_count"].as_u64().unwrap() >= 1);

    let exported = mutate(
        format!("/api/vaults/{vault_id}/key/export"),
        json!({
            "protection": "passphrase",
            "passphrase": "recovery-passphrase",
            "confirm_insecure": false,
        }),
    )
    .await;
    assert_eq!(exported.status(), 200);
    let export_body: Value = exported.json().await.unwrap();
    let key_path = export_body["data"]["path"].as_str().unwrap();
    assert!(key_path.starts_with(&paths.data_dir().to_string_lossy().into_owned()));
    let key_content = std::fs::read_to_string(key_path).unwrap();
    assert!(key_content.contains("\"filebox_key\"") || key_content.contains("ciphertext"));

    // Importing a recovery key yields the same vault_id; remove the source
    // registration first (like importing on a fresh device).
    let removed = client
        .delete(format!("{base}/api/vaults/{vault_id}"))
        .header("cookie", &cookie)
        .header("content-type", "application/json")
        .header("x-filebox-request", "1")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(removed.status(), 200);

    let storage_b = tmp.path().join("vault-b");
    let imported = mutate(
        "/api/vaults/import".to_string(),
        json!({
            "name": "Imported",
            "storage_path": storage_b.to_string_lossy(),
            "key_file_path": "",
            "key_content": key_content,
            "key_passphrase": "recovery-passphrase",
            "new_password": "new-vault-password",
            "kdf": fast_kdf(),
        }),
    )
    .await;
    assert_eq!(imported.status(), 200);
    let imported_body: Value = imported.json().await.unwrap();
    assert_eq!(imported_body["data"]["name"], "Imported");
    assert!(storage_b.join(".filebox/vault.json").is_file());

    let listed = client
        .get(format!("{base}/api/vaults"))
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(listed.status(), 200);
    let listed_body: Value = listed.json().await.unwrap();
    assert_eq!(listed_body["data"].as_array().unwrap().len(), 1);
    assert_eq!(listed_body["data"][0]["name"], "Imported");

    // Non-loopback web bind updates are rejected.
    let rejected = client
        .patch(format!("{base}/api/config"))
        .header("cookie", &cookie)
        .header("content-type", "application/json")
        .header("x-filebox-request", "1")
        .json(&json!({ "web_bind": "0.0.0.0" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), 400);
    let rejected_body: Value = rejected.json().await.unwrap();
    assert_eq!(rejected_body["error"]["kind"], "INVALID_PARAMS");

    let _ = shutdown.send(true);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("web server did not stop")
        .expect("web task panicked")
        .expect("web server error");
}
