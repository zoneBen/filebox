//! Web token, sessions, cookie helpers and login throttling.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use rand::rngs::OsRng;
use rand::RngCore;
use subtle::ConstantTimeEq as _;

/// Session cookie name.
pub const SESSION_COOKIE: &str = "filebox_session";
/// Sliding session lifetime (12 hours).
pub const SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);
/// Consecutive login failures before a lockout.
pub const MAX_LOGIN_FAILURES: u32 = 5;
/// Login lockout duration.
pub const LOGIN_LOCKOUT: Duration = Duration::from_secs(5 * 60);

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Constant-time comparison for secrets.
pub fn constant_time_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

/// Load `web.token` or generate and persist a new 32-byte token (0600 on Unix).
pub fn load_or_create_token(path: &Path) -> io::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(existing) => {
            let token = existing.trim();
            if !token.is_empty() {
                return Ok(token.to_string());
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let token = random_token();
    filebox_core::repo::temp::write_atomic(path, token.as_bytes())
        .map_err(|err| io::Error::other(err.to_string()))?;
    Ok(token)
}

/// Extract a cookie value from request headers.
pub fn cookie_value(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    for value in headers.get_all(axum::http::header::COOKIE) {
        let Ok(text) = value.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            let pair = pair.trim();
            if let Some((key, value)) = pair.split_once('=') {
                if key.trim() == name {
                    let value = value.trim();
                    if !value.is_empty() {
                        return Some(value.to_string());
                    }
                }
            }
        }
    }
    None
}

/// In-memory browser sessions with sliding expiry.
#[derive(Debug, Default)]
pub struct SessionStore {
    sessions: HashMap<String, Instant>,
}

impl SessionStore {
    /// Create a new session id valid until `now + SESSION_TTL`.
    pub fn create(&mut self, now: Instant) -> String {
        let id = random_token();
        self.sessions.insert(id.clone(), now + SESSION_TTL);
        id
    }

    /// Validate and slide a session. Expired sessions are removed.
    pub fn validate(&mut self, id: &str, now: Instant) -> bool {
        let Some(expires) = self.sessions.get(id).copied() else {
            return false;
        };
        if now >= expires {
            self.sessions.remove(id);
            return false;
        }
        self.sessions.insert(id.to_string(), now + SESSION_TTL);
        true
    }

    /// Remove a session.
    pub fn remove(&mut self, id: &str) {
        self.sessions.remove(id);
    }

    /// Active session count.
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    /// Whether no sessions are active.
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }
}

/// Consecutive-failure login throttle with backoff and lockout.
#[derive(Debug, Default)]
pub struct LoginLimiter {
    failures: u32,
    locked_until: Option<Instant>,
}

/// Result of attempting a login while throttled.
impl LoginLimiter {
    /// Check whether login is currently locked. Returns remaining lock time.
    pub fn check(&mut self, now: Instant) -> Result<(), Duration> {
        match self.locked_until {
            Some(until) if now < until => Err(until - now),
            Some(_) => {
                self.locked_until = None;
                self.failures = 0;
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Record a failed attempt and return the backoff delay to apply.
    pub fn record_failure(&mut self, now: Instant) -> Duration {
        self.failures = self.failures.saturating_add(1);
        if self.failures >= MAX_LOGIN_FAILURES {
            self.locked_until = Some(now + LOGIN_LOCKOUT);
            self.failures = 0;
            return LOGIN_LOCKOUT;
        }
        if self.failures <= 1 {
            return Duration::ZERO;
        }
        let shift = self.failures - 2;
        Duration::from_secs(1u64 << shift.min(6)).min(Duration::from_secs(60))
    }

    /// Reset throttling after a successful login.
    pub fn record_success(&mut self) {
        self.failures = 0;
        self.locked_until = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_created_once_with_private_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config").join("web.token");
        let first = load_or_create_token(&path).unwrap();
        assert_eq!(first.len(), 43);
        assert!(path.is_file());
        let second = load_or_create_token(&path).unwrap();
        assert_eq!(first, second);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn empty_token_file_is_regenerated() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("web.token");
        std::fs::write(&path, "  \n").unwrap();
        let token = load_or_create_token(&path).unwrap();
        assert_eq!(token.len(), 43);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), token);
    }

    #[test]
    fn constant_time_eq_matches_semantics() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "abcd"));
    }

    #[test]
    fn cookie_parser_finds_named_cookie() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::COOKIE,
            "other=1; filebox_session=abc123; x=y".parse().unwrap(),
        );
        assert_eq!(
            cookie_value(&headers, SESSION_COOKIE).as_deref(),
            Some("abc123")
        );
        assert_eq!(cookie_value(&headers, "missing"), None);
    }

    #[test]
    fn sessions_slide_and_expire() {
        let now = Instant::now();
        let mut store = SessionStore::default();
        let id = store.create(now);
        assert_eq!(store.len(), 1);
        assert!(store.validate(&id, now + Duration::from_secs(60)));
        // Sliding expiry extends from validation time.
        assert!(store.validate(&id, now + SESSION_TTL + Duration::from_secs(30)));
        assert!(!store.validate(&id, now + SESSION_TTL * 2 + Duration::from_secs(120)));
        assert!(store.is_empty());
    }

    #[test]
    fn limiter_backs_off_then_locks() {
        let now = Instant::now();
        let mut limiter = LoginLimiter::default();
        assert_eq!(limiter.check(now), Ok(()));
        assert_eq!(limiter.record_failure(now), Duration::ZERO);
        assert_eq!(limiter.record_failure(now), Duration::from_secs(1));
        assert_eq!(limiter.record_failure(now), Duration::from_secs(2));
        assert_eq!(limiter.record_failure(now), Duration::from_secs(4));
        assert_eq!(limiter.record_failure(now), LOGIN_LOCKOUT);
        assert_eq!(
            limiter.check(now + Duration::from_secs(10)),
            Err(LOGIN_LOCKOUT - Duration::from_secs(10))
        );
        assert_eq!(
            limiter.check(now + LOGIN_LOCKOUT + Duration::from_secs(1)),
            Ok(())
        );
        limiter.record_failure(now);
        limiter.record_success();
        assert_eq!(limiter.check(now), Ok(()));
    }
}
