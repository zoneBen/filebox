//! `fileboxd` entry point.

use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use filebox_core::config::AppPaths;
use filebox_daemon::config::AppConfig;
use filebox_daemon::{AppState, Daemon, DaemonWebBackend};
use filebox_ipc::IpcEndpoint;
use filebox_web::{WebServer, WebServerConfig};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "fileboxd", version, about = "FileBox encrypted vault daemon")]
struct Cli {
    /// Override the FileBox home directory (default /opt/apps/filebox on Linux)
    #[arg(long)]
    home: Option<PathBuf>,
    /// Override the IPC endpoint (socket path or Windows named pipe)
    #[arg(long)]
    socket: Option<String>,
    /// Run in the foreground (accepted for service compatibility; fileboxd always runs in foreground)
    #[arg(long)]
    foreground: bool,
    /// Override configured log level (error/warn/info/debug/trace)
    #[arg(long)]
    log_level: Option<String>,
}

fn main() {
    let cli = Cli::parse();
    let paths = match &cli.home {
        Some(home) => AppPaths::with_root(home),
        None => AppPaths::resolve(),
    };
    if let Err(err) = paths.create_dirs() {
        eprintln!("fileboxd: failed to create data directories: {err}");
        std::process::exit(1);
    }
    let config = match AppConfig::load_or_create(&paths) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("fileboxd: failed to load configuration: {err}");
            std::process::exit(1);
        }
    };
    let log_level = cli
        .log_level
        .clone()
        .unwrap_or_else(|| config.general.log_level.clone());
    let _log_guard = init_logging(&paths, &log_level);

    let _foreground = cli.foreground;
    let endpoint = match &cli.socket {
        Some(socket) => IpcEndpoint::from_string(socket.clone()),
        None => IpcEndpoint::default_for_paths(&paths),
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("fileboxd: failed to start async runtime: {err}");
            std::process::exit(1);
        }
    };
    if let Err(err) = runtime.block_on(run(paths, endpoint)) {
        tracing::error!(error = %err, "fileboxd exited with error");
        eprintln!("fileboxd: {err}");
        std::process::exit(1);
    }
}

async fn run(paths: AppPaths, endpoint: IpcEndpoint) -> std::io::Result<()> {
    let state = Arc::new(
        AppState::new(paths, endpoint.clone())
            .map_err(|err| std::io::Error::other(format!("init failed: {err}")))?,
    );
    let daemon = Daemon::bind(state.clone(), &endpoint)?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        endpoint = %endpoint,
        pid = std::process::id(),
        "fileboxd started"
    );

    let web_task = start_web_server(&state).await?;

    // Trusted machines: unlock vaults with stored credentials and remount
    // their last mount point in the background so startup is never blocked.
    let auto_state = state.clone();
    tokio::task::spawn_blocking(move || {
        filebox_daemon::auto_start::auto_unlock_and_mount(&auto_state);
    });

    let signal_state = state.clone();
    let signal_task = tokio::spawn(async move {
        wait_for_signal().await;
        tracing::info!("shutdown signal received");
        signal_state.request_shutdown();
    });

    let result = daemon.run().await;
    signal_task.abort();
    if let Some(task) = web_task {
        match tokio::time::timeout(std::time::Duration::from_secs(2), task).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                if err.is_panic() {
                    tracing::warn!("web server task panicked");
                }
            }
            Err(_) => tracing::warn!("web server did not stop within timeout"),
        }
    }
    result
}

async fn start_web_server(
    state: &Arc<AppState>,
) -> std::io::Result<Option<tokio::task::JoinHandle<()>>> {
    let config = state.config_snapshot();
    if !config.web.enabled {
        tracing::info!("built-in web UI disabled by configuration");
        return Ok(None);
    }
    let paths = state.paths().clone();
    let token_file = {
        let configured = std::path::PathBuf::from(&config.web.token_file);
        if configured.is_absolute() {
            configured
        } else {
            paths.root().join(configured)
        }
    };
    let web_config = WebServerConfig {
        bind: config.web.bind.clone(),
        port: config.web.port,
        token_file,
        data_dir: paths.data_dir(),
    };
    let web = WebServer::bind(web_config, Arc::new(DaemonWebBackend::new(state.clone())))
        .await
        .map_err(|err| {
            tracing::error!(error = %err, "failed to start built-in web UI");
            err
        })?;
    let addr = web.local_addr();
    let port_path = paths.run_dir().join("web.port");
    if let Err(err) = std::fs::write(&port_path, format!("{}\n", addr.port())) {
        tracing::warn!(error = %err, path = %port_path.display(), "failed to write web.port");
    }
    tracing::info!(address = %addr, "built-in web UI listening on http://{addr}/");
    let shutdown_rx = state.shutdown_receiver();
    let task = tokio::spawn(async move {
        if let Err(err) = web.run(shutdown_rx).await {
            tracing::error!(error = %err, "web server stopped with error");
        }
    });
    Ok(Some(task))
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn init_logging(
    paths: &AppPaths,
    level: &str,
) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let logs_dir = paths.logs_dir();
    if let Err(err) = std::fs::create_dir_all(&logs_dir) {
        eprintln!("fileboxd: failed to create log directory: {err}");
        return None;
    }
    let file_appender = tracing_appender::rolling::daily(&logs_dir, "fileboxd.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new(format!("fileboxd={level},filebox_daemon={level},info"))
    });
    let stderr_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_target(false);
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(non_blocking)
        .with_ansi(false)
        .with_target(true);
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(stderr_layer)
        .with(file_layer)
        .try_init();
    Some(guard)
}
