//! loganalyzer — single-pass streaming stats for web access logs (thin CLI
//! over the `loganalyzer` library).
//!
//! Reads one or more log files (or stdin) line by line via a [`BufReader`],
//! never loading a whole file into memory, and keeps only bounded aggregate
//! counters (IP/path counters are capped, see `loganalyzer::topk`). Emits an
//! aligned text report by default, or a JSON object with `--json`.

use std::fs::File;
use std::io::{self, BufReader};
use std::path::PathBuf;

use clap::{Parser, ValueEnum};

use loganalyzer::parser::LogFormat;
use loganalyzer::{render_text, Analyzer};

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

    /// Distinct IPs/paths counted exactly before switching to bounded,
    /// approximate counting (memory stays bounded either way).
    #[arg(long = "max-keys", default_value_t = loganalyzer::topk::DEFAULT_KEY_LIMIT,
          value_parser = clap::value_parser!(usize))]
    max_keys: usize,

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

fn main() -> common::Result<()> {
    let args = Args::parse();
    let format: LogFormat = args.format.into();

    let mut analyzer = Analyzer::with_key_limit(format, args.max_keys);

    if args.files.is_empty() {
        let stdin = io::stdin();
        analyzer.feed(stdin.lock())?;
    } else {
        for path in &args.files {
            let file = File::open(path)
                .map_err(|e| anyhow::anyhow!("failed to open {}: {e}", path.display()))?;
            analyzer.feed(BufReader::new(file))?;
        }
    }

    let report = analyzer.report(args.top);

    if args.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", render_text(&report));
    }

    Ok(())
}
