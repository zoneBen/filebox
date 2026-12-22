//! FileBox built-in browser Web UI server.
//!
//! Provides token login with HttpOnly session cookies, CSRF header checks,
//! loopback-only binding, a JSON API mirroring daemon IPC methods, a WebSocket
//! event stream and embedded `apps/web/dist` static assets.

mod api;
pub mod auth;
pub mod error;
mod server;
mod ws;

pub use auth::{
    constant_time_eq, cookie_value, load_or_create_token, LoginLimiter, SessionStore,
    LOGIN_LOCKOUT, MAX_LOGIN_FAILURES, SESSION_COOKIE, SESSION_TTL,
};
pub use error::WebError;
pub use server::{parse_loopback_bind, WebBackend, WebServer, WebServerConfig, MAX_BODY_BYTES};
