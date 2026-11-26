//! minigrep — recursive regex text search (scaffold).
//!
//! Real search logic lands in Task 2; for now the arg surface compiles and
//! `--help` works.

use clap::Parser;

/// Recursive regex search across files with colored match highlighting.
#[derive(Parser, Debug)]
#[command(name = "minigrep", version, about)]
struct Args {
    /// Regex pattern to search for.
    pattern: String,

    /// Paths to search (files or directories). Defaults to the current dir.
    #[arg(default_value = ".")]
    paths: Vec<std::path::PathBuf>,

    /// Case-insensitive matching.
    #[arg(short = 'i', long = "ignore-case")]
    ignore_case: bool,

    /// Show line numbers.
    #[arg(short = 'n', long = "line-number")]
    line_number: bool,

    /// Disable colored output.
    #[arg(long = "no-color")]
    no_color: bool,

    /// Print only a count of matching lines per file.
    #[arg(short = 'c', long = "count")]
    count: bool,

    /// Print only the names of files with matches.
    #[arg(short = 'l', long = "files-with-matches")]
    files_with_matches: bool,

    /// Select non-matching lines.
    #[arg(short = 'v', long = "invert-match")]
    invert_match: bool,

    /// Include hidden files and directories.
    #[arg(long = "hidden")]
    hidden: bool,
}

fn main() -> common::Result<()> {
    let _args = Args::parse();
    eprintln!("not yet implemented");
    Ok(())
}
