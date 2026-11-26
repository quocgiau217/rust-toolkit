//! minigrep library — recursive regex text search across files.
//!
//! Files are scanned line-by-line with a `BufReader` (never loaded whole),
//! binary files (a NUL byte in the first ~8 KiB) are skipped, and each line is
//! decoded leniently (lossy UTF-8) with its trailing `\n` / `\r\n` trimmed.
//! The CLI in `main.rs` streams output via [`search_file`]; [`search`] collects
//! a bounded result set for programmatic callers (e.g. the web dashboard).

use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

use regex::Regex;

/// Build the search regex, honoring case-insensitivity.
///
/// An invalid pattern yields an error mentioning the pattern.
pub fn build_regex(pattern: &str, ignore_case: bool) -> anyhow::Result<Regex> {
    regex::RegexBuilder::new(pattern)
        .case_insensitive(ignore_case)
        .build()
        .map_err(|e| anyhow::anyhow!("invalid pattern `{pattern}`: {e}"))
}

/// Byte-offset spans of every non-overlapping match in `line`.
pub fn find_spans(re: &Regex, line: &str) -> Vec<(usize, usize)> {
    re.find_iter(line).map(|m| (m.start(), m.end())).collect()
}

/// Stream one file; calls `on_line(line_no, text, spans)` for each SELECTED line
/// (matching, or non-matching when `invert`). `spans` are empty for inverted lines.
///
/// Returns `Ok(None)` for a skipped binary file, else `Ok(Some(selected_count))`.
pub fn search_file(
    path: &Path,
    re: &Regex,
    invert: bool,
    mut on_line: impl FnMut(usize, &str, &[(usize, usize)]),
) -> io::Result<Option<u64>> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(8192, file);

    // Sniff the first buffered chunk for a NUL byte without consuming it.
    if reader.fill_buf()?.contains(&0) {
        return Ok(None);
    }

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
        let selected = if invert { !matched } else { matched };
        if !selected {
            continue;
        }
        count += 1;

        // Inverted lines carry no spans (nothing to highlight).
        let highlight = if invert { &[][..] } else { &spans[..] };
        on_line(line_no, &line, highlight);
    }

    Ok(Some(count))
}

/// Options for [`search`].
#[derive(Debug, Clone)]
pub struct SearchOptions {
    pub ignore_case: bool,
    pub invert: bool,
    pub include_hidden: bool,
    pub max_matches: usize,
}

/// One selected line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineMatch {
    pub path: PathBuf,
    pub line_no: usize,
    pub text: String,
    pub spans: Vec<(usize, usize)>,
}

/// Aggregate result of [`search`].
#[derive(Debug, Clone, Default)]
pub struct SearchSummary {
    pub matches: Vec<LineMatch>,
    pub files_scanned: usize,
    pub files_matched: usize,
    pub total_matches: u64,
    pub truncated: bool,
    pub errors: Vec<String>,
}

/// Collects up to max_matches lines but keeps counting total_matches past the cap.
///
/// Walks `paths` recursively via `common::discover_files`. `files_scanned`
/// counts non-binary files read; per-file I/O errors are recorded in `errors`
/// as `"<path>: <error>"` instead of aborting the search.
pub fn search(paths: &[PathBuf], re: &Regex, opts: &SearchOptions) -> SearchSummary {
    let files = common::discover_files(paths, true, opts.include_hidden);
    let mut summary = SearchSummary::default();

    for file in &files {
        let matches = &mut summary.matches;
        let truncated = &mut summary.truncated;
        let result = search_file(file, re, opts.invert, |line_no, text, spans| {
            if matches.len() < opts.max_matches {
                matches.push(LineMatch {
                    path: file.clone(),
                    line_no,
                    text: text.to_string(),
                    spans: spans.to_vec(),
                });
            } else {
                *truncated = true;
            }
        });
        match result {
            Ok(None) => {}
            Ok(Some(count)) => {
                summary.files_scanned += 1;
                if count > 0 {
                    summary.files_matched += 1;
                }
                summary.total_matches += count;
            }
            Err(e) => summary.errors.push(format!("{}: {e}", file.display())),
        }
    }

    summary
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
    fn case_insensitive_builder_matches() {
        let re = build_regex("fox", true).unwrap();
        assert_eq!(find_spans(&re, "The FOX ran"), vec![(4, 7)]);
    }

    #[test]
    fn search_truncates_but_keeps_counting() {
        let dir = std::env::temp_dir().join(format!(
            "minigrep-search-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "hit one\nmiss\nhit two\r\nhit three\n").unwrap();
        std::fs::write(dir.join("b.txt"), "nothing\nhit four\nhit five").unwrap();
        std::fs::write(dir.join("c.txt"), "no matches here\n").unwrap();
        std::fs::write(dir.join("d.bin"), b"hit\0binary").unwrap();

        let opts = SearchOptions {
            ignore_case: false,
            invert: false,
            include_hidden: false,
            max_matches: 2,
        };
        let summary = search(std::slice::from_ref(&dir), &re("hit"), &opts);
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(summary.matches.len(), 2);
        assert_eq!(summary.total_matches, 5);
        assert!(summary.truncated);
        assert_eq!(summary.files_scanned, 3);
        assert_eq!(summary.files_matched, 2);
        assert!(summary.errors.is_empty());
    }
}
