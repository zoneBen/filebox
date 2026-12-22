//! `fileboxctl` command-line control client.

use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use filebox_core::config::AppPaths;
use filebox_ipc::methods::*;
use filebox_ipc::{ClientError, IpcClient, IpcEndpoint};
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Error)]
enum CliError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Client(#[from] ClientError),
    #[error("{0}")]
    Message(String),
}

type Result<T> = std::result::Result<T, CliError>;

#[derive(Debug, Parser)]
#[command(name = "fileboxctl", version, about = "FileBox control CLI")]
struct Cli {
    /// Override the FileBox home directory
    #[arg(long, global = true)]
    home: Option<PathBuf>,
    /// Override the IPC endpoint (socket path or Windows named pipe)
    #[arg(long, global = true)]
    socket: Option<String>,
    /// Do not automatically start fileboxd when it is not running
    #[arg(long, global = true)]
    no_auto_start: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Manage encrypted vaults
    Vault {
        #[command(subcommand)]
        command: VaultCommand,
    },
    /// Mount an unlocked vault (drive letter on Windows or directory on Linux)
    Mount {
        vault_id: String,
        mount_point: String,
        #[arg(long)]
        read_only: bool,
        #[arg(long)]
        allow_other: bool,
    },
    /// Unmount a vault by mount id
    Unmount { mount_id: String },
    /// Show daemon, vault and mount status
    Status,
    /// Recovery key management
    Key {
        #[command(subcommand)]
        command: KeyCommand,
    },
    /// Manage the background daemon
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
    /// Print the local browser login URL with the current Web UI token
    WebUrl,
    /// Print the current Web UI login token
    WebToken,
}

#[derive(Debug, Subcommand)]
enum VaultCommand {
    /// Create a new vault
    Create { name: String, path: PathBuf },
    /// Import a vault from a recovery key file
    Import {
        name: String,
        path: PathBuf,
        #[arg(long)]
        key: PathBuf,
    },
    /// List registered vaults
    List,
    /// Unlock a locked vault
    Unlock { vault_id: String },
    /// Lock an unlocked vault (requires all mounts unmounted)
    Lock { vault_id: String },
    /// Show vault status
    Status { vault_id: String },
    /// Remove a vault from the registry
    Remove {
        vault_id: String,
        #[arg(long)]
        delete_data: bool,
    },
}

#[derive(Debug, Subcommand)]
enum KeyCommand {
    /// Export a recovery key file
    Export {
        vault_id: String,
        out: PathBuf,
        /// Protect with a recovery passphrase (default)
        #[arg(long, conflicts_with = "no_passphrase")]
        passphrase: bool,
        /// Export without a passphrase (explicitly insecure)
        #[arg(long, conflicts_with = "passphrase")]
        no_passphrase: bool,
    },
    /// Change a vault password
    ChangePassword { vault_id: String },
}

