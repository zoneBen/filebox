//! Local HTTP server setup, middleware, embedded static assets and WebSocket route.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::http::{HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use filebox_ipc::protocol::RpcNotification;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};

use crate::api;
use crate::auth::{
    constant_time_eq, cookie_value, load_or_create_token, LoginLimiter, SessionStore,
    SESSION_COOKIE,
};
use crate::error::WebError;
use crate::ws;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/assets.rs"));
}

/// Maximum JSON request body size (1 MiB).
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
img-src 'self' data:; connect-src 'self' ws://127.0.0.1:* ws://localhost:* ws://[::1]:*; \
frame-ancestors 'none'; base-uri 'self'; object-src 'none'";

/// Bridge into the daemon's RPC dispatcher and event bus.
pub trait WebBackend: Send + Sync + 'static {
    /// Dispatch one IPC request synchronously (called on a blocking thread).
    fn dispatch(
        &self,
        request: &filebox_ipc::protocol::RpcRequest,
    ) -> filebox_ipc::protocol::RpcResponse;
    /// Subscribe to daemon event notifications.
    fn subscribe_events(&self) -> broadcast::Receiver<RpcNotification>;
}

/// Resolved runtime options for the built-in web server.
#[derive(Debug, Clone)]
pub struct WebServerConfig {
    pub bind: String,
    pub port: u16,
    pub token_file: PathBuf,
    pub data_dir: PathBuf,
}

/// Validate and parse a loopback bind address.
pub fn parse_loopback_bind(bind: &str) -> Result<IpAddr, String> {
    let trimmed = bind.trim();
    if trimmed.eq_ignore_ascii_case("localhost") {
        return Ok(IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
    let ip: IpAddr = trimmed.parse().map_err(|_| {
        "web.bind must be a loopback IP address (for example 127.0.0.1)".to_string()
    })?;
    if !ip.is_loopback() {
        return Err(
            "web.bind must be a loopback address; non-loopback binds are refused".to_string(),
        );
    }
    Ok(ip)
}

/// Shared runtime state for HTTP handlers.
pub(crate) struct WebState {
    pub(crate) backend: Arc<dyn WebBackend>,
    pub(crate) token: String,
    pub(crate) sessions: Mutex<SessionStore>,
    pub(crate) limiter: Mutex<LoginLimiter>,
    pub(crate) data_dir: PathBuf,
}

impl WebState {
    /// Validate a session cookie; returns the session id when active.
    pub(crate) fn require_session(
        &self,
        headers: &axum::http::HeaderMap,
    ) -> Result<String, WebError> {
        let Some(session_id) = cookie_value(headers, SESSION_COOKIE) else {
            return Err(WebError::new(
                StatusCode::UNAUTHORIZED,
                "UNAUTHENTICATED",
                "authentication required",
            ));
        };
        let valid = self
            .sessions
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .validate(&session_id, Instant::now());
        if valid {
            Ok(session_id)
        } else {
            Err(WebError::new(
                StatusCode::UNAUTHORIZED,
                "UNAUTHENTICATED",
                "session is invalid or expired",
            ))
        }
    }

    /// Authenticate a WebSocket upgrade via session cookie or `?token=`.
    pub(crate) fn authenticate_ws(
        &self,
        headers: &axum::http::HeaderMap,
        query_token: Option<&str>,
    ) -> Result<(), WebError> {
        if self.require_session(headers).is_ok() {
            return Ok(());
        }
        if let Some(token) = query_token {
            if constant_time_eq(token.trim(), &self.token) {
                return Ok(());
            }
        }
        Err(WebError::new(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "authentication required",
        ))
    }
}

/// Bound web server ready to be served.
pub struct WebServer {
    listener: TcpListener,
    state: Arc<WebState>,
    local_addr: SocketAddr,
}

impl WebServer {
    /// Validate options, load/create the token and bind the loopback listener.
    pub async fn bind(config: WebServerConfig, backend: Arc<dyn WebBackend>) -> io::Result<Self> {
        let ip = parse_loopback_bind(&config.bind)
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
        let token = load_or_create_token(&config.token_file)?;
        let listener = TcpListener::bind(SocketAddr::new(ip, config.port)).await?;
        let local_addr = listener.local_addr()?;
        let state = Arc::new(WebState {
            backend,
            token,
            sessions: Mutex::new(SessionStore::default()),
            limiter: Mutex::new(LoginLimiter::default()),
            data_dir: config.data_dir,
        });
        Ok(Self {
            listener,
            state,
            local_addr,
        })
    }

    /// Actual bound address (useful when configured port is 0).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Web login token.
    pub fn token(&self) -> &str {
        &self.state.token
    }

    /// Build the router for tests or embedding.
    pub fn router(&self) -> Router {
        build_router(self.state.clone())
    }

    /// Serve until `shutdown` becomes true or the sender is dropped.
    pub async fn run(self, shutdown: watch::Receiver<bool>) -> io::Result<()> {
        let router = build_router(self.state);
        axum::serve(self.listener, router)
            .with_graceful_shutdown(wait_shutdown(shutdown))
            .await
    }
}

async fn wait_shutdown(mut rx: watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            break;
        }
    }
}

