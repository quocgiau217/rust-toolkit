//! loganalyzer — streaming access-log stats (scaffold).
//!
//! The real streaming parser lands in Task 5; for now the arg surface compiles
//! and `--help` works.

use std::path::PathBuf;

use clap::Parser;

/// Single-pass streaming parser for web access logs with top-N stats.
#[derive(Parser, Debug)]
#[command(name = "loganalyzer", version, about)]
struct Args {
    /// Log files to analyze. Reads stdin when none are given.
    files: Vec<PathBuf>,

    /// Number of entries to show in top-N listings.
    #[arg(long = "top", default_value_t = 10)]
    top: usize,

    /// Emit JSON instead of a table.
    #[arg(long = "json")]
    json: bool,
}

fn main() -> common::Result<()> {
    let _args = Args::parse();
    eprintln!("not yet implemented");
    Ok(())
}
