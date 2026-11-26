//! loganalyzer — single-pass streaming stats for web access logs.
//!
//! Reads one or more log files (or stdin) line by line via a [`BufReader`],
//! never loading a whole file into memory, and keeps only bounded aggregate
//! counters. Emits an aligned text report by default, or a JSON object with
//! `--json`.

mod parser;

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use serde::Serialize;

use parser::{parse_line, LogFormat};

/// Single-pass streaming parser for web access logs with top-N stats.
#[derive(Parser, Debug)]
#[command(name = "loganalyzer", version, about)]
struct Args {
    /// Log files to analyze. Reads stdin when none are given.
    files: Vec<PathBuf>,

    /// Number of entries to show in top-N listings.
    #[arg(long = "top", default_value_t = 10)]
    top: usize,

    /// Log format to parse. `auto` tries combined then common.
    #[arg(long = "format", value_enum, default_value_t = FormatArg::Auto)]
    format: FormatArg,

    /// Emit JSON instead of a table.
    #[arg(long = "json")]
    json: bool,
}

/// CLI mirror of [`LogFormat`].
#[derive(Debug, Clone, Copy, ValueEnum)]
enum FormatArg {
    Auto,
    Common,
    Combined,
}

impl From<FormatArg> for LogFormat {
    fn from(f: FormatArg) -> Self {
        match f {
            FormatArg::Auto => LogFormat::Auto,
            FormatArg::Common => LogFormat::Common,
            FormatArg::Combined => LogFormat::Combined,
        }
    }
}

/// Bounded aggregate counters accumulated across all input lines.
#[derive(Default)]
struct Stats {
    total_lines: u64,
    parsed: u64,
    unparsed: u64,
    status_class: [u64; 6],  // index 0 unused; 1..=5 for 1xx..5xx
    other_status_class: u64, // status codes outside 100..=599
    by_ip: HashMap<String, u64>,
    by_path: HashMap<String, u64>,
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
                *self.by_ip.entry(entry.host).or_insert(0) += 1;
                *self.by_path.entry(entry.path).or_insert(0) += 1;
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
#[derive(Serialize)]
struct Ranked<K: Serialize> {
    key: K,
    count: u64,
}

/// An hour bucket and its request count.
#[derive(Serialize)]
struct HourCount {
    hour: String,
    count: u64,
}

/// Full machine-readable report (also the shape the text report prints).
#[derive(Serialize)]
struct Report {
    total_lines: u64,
    parsed: u64,
    unparsed: u64,
    status_classes: HashMap<String, u64>,
    total_bytes: u64,
    average_bytes: f64,
    top_ips: Vec<Ranked<String>>,
    top_paths: Vec<Ranked<String>>,
    top_status: Vec<Ranked<u16>>,
    requests_per_hour: Vec<HourCount>,
}

/// Return the top-`n` entries of `map`, sorted by count descending then by key
/// ascending for deterministic output.
fn top_n<K: Clone + Ord + Serialize>(map: &HashMap<K, u64>, n: usize) -> Vec<Ranked<K>> {
    let mut items: Vec<(K, u64)> = map.iter().map(|(k, v)| (k.clone(), *v)).collect();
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

fn build_report(stats: &Stats, top: usize) -> Report {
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
        top_ips: top_n(&stats.by_ip, top),
        top_paths: top_n(&stats.by_path, top),
        top_status: top_n(&stats.by_status, top),
        requests_per_hour: per_hour_sorted(&stats.per_hour),
    }
}

/// Stream a single `BufRead` source into `stats`.
///
/// Reads raw bytes per line and decodes leniently: real-world logs often carry
/// non-UTF-8 bytes (e.g. in user-agents), and one bad byte must not abort the
/// analysis of a large file. Such a line is still parsed with replacement chars.
fn consume<R: BufRead>(mut reader: R, stats: &mut Stats, format: LogFormat) -> common::Result<()> {
    let mut buf: Vec<u8> = Vec::new();
    loop {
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
        stats.record(&String::from_utf8_lossy(slice), format);
    }
    Ok(())
}

fn render_text(report: &Report) -> String {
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

    render_ranked(&mut out, "Top IPs", &report.top_ips);
    render_ranked(&mut out, "Top paths", &report.top_paths);
    render_ranked(&mut out, "Top status codes", &report.top_status);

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
fn render_ranked<K: Serialize + std::fmt::Display>(
    out: &mut String,
    title: &str,
    rows: &[Ranked<K>],
) {
    out.push_str(title);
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

fn main() -> common::Result<()> {
    let args = Args::parse();
    let format: LogFormat = args.format.into();

    let mut stats = Stats::default();

    if args.files.is_empty() {
        let stdin = io::stdin();
        consume(stdin.lock(), &mut stats, format)?;
    } else {
        for path in &args.files {
            let file = File::open(path)
                .map_err(|e| anyhow::anyhow!("failed to open {}: {e}", path.display()))?;
            consume(BufReader::new(file), &mut stats, format)?;
        }
    }

    let report = build_report(&stats, args.top);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", render_text(&report));
    }

    Ok(())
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
        let mut stats = Stats::default();
        consume(&data[..], &mut stats, LogFormat::Auto).expect("must not error on bad UTF-8");
        assert_eq!(stats.total_lines, 2);
        assert_eq!(stats.parsed, 2);
        assert_eq!(stats.status_class[4], 1);
    }
}