fn build_router(state: Arc<WebState>) -> Router {
    Router::new()
        .route("/api/auth/login", post(api::login))
        .route("/api/auth/logout", post(api::logout))
        .route("/api/events", get(ws::events_ws))
        .route("/api/system/ping", get(api::system_ping))
        .route("/api/system/app-info", get(api::system_app_info))
        .route("/api/system/shutdown", post(api::system_shutdown))
        .route("/api/vaults", get(api::vault_list).post(api::vault_create))
        .route("/api/vaults/register", post(api::vault_register))
        .route("/api/vaults/import", post(api::vault_import))
        .route(
            "/api/vaults/{id}",
            get(api::vault_status).delete(api::vault_remove),
        )
        .route("/api/vaults/{id}/unlock", post(api::vault_unlock))
        .route("/api/vaults/{id}/usage", get(api::vault_usage))
        .route("/api/vaults/{id}/lock", post(api::vault_lock))
        .route("/api/vaults/{id}/key/export", post(api::key_export))
        .route(
            "/api/vaults/{id}/key/change-password",
            post(api::key_change_password),
        )
        .route("/api/mounts", get(api::mount_list).post(api::mount_mount))
        .route("/api/mounts/candidates", get(api::mount_candidates))
        .route(
            "/api/mounts/{id}",
            axum::routing::delete(api::mount_unmount),
        )
        .route(
            "/api/config",
            get(api::config_get).patch(api::config_update),
        )
        .route(
            "/api/sync/accounts",
            get(api::sync_accounts_list).post(api::sync_account_add),
        )
        .route(
            "/api/sync/accounts/{id}",
            axum::routing::patch(api::sync_account_update).delete(api::sync_account_remove),
        )
        .route("/api/sync/accounts/{id}/test", post(api::sync_account_test))
        .route(
            "/api/sync/targets",
            get(api::sync_targets_list).post(api::sync_target_add),
        )
        .route(
            "/api/sync/targets/{id}",
            get(api::sync_status)
                .patch(api::sync_target_update)
                .delete(api::sync_target_remove),
        )
        .route("/api/sync/targets/{id}/status", get(api::sync_status))
        .route("/api/sync/targets/{id}/test", post(api::sync_target_test))
        .route("/api/sync/targets/{id}/run", post(api::sync_run))
        .route("/api/sync/targets/{id}/pause", post(api::sync_pause))
        .route("/api/sync/targets/{id}/resume", post(api::sync_resume))
        .route("/api/sync/targets/{id}/conflicts", get(api::sync_conflicts))
        .route("/api/events/subscribe", post(api::events_subscribe))
        .fallback(static_handler)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn(csrf_guard))
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

async fn csrf_guard(req: Request, next: Next) -> Response {
    let is_api = req.uri().path().starts_with("/api/");
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if is_api && !safe {
        let json_content_type = req
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
            .unwrap_or(false);
        let marker = req
            .headers()
            .get("x-filebox-request")
            .and_then(|value| value.to_str().ok())
            == Some("1");
        if !json_content_type || !marker {
            return WebError::new(
                StatusCode::FORBIDDEN,
                "CSRF_REJECTED",
                "mutating API requests require Content-Type: application/json and X-FileBox-Request: 1",
            )
            .into_response();
        }
    }
    next.run(req).await
}

async fn security_headers(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(
        axum::http::header::X_FRAME_OPTIONS,
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        axum::http::header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("permissions-policy"),
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    response
}

fn find_asset(path: &str) -> Option<&'static embedded::EmbeddedAsset> {
    embedded::ASSETS.iter().find(|asset| asset.path == path)
}

async fn static_handler(State(_state): State<Arc<WebState>>, method: Method, uri: Uri) -> Response {
    if !matches!(method, Method::GET | Method::HEAD) {
        return WebError::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "METHOD_NOT_ALLOWED",
            "method not allowed",
        )
        .into_response();
    }
    let path = uri.path();
    if path.starts_with("/api/") {
        return WebError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "API endpoint not found")
            .into_response();
    }
    if !embedded::HAS_FRONTEND {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(CONTENT_TYPE, "text/html; charset=utf-8")],
            "<!doctype html><title>FileBox</title><p>FileBox Web UI is not embedded in this build. Build apps/web first.</p>",
        )
            .into_response();
    }
    let requested = path.trim_start_matches('/');
    let mut fallback = false;
    let asset = if requested.is_empty() || requested == "index.html" {
        find_asset("index.html")
    } else if let Some(found) = find_asset(requested) {
        Some(found)
    } else if Path::new(requested).extension().is_some() {
        None
    } else {
        fallback = true;
        find_asset("index.html")
    };
    let Some(asset) = asset else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let cache = if fallback || asset.path == "index.html" {
        "no-cache"
    } else if asset.path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(asset.bytes)
    };
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, asset.content_type)
        .header(CACHE_CONTROL, cache)
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    if method == Method::HEAD {
        response.headers_mut().insert(
            axum::http::header::CONTENT_LENGTH,
            HeaderValue::from_str(&asset.bytes.len().to_string())
                .unwrap_or_else(|_| HeaderValue::from_static("0")),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_bind_validation() {
        assert!(parse_loopback_bind("127.0.0.1").is_ok());
        assert!(parse_loopback_bind("127.0.0.2").is_ok());
        assert!(parse_loopback_bind("localhost").is_ok());
        assert!(parse_loopback_bind("::1").is_ok());
        assert!(parse_loopback_bind("0.0.0.0").is_err());
        assert!(parse_loopback_bind("192.168.1.10").is_err());
        assert!(parse_loopback_bind("example.com").is_err());
        assert!(parse_loopback_bind("").is_err());
    }
}
