//! Access-log line parser for Apache/Nginx logs.
//!
//! Supports the two most common on-disk formats:
//!
//! - **Common Log Format (CLF)**:
//!   `host ident authuser [date] "METHOD path proto" status bytes`
//! - **Combined**: CLF plus a trailing `"referer" "user-agent"`.
//!
//! Parsing is regex-based and allocation-light: each line yields at most one
//! [`LogEntry`]. Lines that do not match are reported as unparsed by the
//! caller — the parser never panics on malformed input.

use std::sync::OnceLock;

use regex::Regex;

/// Which log grammar to apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// Try combined first, then fall back to common.
    Auto,
    /// Common Log Format only.
    Common,
    /// Combined Log Format only.
    Combined,
}

/// One successfully parsed access-log record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// Client IP or hostname (first field).
    pub host: String,
    /// Raw timestamp string as it appears between the brackets.
    pub timestamp: String,
    /// HTTP method (e.g. `GET`).
    pub method: String,
    /// Request path/target.
    pub path: String,
    /// HTTP status code.
    pub status: u16,
    /// Response size in bytes; a `-` in the log maps to `0`.
    pub bytes: u64,
}

impl LogEntry {
    /// Hour-of-day bucket derived from the timestamp.
    ///
    /// Apache/Nginx timestamps look like `10/Oct/2000:13:55:36 -0700`; the hour
    /// is the two digits immediately after the first `:`. Returns the two-digit
    /// hour (e.g. `"13"`) or `"unknown"` when it cannot be determined.
    pub fn hour_bucket(&self) -> String {
        hour_from_timestamp(&self.timestamp).unwrap_or_else(|| "unknown".to_string())
    }

    /// Calendar date as an ISO `YYYY-MM-DD` key for range filtering.
    pub fn date_bucket(&self) -> Option<String> {
        let date = self.timestamp.split_once(':')?.0;
        let mut parts = date.split('/');
        let day = parts.next()?.parse::<u8>().ok()?;
        let month = match parts.next()? {
            "Jan" => 1,
            "Feb" => 2,
            "Mar" => 3,
            "Apr" => 4,
            "May" => 5,
            "Jun" => 6,
            "Jul" => 7,
            "Aug" => 8,
            "Sep" => 9,
            "Oct" => 10,
            "Nov" => 11,
            "Dec" => 12,
            _ => return None,
        };
        let year = parts.next()?.parse::<u16>().ok()?;
        if parts.next().is_some() || !(1..=31).contains(&day) || year == 0 {
            return None;
        }
        Some(format!("{year:04}-{month:02}-{day:02}"))
    }
}

/// Extract the two-digit hour that follows the first colon in a CLF timestamp.
fn hour_from_timestamp(ts: &str) -> Option<String> {
    let after_colon = ts.split_once(':')?.1;
    let hour: String = after_colon.chars().take(2).collect();
    if hour.len() == 2 && hour.chars().all(|c| c.is_ascii_digit()) {
        Some(hour)
    } else {
        None
    }
}

// Shared pattern fragment: host ident authuser [date] "method path proto" status bytes
const CORE: &str =
    r#"^(\S+)\s+\S+\s+\S+\s+\[([^\]]+)\]\s+"(\S+)\s+(\S+)\s+(\S+)"\s+(\d{3})\s+(\d+|-)"#;

fn common_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(&format!(r#"{CORE}\s*$"#)).expect("valid common regex"))
}

fn combined_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(&format!(r#"{CORE}\s+"([^"]*)"\s+"([^"]*)"\s*$"#)).expect("valid combined regex")
    })
}

/// Build a [`LogEntry`] from the first seven capture groups shared by both
/// formats. Returns `None` if the status/bytes fields do not fit their types.
fn entry_from_caps(caps: &regex::Captures) -> Option<LogEntry> {
    let status: u16 = caps.get(6)?.as_str().parse().ok()?;
    let bytes_str = caps.get(7)?.as_str();
    let bytes: u64 = if bytes_str == "-" {
        0
    } else {
        bytes_str.parse().ok()?
    };
    Some(LogEntry {
        host: caps.get(1)?.as_str().to_string(),
        timestamp: caps.get(2)?.as_str().to_string(),
        method: caps.get(3)?.as_str().to_string(),
        path: caps.get(4)?.as_str().to_string(),
        status,
        bytes,
    })
}