#[derive(Debug, Subcommand)]
enum DaemonCommand {
    /// Start fileboxd
    Start {
        /// Run in the foreground instead of detaching
        #[arg(long)]
        foreground: bool,
    },
    /// Ask a running daemon to shut down
    Stop,
    /// Check daemon liveness
    Ping,
    /// Diagnose daemon, directories and mount driver
    Doctor,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("fileboxctl: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn run(mut cli: Cli) -> Result<()> {
    // Move the subcommand out so the global connection options remain usable.
    let command = std::mem::replace(&mut cli.command, Command::Status);
    match command {
        Command::Vault { command } => run_vault(&cli, command).await,
        Command::Mount {
            vault_id,
            mount_point,
            read_only,
            allow_other,
        } => {
            let (mut client, _, _) = connect_client(&cli, true).await?;
            let params = MountParams {
                vault_id,
                mount_point,
                read_only,
                allow_other,
            };
            let info: MountInfo = client.call_with_params(MOUNT_MOUNT, &params).await?;
            println!(
                "Mounted vault {} at {} (mount_id={})",
                info.vault_id, info.mount_point, info.mount_id
            );
            Ok(())
        }
        Command::Unmount { mount_id } => {
            let (mut client, _, _) = connect_client(&cli, true).await?;
            let _: Value = client
                .call_with_params(MOUNT_UNMOUNT, &MountIdParams { mount_id })
                .await?;
            println!("Unmounted");
            Ok(())
        }
        Command::Status => print_status(&cli).await,
        Command::Key { command } => run_key(&cli, command).await,
        Command::Daemon { command } => run_daemon(&cli, command).await,
        Command::WebUrl => {
            let url = web_login_url(&cli)?;
            println!("{url}");
            Ok(())
        }
        Command::WebToken => {
            let (_, token) = read_web_token(&cli)?;
            println!("{token}");
            Ok(())
        }
    }
}

async fn run_vault(cli: &Cli, command: VaultCommand) -> Result<()> {
    match command {
        VaultCommand::Create { name, path } => {
            let password = read_new_secret("FILEBOX_PASSWORD", "New vault password: ")?;
            let storage_path = absolute_arg(&path)?;
            let (mut client, _, _) = connect_client(cli, true).await?;
            let params = VaultCreateParams {
                name,
                storage_path,
                password,
                kdf: None,
            };
            let summary: VaultSummary = client.call_with_params(VAULT_CREATE, &params).await?;
            print_vault_summary(&summary);
            Ok(())
        }
        VaultCommand::Import { name, path, key } => {
            let new_password = read_new_secret("FILEBOX_NEW_PASSWORD", "New vault password: ")?;
            let storage_path = absolute_arg(&path)?;
            let key_file_path = absolute_arg(&key)?;
            let key_passphrase = std::env::var("FILEBOX_KEY_PASSPHRASE")
                .ok()
                .filter(|value| !value.is_empty());
            let (mut client, _, _) = connect_client(cli, true).await?;
            let params = VaultImportParams {
                name,
                storage_path,
                key_file_path,
                key_content: None,
                key_passphrase,
                new_password,
                kdf: None,
            };
            let summary: VaultSummary = client.call_with_params(VAULT_IMPORT, &params).await?;
            print_vault_summary(&summary);
            Ok(())
        }
        VaultCommand::List => {
            let (mut client, _, _) = connect_client(cli, true).await?;
            let vaults: Vec<VaultSummary> = client.call(VAULT_LIST).await?;
            if vaults.is_empty() {
                println!("No vaults registered.");
            }
            for vault in vaults {
                print_vault_summary(&vault);
            }
            Ok(())
        }
        VaultCommand::Unlock { vault_id } => {
            let password = read_secret("FILEBOX_PASSWORD", "Vault password: ")?;
            let (mut client, _, _) = connect_client(cli, true).await?;
            let params = VaultUnlockParams {
                vault_id: vault_id.clone(),
                password,
                remember: false,
            };
            let _: VaultUnlockResult = client.call_with_params(VAULT_UNLOCK, &params).await?;
            println!("Vault {vault_id} unlocked");
            Ok(())
        }
        VaultCommand::Lock { vault_id } => {
            let (mut client, _, _) = connect_client(cli, true).await?;
            let _: Value = client
                .call_with_params(
                    VAULT_LOCK,
                    &VaultIdParams {
                        vault_id: vault_id.clone(),
                    },
                )
                .await?;
            println!("Vault {vault_id} locked");
            Ok(())
        }
        VaultCommand::Status { vault_id } => {
            let (mut client, _, _) = connect_client(cli, true).await?;
            let status: VaultStatusResult = client
                .call_with_params(
                    VAULT_STATUS,
                    &VaultIdParams {
                        vault_id: vault_id.clone(),
                    },
                )
                .await?;
            println!(
                "Vault {vault_id}: {}",
                if status.locked { "locked" } else { "unlocked" }
            );
            if status.mounts.is_empty() {
                println!("  mounts: none");
            } else {
                for mount in status.mounts {
                    println!(
                        "  mount {} -> {} ({:?}, read_only={})",
                        mount.mount_id, mount.mount_point, mount.status, mount.read_only
                    );
                }
            }
            Ok(())
        }
        VaultCommand::Remove {
            vault_id,
            delete_data,
        } => {
            let (mut client, _, _) = connect_client(cli, true).await?;
            let params = VaultRemoveParams {
                vault_id: vault_id.clone(),
                delete_data,
            };
            let _: Value = client.call_with_params(VAULT_REMOVE, &params).await?;
            if delete_data {
                println!("Vault {vault_id} removed and stored data deleted");
            } else {
                println!("Vault {vault_id} removed from registry (data preserved)");
            }
            Ok(())
        }
    }
}

async fn run_key(cli: &Cli, command: KeyCommand) -> Result<()> {
    match command {
        KeyCommand::Export {
            vault_id,
            out,
            no_passphrase,
            ..
        } => {
            let out_path = absolute_arg(&out)?;
            let (protection, passphrase, confirm_insecure) = if no_passphrase {
                ("none".to_string(), None, true)
            } else {
                let passphrase =
                    read_new_secret("FILEBOX_RECOVERY_PASSWORD", "Recovery passphrase: ")?;
                ("passphrase".to_string(), Some(passphrase), false)
            };
            let (mut client, _, _) = connect_client(cli, true).await?;
            let params = KeyExportParams {
                vault_id,
                out_path,
                protection,
                passphrase,
                confirm_insecure,
            };
            let result: KeyExportResult = client.call_with_params(KEY_EXPORT, &params).await?;
            println!("Recovery key written to: {}", result.path);
            println!("Checksum: {}", result.checksum);
            Ok(())
        }
        KeyCommand::ChangePassword { vault_id } => {
            let old_password = read_secret("FILEBOX_PASSWORD", "Current password: ")?;
            let new_password = read_new_secret("FILEBOX_NEW_PASSWORD", "New password: ")?;
            let (mut client, _, _) = connect_client(cli, true).await?;
            let params = KeyChangePasswordParams {
                vault_id: vault_id.clone(),
                old_password,
                new_password,
            };
            let _: Value = client
                .call_with_params(KEY_CHANGE_PASSWORD, &params)
                .await?;
            println!("Password changed for vault {vault_id}");
            Ok(())
        }
    }
}

async fn run_daemon(cli: &Cli, command: DaemonCommand) -> Result<()> {
    match command {
        DaemonCommand::Start { foreground } => {
            let paths = resolve_paths(cli);
            let endpoint = resolve_endpoint(cli, &paths);
            if foreground {
                spawn_daemon_foreground(cli, &paths, &endpoint)?;
                return Ok(());
            }
            if let Ok(mut client) = IpcClient::connect(&endpoint).await {
                let ping: PingResult = client.call(SYSTEM_PING).await?;
                println!("fileboxd is already running (pid {})", ping.pid);
                return Ok(());
            }
            spawn_daemon_detached(cli, &paths, &endpoint)?;
            wait_for_daemon(&endpoint, Duration::from_secs(5)).await?;
            let mut client = IpcClient::connect(&endpoint).await?;
            let ping: PingResult = client.call(SYSTEM_PING).await?;
            println!("fileboxd started (pid {}, endpoint {})", ping.pid, endpoint);
            Ok(())
        }
        DaemonCommand::Stop => {
            let paths = resolve_paths(cli);
            let endpoint = resolve_endpoint(cli, &paths);
            let mut client = IpcClient::connect(&endpoint)
                .await
                .map_err(|_| CliError::Message(format!("daemon is not running at {endpoint}")))?;
            let _: Value = client
                .call_with_params(SYSTEM_SHUTDOWN, &ShutdownParams::default())
                .await?;
            println!("fileboxd shutdown requested");
            Ok(())
        }
        DaemonCommand::Ping => {
            let (mut client, _, endpoint) = connect_client(cli, false).await?;
            let ping: PingResult = client.call(SYSTEM_PING).await?;
            println!(
                "fileboxd {} pid={} uptime={}s endpoint={}",
                ping.version, ping.pid, ping.uptime_secs, endpoint
            );
            Ok(())
        }
        DaemonCommand::Doctor => run_doctor(cli).await,
    }
}

async fn print_status(cli: &Cli) -> Result<()> {
    let (mut client, paths, endpoint) = connect_client(cli, true).await?;
    let ping: PingResult = client.call(SYSTEM_PING).await?;
    println!(
        "daemon: fileboxd {} pid={} uptime={}s",
        ping.version, ping.pid, ping.uptime_secs
    );
    println!("endpoint: {endpoint}");
    println!("home: {}", paths.root().display());
    let vaults: Vec<VaultSummary> = client.call(VAULT_LIST).await?;
    println!("vaults ({}):", vaults.len());
    for vault in vaults {
        print_vault_summary(&vault);
    }
    let mounts: Vec<MountInfo> = client.call(MOUNT_LIST).await?;
    if mounts.is_empty() {
        println!("mounts: none");
    } else {
        println!("mounts ({}):", mounts.len());
        for mount in mounts {
            println!(
                "  {} vault={} at {} read_only={} status={:?}",
                mount.mount_id, mount.vault_id, mount.mount_point, mount.read_only, mount.status
            );
        }
    }
    Ok(())
}

fn print_vault_summary(vault: &VaultSummary) {
    let state = if vault.locked { "locked" } else { "unlocked" };
    println!(
        "{}  {}  [{}]  {}  mounts={}",
        vault.id,
        vault.name,
        state,
        vault.storage_path,
        vault.mounts.len()
    );
}

async fn run_doctor(cli: &Cli) -> Result<()> {
    let paths = resolve_paths(cli);
    let endpoint = resolve_endpoint(cli, &paths);
    let mut failed = false;

    println!("FileBox doctor");
    println!("  home: {}", paths.root().display());
    println!("  endpoint: {endpoint}");

    match paths.create_dirs() {
        Ok(()) => println!("[ OK ] application directories are writable"),
        Err(err) => {
            println!("[FAIL] application directories: {err}");
            failed = true;
        }
    }

    match IpcClient::connect(&endpoint).await {
        Ok(mut client) => match client.call::<PingResult>(SYSTEM_PING).await {
            Ok(ping) => println!(
                "[ OK ] daemon reachable (version {}, pid {}, uptime {}s)",
                ping.version, ping.pid, ping.uptime_secs
            ),
            Err(err) => {
                println!("[FAIL] daemon ping failed: {err}");
                failed = true;
            }
        },
        Err(err) => {
            println!("[FAIL] daemon not reachable at {endpoint}: {err}");
            println!("       start it with: fileboxctl daemon start");
            failed = true;
        }
    }

    match mount_driver_status() {
        Ok(detail) => println!("[ OK ] mount driver: {detail}"),
        Err(detail) => {
            println!("[FAIL] mount driver: {detail}");
            failed = true;
        }
    }

    if failed {
        Err(CliError::Message("doctor found problems".to_string()))
    } else {
        println!("All checks passed.");
        Ok(())
    }
}

fn mount_driver_status() -> std::result::Result<String, String> {
    #[cfg(unix)]
    {
        let path_var = std::env::var_os("PATH").ok_or_else(|| "PATH is not set".to_string())?;
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("fusermount3");
            if candidate.is_file() {
                return Ok(format!("fusermount3 found at {}", candidate.display()));
            }
        }
        Err("fusermount3 not found (install fuse3)".to_string())
    }
    #[cfg(windows)]
    {
        let system_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let driver = system_root
            .join("System32")
            .join("drivers")
            .join("dokan2.sys");
        let dll = system_root.join("System32").join("dokan2.dll");
        if driver.is_file() && dll.is_file() {
            Ok(format!("Dokan2 driver found ({})", driver.display()))
        } else {
            Err("Dokan2 driver not installed (install Dokan 2.x)".to_string())
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err("platform mount driver check is not implemented".to_string())
    }
}

fn resolve_paths(cli: &Cli) -> AppPaths {
    match &cli.home {
        Some(home) => AppPaths::with_root(home),
        None => AppPaths::resolve(),
    }
}

fn resolve_endpoint(cli: &Cli, paths: &AppPaths) -> IpcEndpoint {
    match &cli.socket {
        Some(socket) => IpcEndpoint::from_string(socket.clone()),
        None => IpcEndpoint::default_for_paths(paths),
    }
}

struct WebSettings {
    paths: AppPaths,
    enabled: bool,
    bind: String,
    port: u16,
    token_file: PathBuf,
}

impl WebSettings {
    fn token_path(&self) -> PathBuf {
        let configured = Path::new(&self.token_file);
        if configured.is_absolute() {
            configured.to_path_buf()
        } else {
            self.paths.root().join(configured)
        }
    }
}

fn load_web_settings(cli: &Cli) -> Result<WebSettings> {
    let paths = resolve_paths(cli);
    let config_path = paths.config_dir().join("config.toml");
    let text = match std::fs::read_to_string(&config_path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err.into()),
    };
    let value: toml::Value = if text.trim().is_empty() {
        toml::Value::Table(Default::default())
    } else {
        toml::from_str(&text)
            .map_err(|err| CliError::Message(format!("invalid config.toml: {err}")))?
    };
    let web = value.get("web").and_then(toml::Value::as_table);
    let enabled = web
        .and_then(|table| table.get("enabled"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(true);
    let bind = web
        .and_then(|table| table.get("bind"))
        .and_then(toml::Value::as_str)
        .unwrap_or("127.0.0.1")
        .to_string();
    let port_value = web
        .and_then(|table| table.get("port"))
        .and_then(toml::Value::as_integer)
        .unwrap_or(24119);
    let port = u16::try_from(port_value)
        .map_err(|_| CliError::Message("web.port in config.toml is out of range".to_string()))?;
    let token_file = web
        .and_then(|table| table.get("token_file"))
        .and_then(toml::Value::as_str)
        .unwrap_or("config/web.token")
        .to_string();
    Ok(WebSettings {
        paths,
        enabled,
        bind,
        port,
        token_file: PathBuf::from(token_file),
    })
}

fn read_web_token(cli: &Cli) -> Result<(WebSettings, String)> {
    let settings = load_web_settings(cli)?;
    let path = settings.token_path();
    let token = std::fs::read_to_string(&path)
        .map_err(|err| {
            CliError::Message(format!(
                "web token is not available at {} (is fileboxd running?): {err}",
                path.display()
            ))
        })?
        .trim()
        .to_string();
    if token.is_empty() {
        return Err(CliError::Message(format!(
            "web token file {} is empty",
            path.display()
        )));
    }
    Ok((settings, token))
}

fn web_login_url(cli: &Cli) -> Result<String> {
    let (settings, token) = read_web_token(cli)?;
    if !settings.enabled {
        return Err(CliError::Message(
            "built-in web UI is disabled in config.toml (web.enabled = false)".to_string(),
        ));
    }
    let port_path = settings.paths.run_dir().join("web.port");
    let actual_port = match std::fs::read_to_string(&port_path) {
        Ok(text) => text.trim().parse::<u16>().ok().filter(|port| *port != 0),
        Err(_) => None,
    };
    let port = actual_port.unwrap_or(settings.port);
    if port == 0 {
        return Err(CliError::Message(
            "web server has not reported a port yet (is fileboxd running?)".to_string(),
        ));
    }
    let host = if settings.bind.eq_ignore_ascii_case("localhost") {
        "localhost".to_string()
    } else {
        match settings.bind.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V6(ip)) => format!("[{ip}]"),
            Ok(ip) => ip.to_string(),
            Err(_) => settings.bind.clone(),
        }
    };
    Ok(format!("http://{host}:{port}/?token={token}"))
}

