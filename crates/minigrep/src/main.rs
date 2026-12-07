//! minigrep — recursive regex text search across files (thin CLI over the
//! `minigrep` library).
//!
//! Walks the given paths with `common::discover_files`, then streams each file
//! through [`minigrep::search_file`] (binary skip, line-by-line, never loading
//! the whole file at once). Matching lines are
//! printed as `path:line:line-text` with the path/line-number columns and the
//! matched span highlighted via `owo-colors`. Color is disabled with
//! `--no-color` or when stdout is not a terminal.
//!
//! Exit codes follow grep convention: `0` if any line was selected, `1` if
//! none, and `2` on a usage error (e.g. invalid regex) or an I/O error.

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::Parser;
use minigrep::{build_regex, search_file};
use owo_colors::OwoColorize;
use regex::Regex;

/// Recursive regex search across files with colored match highlighting.
#[derive(Parser, Debug)]
#[command(name = "minigrep", version, about)]
struct Args {
    /// Regex pattern to search for.
    pattern: String,

    /// Paths to search (files or directories). Defaults to the current dir.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,

    /// Case-insensitive matching.
    #[arg(short = 'i', long = "ignore-case")]
    ignore_case: bool,

    /// Hide line numbers (they are shown by default).
    #[arg(short = 'N', long = "no-line-number")]
    no_line_number: bool,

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

    /// Include files matching this glob (repeatable, e.g. `--glob "**/*.rs"`).
    #[arg(long = "glob")]
    globs: Vec<String>,

    /// Exclude files matching this glob (repeatable, e.g. `--exclude "target/**"`).
    #[arg(long = "exclude")]
    excludes: Vec<String>,
}

fn main() {
    let args = Args::parse();
    match run(&args) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            // Usage error (e.g. invalid regex): print a clean message, exit 2.
            eprintln!("minigrep: {e}");
            std::process::exit(2);
        }
    }
}

/// Drive the search and return the process exit code.
fn run(args: &Args) -> common::Result<i32> {
    // Build the regex, honoring case-insensitivity. An invalid pattern is a
    // usage error surfaced through `anyhow` in `main`.
    let re = build_regex(&args.pattern, args.ignore_case)?;

    let colorize = !args.no_color && io::stdout().is_terminal();
    let show_line_number = !args.no_line_number; // default on; `-N` hides.

    // Always traverse recursively; `--hidden` controls dotfile inclusion.
    let files = common::discover_files(&args.paths, true, args.hidden);

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    let mut any_match = false;
    let mut had_error = false;

    for file in &files {
        match minigrep::matches_file_filters(file, &args.globs, &args.excludes) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => return Err(e),
        }
        match print_file(file, &re, args, show_line_number, colorize, &mut out) {
            Ok(found) => any_match |= found,
            Err(e) => {
                eprintln!("minigrep: {}: {e}", file.display());
                had_error = true;
            }
        }
    }

    out.flush().ok();

    if had_error {
        return Ok(2);
    }
    Ok(if any_match { 0 } else { 1 })
}

/// Search a single file, writing output per the selected mode.
///
/// Returns whether at least one line was selected. Binary files (a NUL byte in
/// the first ~8 KiB) are skipped and report `false`.
fn print_file(
    path: &Path,
    re: &Regex,
    args: &Args,
    show_line_number: bool,
    colorize: bool,
    out: &mut impl Write,
) -> io::Result<bool> {
    let path_str = path.display().to_string();
    // Count / files-with-matches modes suppress per-line output.
    let per_line = !(args.count || args.files_with_matches);
    let mut write_err: Option<io::Error> = None;

    let result = search_file(path, re, args.invert_match, |line_no, line, spans| {
        if !per_line || write_err.is_some() {
            return;
        }
        let rendered =
            format_match_line(&path_str, line_no, line, spans, show_line_number, colorize);
        if let Err(e) = writeln!(out, "{rendered}") {
            write_err = Some(e);
        }
    })?;
    if let Some(e) = write_err {
        return Err(e);
    }

    let Some(count) = result else {
        return Ok(false); // binary file skipped
    };
    let found = count > 0;

    if args.files_with_matches {
        if found {
            writeln!(out, "{path_str}")?;
        }
    } else if args.count {
        writeln!(out, "{path_str}:{count}")?;
    }

    Ok(found)
}

/// Format one output line as `path:line:text`, optionally colored.
///
/// When `colorize` is true the path is magenta, the line number green, and each
/// highlighted span red+bold. `spans` are byte offsets into `line` (on char
/// boundaries, as produced by the regex engine) and may be empty.
fn format_match_line(
    path: &str,
    line_no: usize,
    line: &str,
    spans: &[(usize, usize)],
    show_line_number: bool,
    colorize: bool,
) -> String {
    let mut s = String::new();

    if colorize {
        s.push_str(&path.magenta().to_string());
    } else {
        s.push_str(path);
    }
    s.push(':');

    if show_line_number {
        if colorize {
            s.push_str(&line_no.green().to_string());
        } else {
            s.push_str(&line_no.to_string());
        }
        s.push(':');
    }

    if spans.is_empty() || !colorize {
        s.push_str(line);
    } else {
        let mut last = 0usize;
        for &(start, end) in spans {
            s.push_str(&line[last..start]);
            let seg: &str = &line[start..end];
            s.push_str(&seg.red().bold().to_string());
            last = end;
        }
        s.push_str(&line[last..]);
    }

    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use minigrep::find_spans;

    fn re(p: &str) -> Regex {
        Regex::new(p).unwrap()
    }

    #[test]
    fn format_with_line_number_plain() {
        let line = "the quick fox";
        let spans = find_spans(&re("fox"), line);
        let s = format_match_line("a.txt", 3, line, &spans, true, false);
        assert_eq!(s, "a.txt:3:the quick fox");
    }

    #[test]
    fn format_without_line_number_plain() {
        let line = "the quick fox";
        let spans = find_spans(&re("fox"), line);
        let s = format_match_line("a.txt", 3, line, &spans, false, false);
        assert_eq!(s, "a.txt:the quick fox");
    }

    #[test]
    fn format_colorized_highlights_span() {
        let line = "the quick fox";
        let spans = find_spans(&re("fox"), line);
        let s = format_match_line("a.txt", 3, line, &spans, true, true);
        // The matched substring is wrapped in an ANSI escape sequence while the
        // rest of the line text survives intact.
        assert!(s.contains("\x1b["), "expected ANSI color codes: {s:?}");
        assert!(s.contains("the quick "));
        assert!(s.contains("fox"));
    }
}
