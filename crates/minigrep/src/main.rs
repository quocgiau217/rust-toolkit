//! minigrep — recursive regex text search across files.
//!
//! Walks the given paths with `common::discover_files`, skips binary files
//! (NUL-byte sniff of the first chunk), and scans each file line-by-line with
//! a `BufReader` (never loading the whole file at once). Matching lines are
//! printed as `path:line:line-text` with the path/line-number columns and the
//! matched span highlighted via `owo-colors`. Color is disabled with
//! `--no-color` or when stdout is not a terminal.
//!
//! Exit codes follow grep convention: `0` if any line was selected, `1` if
//! none, and `2` on a usage error (e.g. invalid regex) or an I/O error.

use std::fs::File;
use std::io::{self, BufRead, BufReader, IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::Parser;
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
    let re = regex::RegexBuilder::new(&args.pattern)
        .case_insensitive(args.ignore_case)
        .build()
        .map_err(|e| anyhow::anyhow!("invalid pattern `{}`: {e}", args.pattern))?;

    let colorize = !args.no_color && io::stdout().is_terminal();
    let show_line_number = !args.no_line_number; // default on; `-N` hides.

    // Always traverse recursively; `--hidden` controls dotfile inclusion.
    let files = common::discover_files(&args.paths, true, args.hidden);

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    let mut any_match = false;
    let mut had_error = false;

    for file in &files {
        match search_file(file, &re, args, show_line_number, colorize, &mut out) {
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
fn search_file(
    path: &Path,
    re: &Regex,
    args: &Args,
    show_line_number: bool,
    colorize: bool,
    out: &mut impl Write,
) -> io::Result<bool> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(8192, file);

    // Sniff the first buffered chunk for a NUL byte without consuming it.
    if reader.fill_buf()?.contains(&0) {
        return Ok(false);
    }

    let path_str = path.display().to_string();
    let mut count: u64 = 0;
    let mut buf: Vec<u8> = Vec::new();
    let mut line_no: usize = 0;

    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        line_no += 1;

        // Trim the trailing newline (and a CR for CRLF files).
        let mut slice = &buf[..];
        if slice.last() == Some(&b'\n') {
            slice = &slice[..slice.len() - 1];
        }
        if slice.last() == Some(&b'\r') {
            slice = &slice[..slice.len() - 1];
        }
        let line = String::from_utf8_lossy(slice);

        let spans = find_spans(re, &line);
        let matched = !spans.is_empty();
        let selected = if args.invert_match { !matched } else { matched };
        if !selected {
            continue;
        }
        count += 1;

        // Count / files-with-matches modes suppress per-line output.
        if args.count || args.files_with_matches {
            continue;
        }

        // Inverted lines are printed plain (nothing to highlight).
        let highlight = if args.invert_match {
            &[][..]
        } else {
            &spans[..]
        };
        let rendered = format_match_line(
            &path_str,
            line_no,
            &line,
            highlight,
            show_line_number,
            colorize,
        );
        writeln!(out, "{rendered}")?;
    }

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

/// Byte-offset spans of every non-overlapping match in `line`.
fn find_spans(re: &Regex, line: &str) -> Vec<(usize, usize)> {
    re.find_iter(line).map(|m| (m.start(), m.end())).collect()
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

    fn re(p: &str) -> Regex {
        Regex::new(p).unwrap()
    }

    #[test]
    fn finds_single_span() {
        let spans = find_spans(&re("fox"), "the quick fox");
        assert_eq!(spans, vec![(10, 13)]);
    }

    #[test]
    fn finds_multiple_spans() {
        let spans = find_spans(&re("o"), "foo bar oo");
        assert_eq!(spans, vec![(1, 2), (2, 3), (8, 9), (9, 10)]);
    }

    #[test]
    fn no_match_yields_empty() {
        assert!(find_spans(&re("zzz"), "the quick fox").is_empty());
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

    #[test]
    fn case_insensitive_builder_matches() {
        let re = regex::RegexBuilder::new("fox")
            .case_insensitive(true)
            .build()
            .unwrap();
        assert_eq!(find_spans(&re, "The FOX ran"), vec![(4, 7)]);
    }
}
