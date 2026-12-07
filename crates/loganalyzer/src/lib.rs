//! loganalyzer library — single-pass streaming stats for web access logs.
//!
//! An [`Analyzer`] is fed one or more `BufRead` sources line by line, never
//! loading a whole input into memory, and keeps only bounded aggregate
//! counters. [`Analyzer::report`] builds a serializable [`Report`];
//! [`render_text`] formats it as the aligned text report the CLI prints.

pub mod parser;
pub mod topk;

use std::collections::HashMap;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use parser::{parse_line, LogFormat};
use topk::BoundedCounter;

/// Bounded aggregate counters accumulated across all input lines.
#[derive(Default)]
struct Stats {
    total_lines: u64,
    parsed: u64,
    unparsed: u64,
    status_class: [u64; 6],  // index 0 unused; 1..=5 for 1xx..5xx
    other_status_class: u64, // status codes outside 100..=599
    by_ip: BoundedCounter<String>,
    by_path: BoundedCounter<String>,
    by_status: HashMap<u16, u64>,
    total_bytes: u64,
    per_hour: HashMap<String, u64>,
}

impl Stats {
    fn record(&mut self, line: &str, format: LogFormat) {
        self.total_lines += 1;
        match parse_line(line, format) {
            Some(entry) => {
                self.parsed += 1;
                let class = (entry.status / 100) as usize;
                if (1..=5).contains(&class) {
                    self.status_class[class] += 1;
                } else {
                    self.other_status_class += 1;
                }
                let hour = entry.hour_bucket();
                self.by_ip.add(entry.host);
                self.by_path.add(entry.path);
                *self.by_status.entry(entry.status).or_insert(0) += 1;
                self.total_bytes += entry.bytes;
                *self.per_hour.entry(hour).or_insert(0) += 1;
            }
            None => self.unparsed += 1,
        }
    }

    fn average_bytes(&self) -> f64 {
        if self.parsed == 0 {
            0.0
        } else {
            self.total_bytes as f64 / self.parsed as f64
        }
    }
}

/// A `(key, count)` pair in a top-N listing.
#[derive(Debug, Clone, Serialize)]
pub struct Ranked<K: Serialize> {
    pub key: K,
    pub count: u64,
}

/// An hour bucket and its request count.
#[derive(Debug, Clone, Serialize)]
pub struct HourCount {
    pub hour: String,
    pub count: u64,
}

/// Full machine-readable report (also the shape the text report prints).
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub total_lines: u64,
    pub parsed: u64,
    pub unparsed: u64,
    pub status_classes: HashMap<String, u64>,
    pub total_bytes: u64,
    pub average_bytes: f64,
    pub top_ips: Vec<Ranked<String>>,
    /// How much a `top_ips` count may exceed the true count (0 = exact).
    /// Non-zero only when the log had more distinct IPs than the key limit.
    pub top_ips_max_error: u64,
    pub top_paths: Vec<Ranked<String>>,
    /// Same as `top_ips_max_error`, for `top_paths`.
    pub top_paths_max_error: u64,
    pub top_status: Vec<Ranked<u16>>,
    pub requests_per_hour: Vec<HourCount>,
}

/// Return the top-`n` entries, sorted by count descending then by key
/// ascending for deterministic output.
fn top_n<'a, K: Clone + Ord + Serialize + 'a>(
    entries: impl Iterator<Item = (&'a K, &'a u64)>,
    n: usize,
) -> Vec<Ranked<K>> {
    let mut items: Vec<(K, u64)> = entries.map(|(k, v)| (k.clone(), *v)).collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items
        .into_iter()
        .take(n)
        .map(|(key, count)| Ranked { key, count })
        .collect()
}

/// Build hourly buckets sorted by hour label, with `unknown` last.
fn per_hour_sorted(map: &HashMap<String, u64>) -> Vec<HourCount> {
    let mut items: Vec<HourCount> = map
        .iter()
        .map(|(hour, count)| HourCount {
            hour: hour.clone(),
            count: *count,
        })
        .collect();
    items.sort_by(|a, b| match (a.hour == "unknown", b.hour == "unknown") {
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        _ => a.hour.cmp(&b.hour),
    });
    items
}