async fn connect_client(cli: &Cli, auto_start: bool) -> Result<(IpcClient, AppPaths, IpcEndpoint)> {
    let paths = resolve_paths(cli);
    let endpoint = resolve_endpoint(cli, &paths);
    match IpcClient::connect(&endpoint).await {
        Ok(client) => Ok((client, paths, endpoint)),
        Err(_connect_err) if auto_start && !cli.no_auto_start => {
            spawn_daemon_detached(cli, &paths, &endpoint)?;
            wait_for_daemon(&endpoint, Duration::from_secs(5)).await?;
            let client = IpcClient::connect(&endpoint).await?;
            Ok((client, paths, endpoint))
        }
        Err(err) => Err(CliError::Message(format!(
            "failed to connect to daemon at {endpoint}: {err}"
        ))),
    }
}

async fn wait_for_daemon(endpoint: &IpcEndpoint, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        match IpcClient::connect(endpoint).await {
            Ok(mut client) => match client.call::<PingResult>(SYSTEM_PING).await {
                Ok(_) => return Ok(()),
                Err(err) if Instant::now() < deadline => {
                    let _ = err;
                }
                Err(err) => {
                    return Err(CliError::Message(format!(
                        "daemon started but ping failed: {err}"
                    )))
                }
            },
            Err(_) if Instant::now() < deadline => {}
            Err(err) => {
                return Err(CliError::Message(format!(
                    "daemon did not start at {endpoint}: {err}"
                )))
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn daemon_binary() -> PathBuf {
    let exe_name = if cfg!(windows) {
        "fileboxd.exe"
    } else {
        "fileboxd"
    };
    if let Ok(current) = std::env::current_exe() {
        if let Some(dir) = current.parent() {
            let sibling = dir.join(exe_name);
            if sibling.is_file() {
                return sibling;
            }
        }
    }
    PathBuf::from(exe_name)
}

fn spawn_daemon_foreground(cli: &Cli, paths: &AppPaths, endpoint: &IpcEndpoint) -> Result<()> {
    let status = ProcessCommand::new(daemon_binary())
        .arg("--home")
        .arg(paths.root())
        .arg("--socket")
        .arg(endpoint.as_str())
        .arg("--foreground")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;
    if !status.success() {
        return Err(CliError::Message(format!(
            "fileboxd exited with status {status}"
        )));
    }
    let _ = cli;
    Ok(())
}

fn spawn_daemon_detached(cli: &Cli, paths: &AppPaths, endpoint: &IpcEndpoint) -> Result<()> {
    let program = daemon_binary();
    let args = [
        std::ffi::OsString::from("--home"),
        paths.root().as_os_str().to_os_string(),
        std::ffi::OsString::from("--socket"),
        std::ffi::OsString::from(endpoint.as_str()),
        std::ffi::OsString::from("--foreground"),
    ];
    #[cfg(unix)]
    {
        ProcessCommand::new(&program)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    #[cfg(windows)]
    {
        detach_windows::spawn(&program, &args)?;
    }
    let _ = cli;
    Ok(())
}

#[cfg(windows)]
mod detach_windows {
    //! Spawn the daemon with `bInheritHandles = FALSE` so it cannot keep the
    //! caller's stdout/stderr pipes (or any other inheritable handle) open.

    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, PROCESS_INFORMATION,
        STARTUPINFOW,
    };

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn push_quoted(command_line: &mut Vec<u16>, arg: &OsStr) {
        let units: Vec<u16> = arg.encode_wide().collect();
        let needs_quotes = units.is_empty()
            || units
                .iter()
                .any(|&c| c == u16::from(b' ') || c == u16::from(b'\t') || c == u16::from(b'"'));
        if !needs_quotes {
            command_line.extend_from_slice(&units);
            return;
        }
        command_line.push(u16::from(b'"'));
        let mut backslashes = 0usize;
        for unit in units {
            if unit == u16::from(b'\\') {
                backslashes += 1;
            } else if unit == u16::from(b'"') {
                for _ in 0..(backslashes * 2 + 1) {
                    command_line.push(u16::from(b'\\'));
                }
                backslashes = 0;
                command_line.push(unit);
            } else {
                for _ in 0..backslashes {
                    command_line.push(u16::from(b'\\'));
                }
                backslashes = 0;
                command_line.push(unit);
            }
        }
        for _ in 0..(backslashes * 2) {
            command_line.push(u16::from(b'\\'));
        }
        command_line.push(u16::from(b'"'));
    }

    pub fn spawn(program: &Path, args: &[std::ffi::OsString]) -> io::Result<()> {
        let application = wide(program.as_os_str());
        let mut command_line = Vec::new();
        push_quoted(&mut command_line, program.as_os_str());
        for arg in args {
            command_line.push(u16::from(b' '));
            push_quoted(&mut command_line, arg.as_os_str());
        }
        command_line.push(0);

        let startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
        let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: all pointers reference valid, null-terminated UTF-16 buffers
        // that live for the duration of the call; bInheritHandles is FALSE and
        // no attribute list is supplied, so no parent handles are inherited.
        let created = unsafe {
            CreateProcessW(
                application.as_ptr(),
                command_line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP,
                std::ptr::null(),
                std::ptr::null(),
                &startup,
                &mut process,
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: both handles were returned by a successful CreateProcessW.
        unsafe {
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);
        }
        Ok(())
    }
}

fn absolute_arg(path: &Path) -> Result<String> {
    if path.as_os_str().is_empty() {
        return Err(CliError::Message("path must not be empty".to_string()));
    }
    let absolute = std::path::absolute(path)?;
    Ok(absolute.to_string_lossy().into_owned())
}

fn read_secret(env_var: &str, prompt: &str) -> Result<String> {
    if let Ok(value) = std::env::var(env_var) {
        if !value.is_empty() {
            return Ok(value);
        }
    }
    let value = rpassword::prompt_password(prompt)
        .map_err(|err| CliError::Message(format!("failed to read secret: {err}")))?;
    if value.is_empty() {
        return Err(CliError::Message("secret must not be empty".to_string()));
    }
    Ok(value)
}

fn read_new_secret(env_var: &str, prompt: &str) -> Result<String> {
    if let Ok(value) = std::env::var(env_var) {
        if !value.is_empty() {
            return Ok(value);
        }
    }
    let first = rpassword::prompt_password(prompt)
        .map_err(|err| CliError::Message(format!("failed to read secret: {err}")))?;
    if first.is_empty() {
        return Err(CliError::Message("secret must not be empty".to_string()));
    }
    let second = rpassword::prompt_password("Confirm secret: ")
        .map_err(|err| CliError::Message(format!("failed to read secret: {err}")))?;
    if first != second {
        return Err(CliError::Message("passwords do not match".to_string()));
    }
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_arg_makes_absolute_and_rejects_empty() {
        let absolute = absolute_arg(Path::new("relative/path.txt")).unwrap();
        assert!(Path::new(&absolute).is_absolute());
        assert!(Path::new(&absolute).ends_with(Path::new("relative").join("path.txt")));
        assert!(absolute_arg(Path::new("")).is_err());
    }

    #[test]
    fn secrets_prefer_environment() {
        std::env::set_var("FILEBOX_CLI_TEST_SECRET", "from-env");
        assert_eq!(
            read_secret("FILEBOX_CLI_TEST_SECRET", "ignored: ").unwrap(),
            "from-env"
        );
        assert_eq!(
            read_new_secret("FILEBOX_CLI_TEST_SECRET", "ignored: ").unwrap(),
            "from-env"
        );
        std::env::remove_var("FILEBOX_CLI_TEST_SECRET");
    }
}
