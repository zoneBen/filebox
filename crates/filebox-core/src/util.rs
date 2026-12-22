//! Small internal helpers.

use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// Current UTC time formatted as RFC 3339 (e.g. `2026-12-22T08:00:00Z`).
pub(crate) fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

/// Validate an RFC 3339 timestamp string.
pub(crate) fn is_valid_rfc3339(s: &str) -> bool {
    OffsetDateTime::parse(s, &Rfc3339).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_is_valid_rfc3339() {
        let now = now_rfc3339();
        assert!(is_valid_rfc3339(&now), "got {now}");
        assert!(!is_valid_rfc3339("not a date"));
    }
}