/// Streaming log analyzer: feed it sources, then ask for a [`Report`].
pub struct Analyzer {
    format: LogFormat,
    stats: Stats,
}

impl Analyzer {
    /// New analyzer parsing lines in `format`, with the default per-counter
    /// key limit ([`topk::DEFAULT_KEY_LIMIT`]).
    pub fn new(format: LogFormat) -> Self {
        Self::with_key_limit(format, topk::DEFAULT_KEY_LIMIT)
    }

    /// New analyzer whose IP and path counters each keep exact counts for up
    /// to `key_limit` distinct keys and never hold more than `2 × key_limit`
    /// (see [`topk::BoundedCounter`]). Memory is then bounded regardless of
    /// the log's size or cardinality.
    pub fn with_key_limit(format: LogFormat, key_limit: usize) -> Self {
        Self {
            format,
            stats: Stats {
                by_ip: BoundedCounter::new(key_limit),
                by_path: BoundedCounter::new(key_limit),
                ..Stats::default()
            },
        }
    }

    /// Stream a single `BufRead` source into the counters.
    ///
    /// Reads raw bytes per line and decodes leniently: real-world logs often carry
    /// non-UTF-8 bytes (e.g. in user-agents), and one bad byte must not abort the
    /// analysis of a large file. Such a line is still parsed with replacement chars.
    pub fn feed<R: BufRead>(&mut self, mut reader: R) -> std::io::Result<()> {
        self.feed_inner(&mut reader, &|| false)
    }

    /// Feed a source while checking a cooperative cancellation flag per line.
    pub fn feed_cancellable<R: BufRead>(
        &mut self,
        mut reader: R,
        cancelled: &AtomicBool,
    ) -> std::io::Result<()> {
        self.feed_inner(&mut reader, &|| cancelled.load(Ordering::Relaxed))
    }

    fn feed_inner<R: BufRead>(
        &mut self,
        reader: &mut R,
        cancelled: &dyn Fn() -> bool,
    ) -> std::io::Result<()> {
        let mut buf: Vec<u8> = Vec::new();
        loop {
            if cancelled() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "operation cancelled",
                ));
            }
            buf.clear();
            if reader.read_until(b'\n', &mut buf)? == 0 {
                break;
            }
            let mut slice = &buf[..];
            if slice.last() == Some(&b'\n') {
                slice = &slice[..slice.len() - 1];
            }
            if slice.last() == Some(&b'\r') {
                slice = &slice[..slice.len() - 1];
            }
            self.stats
                .record(&String::from_utf8_lossy(slice), self.format);
        }
        Ok(())
    }

    /// Build the report with `top` entries in each top-N listing.
    pub fn report(&self, top: usize) -> Report {
        let stats = &self.stats;
        let mut status_classes = HashMap::new();
        for (class, count) in stats.status_class.iter().enumerate().skip(1) {
            status_classes.insert(format!("{class}xx"), *count);
        }
        if stats.other_status_class > 0 {
            status_classes.insert("other".to_string(), stats.other_status_class);
        }
        Report {
            total_lines: stats.total_lines,
            parsed: stats.parsed,
            unparsed: stats.unparsed,
            status_classes,
            total_bytes: stats.total_bytes,
            average_bytes: stats.average_bytes(),
            top_ips: top_n(stats.by_ip.iter(), top),
            top_ips_max_error: stats.by_ip.max_error(),
            top_paths: top_n(stats.by_path.iter(), top),
            top_paths_max_error: stats.by_path.max_error(),
            top_status: top_n(stats.by_status.iter(), top),
            requests_per_hour: per_hour_sorted(&stats.per_hour),
        }
    }
}

