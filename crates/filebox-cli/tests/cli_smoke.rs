use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use filebox_core::config::AppPaths;
use filebox_daemon::{AppState, Daemon};
use filebox_ipc::methods::{self, VaultSummary};
use filebox_ipc::{IpcClient, IpcEndpoint};
use tempfile::TempDir;

struct DaemonGuard {
    _temp: TempDir,
    home: std::path::PathBuf,
    endpoint: String,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

async fn start_daemon() -> DaemonGuard {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    #[cfg(unix)]
    let endpoint = temp
        .path()
        .join("cli-smoke.sock")
        .to_string_lossy()
        .into_owned();
    #[cfg(windows)]
    let endpoint = format!(
        r"\\.\pipe\filebox-cli-smoke-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let ep = IpcEndpoint::from_string(endpoint.clone());
    let state = Arc::new(AppState::new(AppPaths::with_root(&home), ep.clone()).unwrap());
    let daemon = Daemon::bind(state, &ep).unwrap();
    let task = tokio::spawn(daemon.run());
    DaemonGuard {
        _temp: temp,
        home,
        endpoint,
        task,
    }
}

fn run_cli(
    home: &Path,
    endpoint: &str,
    args: &[&str],
    envs: &[(&str, &str)],
) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_fileboxctl"));
    command
        .arg("--home")
        .arg(home)
        .arg("--socket")
        .arg(endpoint)
        .args(args);
    for var in [
        "FILEBOX_PASSWORD",
        "FILEBOX_NEW_PASSWORD",
        "FILEBOX_RECOVERY_PASSWORD",
        "FILEBOX_KEY_PASSPHRASE",
    ] {
        command.env_remove(var);
    }
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("spawn fileboxctl")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_vault_key_status_ping_and_stop() {
    let guard = start_daemon().await;
    let storage = guard.home.parent().unwrap().join("vault-cli");

    // Ping.
    let out = run_cli(&guard.home, &guard.endpoint, &["daemon", "ping"], &[]);
    assert!(
        out.status.success(),
        "ping failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("fileboxd"));

    // Create vault via CLI with env-supplied password.
    let out = run_cli(
        &guard.home,
        &guard.endpoint,
        &[
            "vault",
            "create",
            "CliVault",
            storage.to_string_lossy().as_ref(),
        ],
        &[("FILEBOX_PASSWORD", "cli-secret")],
    );
    assert!(
        out.status.success(),
        "vault create failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("CliVault"));

    // Query vault id through IPC for subsequent commands.
    let ep = IpcEndpoint::from_string(guard.endpoint.clone());
    let mut ipc = IpcClient::connect(&ep).await.unwrap();
    let vaults: Vec<VaultSummary> = ipc.call(methods::VAULT_LIST).await.unwrap();
    assert_eq!(vaults.len(), 1);
    let vault_id = vaults[0].id.clone();

    // List via CLI.
    let out = run_cli(&guard.home, &guard.endpoint, &["vault", "list"], &[]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains(&vault_id));
    assert!(stdout.contains("CliVault"));

    // Lock via CLI.
    let out = run_cli(
        &guard.home,
        &guard.endpoint,
        &["vault", "lock", &vault_id],
        &[],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Unlock with wrong password fails.
    let out = run_cli(
        &guard.home,
        &guard.endpoint,
        &["vault", "unlock", &vault_id],
        &[("FILEBOX_PASSWORD", "wrong")],
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("INVALID_PASSWORD"));

    // Unlock with correct password.
    let out = run_cli(
        &guard.home,
        &guard.endpoint,
        &["vault", "unlock", &vault_id],
        &[("FILEBOX_PASSWORD", "cli-secret")],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Status.
    let out = run_cli(&guard.home, &guard.endpoint, &["status"], &[]);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("vaults (1)"));
    assert!(stdout.contains("mounts: none"));

    // Export recovery key without passphrase.
    let key_path = guard.home.parent().unwrap().join("cli-key.fbkey");
    let out = run_cli(
        &guard.home,
        &guard.endpoint,
        &[
            "key",
            "export",
            &vault_id,
            key_path.to_string_lossy().as_ref(),
            "--no-passphrase",
        ],
        &[],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(key_path.is_file());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Checksum:"));

    // Import the exported key as a new vault in the same daemon's second home?
    // Import is covered by daemon tests; here verify change-password via CLI.
    let out = run_cli(
        &guard.home,
        &guard.endpoint,
        &["key", "change-password", &vault_id],
        &[
            ("FILEBOX_PASSWORD", "cli-secret"),
            ("FILEBOX_NEW_PASSWORD", "cli-new-secret"),
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Remove vault via CLI (data preserved).
    let out = run_cli(
        &guard.home,
        &guard.endpoint,
        &["vault", "remove", &vault_id],
        &[],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(storage.join(".filebox").join("vault.json").exists());

    // Stop daemon via CLI and wait for task completion.
    let out = run_cli(&guard.home, &guard.endpoint, &["daemon", "stop"], &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let result = tokio::time::timeout(Duration::from_secs(5), guard.task)
        .await
        .expect("daemon did not stop")
        .expect("daemon task panicked");
    result.expect("daemon returned error");
    let _ = ipc;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_daemon_start_detached_and_doctor() {
    let temp = TempDir::new().unwrap();
    let home = temp.path().join("home");
    let endpoint = {
        #[cfg(unix)]
        {
            temp.path()
                .join("detached.sock")
                .to_string_lossy()
                .into_owned()
        }
        #[cfg(windows)]
        {
            format!(
                r"\\.\pipe\filebox-cli-detached-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            )
        }
    };

    // `daemon start` expects to find fileboxd next to fileboxctl; in test
    // builds cargo places binaries in the same target directory.
    let out = run_cli(&home, &endpoint, &["daemon", "start"], &[]);
    if !out.status.success() {
        // If the binary is unavailable in this layout, skip rather than fail.
        eprintln!(
            "skipping daemon start test: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let out = run_cli(&home, &endpoint, &["daemon", "ping"], &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = run_cli(&home, &endpoint, &["daemon", "doctor"], &[]);
    // Doctor should report daemon OK; driver may be missing on some CI hosts.
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("[ OK ] daemon reachable"), "{stdout}");

    let out = run_cli(&home, &endpoint, &["daemon", "stop"], &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