/// Parse a single line under an explicit [`LogFormat`].
///
/// With [`LogFormat::Auto`] the combined grammar is tried first (it is a strict
/// superset), then common. Returns `None` for any line that does not match.
pub fn parse_line(line: &str, format: LogFormat) -> Option<LogEntry> {
    match format {
        LogFormat::Common => common_re().captures(line).and_then(|c| entry_from_caps(&c)),
        LogFormat::Combined => combined_re()
            .captures(line)
            .and_then(|c| entry_from_caps(&c)),
        LogFormat::Auto => combined_re()
            .captures(line)
            .and_then(|c| entry_from_caps(&c))
            .or_else(|| common_re().captures(line).and_then(|c| entry_from_caps(&c))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMON: &str =
        r#"127.0.0.1 - frank [10/Oct/2000:13:55:36 -0700] "GET /apache_pb.gif HTTP/1.0" 200 2326"#;

    const COMBINED: &str = r#"8.8.8.8 - - [11/Oct/2000:07:08:09 +0000] "POST /login HTTP/1.1" 404 - "http://example.com/" "Mozilla/5.0 (X11)""#;

    #[test]
    fn parses_common_line() {
        let e = parse_line(COMMON, LogFormat::Common).expect("should parse common");
        assert_eq!(e.host, "127.0.0.1");
        assert_eq!(e.timestamp, "10/Oct/2000:13:55:36 -0700");
        assert_eq!(e.method, "GET");
        assert_eq!(e.path, "/apache_pb.gif");
        assert_eq!(e.status, 200);
        assert_eq!(e.bytes, 2326);
        assert_eq!(e.hour_bucket(), "13");
    }

    #[test]
    fn parses_combined_line() {
        let e = parse_line(COMBINED, LogFormat::Combined).expect("should parse combined");
        assert_eq!(e.host, "8.8.8.8");
        assert_eq!(e.method, "POST");
        assert_eq!(e.path, "/login");
        assert_eq!(e.status, 404);
        // `-` bytes field maps to 0.
        assert_eq!(e.bytes, 0);
        assert_eq!(e.hour_bucket(), "07");
    }

    #[test]
    fn auto_handles_both_formats() {
        assert!(parse_line(COMMON, LogFormat::Auto).is_some());
        assert!(parse_line(COMBINED, LogFormat::Auto).is_some());
    }

    #[test]
    fn malformed_line_is_unparsed() {
        let garbage = "this is not a valid access log line";
        assert!(parse_line(garbage, LogFormat::Auto).is_none());
        assert!(parse_line(garbage, LogFormat::Common).is_none());
        assert!(parse_line(garbage, LogFormat::Combined).is_none());
    }

    #[test]
    fn common_format_rejects_combined_extras_only_in_strict_mode() {
        // Combined line still parses under Auto, and its core also matches Common
        // (the trailing quoted fields are simply ignored by the common anchor?).
        // Verify Common strictly requires end-of-line after bytes: combined fails.
        assert!(parse_line(COMBINED, LogFormat::Common).is_none());
    }

    #[test]
    fn hour_bucket_unknown_for_bad_timestamp() {
        let e = LogEntry {
            host: "x".into(),
            timestamp: "not-a-date".into(),
            method: "GET".into(),
            path: "/".into(),
            status: 200,
            bytes: 1,
        };
        assert_eq!(e.hour_bucket(), "unknown");
    }

    #[test]
    fn date_bucket_normalizes_apache_month_names() {
        let entry = parse_line(COMMON, LogFormat::Common).unwrap();
        assert_eq!(entry.date_bucket().as_deref(), Some("2000-10-10"));
        let mut invalid = entry;
        invalid.timestamp = "99/Bad/2000:13:00:00 +0000".into();
        assert_eq!(invalid.date_bucket(), None);
    }
}