/// Render the aligned, human-readable text report.
pub fn render_text(report: &Report) -> String {
    let mut out = String::new();
    out.push_str("Log Analysis Report\n");
    out.push_str("===================\n\n");

    out.push_str("Lines\n");
    out.push_str(&format!("  total    : {}\n", report.total_lines));
    out.push_str(&format!("  parsed   : {}\n", report.parsed));
    out.push_str(&format!("  unparsed : {}\n\n", report.unparsed));

    out.push_str("Status classes\n");
    for class in ["1xx", "2xx", "3xx", "4xx", "5xx", "other"] {
        if let Some(count) = report.status_classes.get(class) {
            if *count > 0 || class != "other" {
                out.push_str(&format!("  {class} : {count}\n"));
            }
        }
    }
    out.push('\n');

    out.push_str("Bytes\n");
    out.push_str(&format!(
        "  total   : {}\n",
        common::human_bytes(report.total_bytes)
    ));
    out.push_str(&format!(
        "  average : {} / request\n\n",
        common::human_bytes(report.average_bytes.round() as u64)
    ));

    render_ranked(
        &mut out,
        "Top IPs",
        &report.top_ips,
        report.top_ips_max_error,
    );
    render_ranked(
        &mut out,
        "Top paths",
        &report.top_paths,
        report.top_paths_max_error,
    );
    render_ranked(&mut out, "Top status codes", &report.top_status, 0);

    out.push_str("Requests per hour\n");
    let hour_width = report
        .requests_per_hour
        .iter()
        .map(|h| h.hour.len())
        .max()
        .unwrap_or(2);
    for bucket in &report.requests_per_hour {
        out.push_str(&format!(
            "  {:<width$} : {}\n",
            bucket.hour,
            bucket.count,
            width = hour_width
        ));
    }
    out.push('\n');

    out
}

/// Render a top-N table with right-aligned counts and the key alongside.
/// A non-zero `max_error` marks the counts as approximate.
fn render_ranked<K: Serialize + std::fmt::Display>(
    out: &mut String,
    title: &str,
    rows: &[Ranked<K>],
    max_error: u64,
) {
    out.push_str(title);
    if max_error > 0 {
        out.push_str(&format!(
            " (approximate: too many distinct keys; each count may be up to {max_error} too high)"
        ));
    }
    out.push('\n');
    if rows.is_empty() {
        out.push_str("  (none)\n\n");
        return;
    }
    let count_width = rows
        .iter()
        .map(|r| r.count.to_string().len())
        .max()
        .unwrap_or(1);
    for row in rows {
        out.push_str(&format!(
            "  {:>width$}  {}\n",
            row.count,
            row.key,
            width = count_width
        ));
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_utf8_line_does_not_abort_stream() {
        let mut data: Vec<u8> = Vec::new();
        data.extend_from_slice(
            b"1.1.1.1 - - [10/Oct/2000:13:55:36 -0700] \"GET /a HTTP/1.0\" 200 10 \"-\" \"bad\xff\xfeagent\"\r\n",
        );
        data.extend_from_slice(
            b"2.2.2.2 - - [10/Oct/2000:14:00:00 -0700] \"GET /b HTTP/1.0\" 404 5\n",
        );
        let mut analyzer = Analyzer::new(LogFormat::Auto);
        analyzer
            .feed(&data[..])
            .expect("must not error on bad UTF-8");
        assert_eq!(analyzer.stats.total_lines, 2);
        assert_eq!(analyzer.stats.parsed, 2);
        assert_eq!(analyzer.stats.status_class[4], 1);
    }

    #[test]
    fn many_distinct_paths_stay_bounded_and_flagged() {
        let mut log = String::new();
        for i in 0..5_000 {
            // One hot path every other line, the rest unique.
            let path = if i % 2 == 0 {
                "/hot".to_string()
            } else {
                format!("/p{i}")
            };
            log.push_str(&format!(
                "1.1.1.1 - - [10/Oct/2000:13:55:36 -0700] \"GET {path} HTTP/1.0\" 200 1\n"
            ));
        }
        let mut analyzer = Analyzer::with_key_limit(LogFormat::Auto, 100);
        analyzer.feed(log.as_bytes()).unwrap();
        assert!(analyzer.stats.by_path.len() < 200);

        let report = analyzer.report(3);
        assert_eq!(report.top_paths[0].key, "/hot");
        let err = report.top_paths_max_error;
        assert!(err > 0);
        assert!(report.top_paths[0].count >= 2_500 && report.top_paths[0].count <= 2_500 + err);
        // A single IP never exceeds the limit: exact.
        assert_eq!(report.top_ips_max_error, 0);
        assert_eq!(report.top_ips[0].count, 5_000);
        assert!(render_text(&report).contains("Top paths (approximate"));
        assert!(!render_text(&report).contains("Top IPs (approximate"));
    }
}
