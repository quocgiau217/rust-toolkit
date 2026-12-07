//! minigrep library — recursive regex text search across files.
//!
//! Files are scanned line-by-line with a `BufReader` (never loaded whole),
//! binary files (a NUL byte in the first ~8 KiB) are skipped, and each line is
//! decoded leniently (lossy UTF-8) with its trailing `\n` / `\r\n` trimmed.
//! The CLI in `main.rs` streams output via [`search_file`]; [`search`] collects
//! a bounded result set for programmatic callers (e.g. the web dashboard).

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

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
    /// Optional glob patterns that files must match (e.g. `**/*.rs`).
    pub include_globs: Vec<String>,
    /// Optional glob patterns for files to skip (e.g. `target/**`).
    pub exclude_globs: Vec<String>,
    pub context_before: usize,
    pub context_after: usize,
}

/// A non-matching line included around a selected search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextLine {
    pub line_no: usize,
    pub text: String,
}

/// Whether a path passes the include/exclude glob filters. Patterns without a
/// slash are matched against the basename; patterns with a slash use the path.
pub fn matches_file_filters(
    path: &Path,
    include: &[String],
    exclude: &[String],
) -> anyhow::Result<bool> {
    let path_text = path.to_string_lossy().replace('\\', "/");
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let matches = |pattern: &str| -> anyhow::Result<bool> {
        let mut regex = String::from("^");
        let mut chars = pattern.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '*' if chars.peek() == Some(&'*') => {
                    chars.next();
                    if chars.peek() == Some(&'/') {
                        chars.next();
                        regex.push_str("(?:.*/)?");
                    } else {
                        regex.push_str(".*");
                    }
                }
                '*' => regex.push_str("[^/]*"),
                '?' => regex.push_str("[^/]"),
                other => regex.push_str(&regex::escape(&other.to_string())),
            }
        }
        regex.push('$');
        let regex = Regex::new(&regex)?;
        if !pattern.contains('/') {
            return Ok(regex.is_match(&name));
        }
        // A caller may search an absolute root (common for the web API), while
        // globs are still written relative to that root. Match a path suffix
        // at a component boundary as well as the full supplied path.
        Ok(regex.is_match(&path_text)
            || path_text
                .match_indices('/')
                .any(|(index, _)| regex.is_match(&path_text[index + 1..])))
    };
    for pattern in include {
        if !matches(pattern)? {
            return Ok(false);
        }
    }
    for pattern in exclude {
        if matches(pattern)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One selected line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineMatch {
    pub path: PathBuf,
    pub line_no: usize,
    pub text: String,
    pub spans: Vec<(usize, usize)>,
    pub before: Vec<ContextLine>,
    pub after: Vec<ContextLine>,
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
    search_cancellable(paths, re, opts, &AtomicBool::new(false))
}

/// Search files with a cooperative cancel flag. It is checked on every line.
pub fn search_cancellable(
    paths: &[PathBuf],
    re: &Regex,
    opts: &SearchOptions,
    cancelled: &AtomicBool,
) -> SearchSummary {
    let files = common::discover_files(paths, true, opts.include_hidden);
    let mut summary = SearchSummary::default();

    for file in &files {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        match matches_file_filters(file, &opts.include_globs, &opts.exclude_globs) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                summary.errors.push(format!("invalid file glob: {e}"));
                continue;
            }
        }
        let remaining = opts.max_matches.saturating_sub(summary.matches.len());
        let result = search_file_context(file, re, opts, cancelled, remaining);
        match result {
            Ok(None) => {}
            Ok(Some((count, matches))) => {
                summary.files_scanned += 1;
                if count > 0 {
                    summary.files_matched += 1;
                }
                summary.total_matches += count;
                if matches.len() < count as usize {
                    summary.truncated = true;
                }
                summary.matches.extend(matches);
            }
            Err(e) => summary.errors.push(format!("{}: {e}", file.display())),
        }
    }

    summary
}

fn search_file_context(
    path: &Path,
    re: &Regex,
    opts: &SearchOptions,
    cancelled: &AtomicBool,
    max_collect: usize,
) -> io::Result<Option<(u64, Vec<LineMatch>)>> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(8192, file);
    if reader.fill_buf()?.contains(&0) {
        return Ok(None);
    }
    let mut count = 0u64;
    let mut matches: Vec<LineMatch> = Vec::new();
    let mut previous: VecDeque<(ContextLine, bool)> = VecDeque::with_capacity(opts.context_before);
    let mut buf = Vec::new();
    let mut line_no = 0usize;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            break;
        }
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        line_no += 1;
        if buf.last() == Some(&b'\n') {
            buf.pop();
        }
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        let line = String::from_utf8_lossy(&buf);
        let spans = find_spans(re, &line);
        let selected = if opts.invert {
            spans.is_empty()
        } else {
            !spans.is_empty()
        };
        if !selected {
            for found in &mut matches {
                if line_no > found.line_no
                    && line_no <= found.line_no.saturating_add(opts.context_after)
                {
                    found.after.push(ContextLine {
                        line_no,
                        text: line.to_string(),
                    });
                }
            }
        }
        if selected {
            count += 1;
            if matches.len() < max_collect {
                matches.push(LineMatch {
                    path: path.to_path_buf(),
                    line_no,
                    text: line.to_string(),
                    spans: if opts.invert { Vec::new() } else { spans },
                    before: previous
                        .iter()
                        .filter(|(_, is_selected)| !is_selected)
                        .map(|(line, _)| line.clone())
                        .collect(),
                    after: Vec::new(),
                });
            }
        }
        if opts.context_before > 0 {
            previous.push_back((
                ContextLine {
                    line_no,
                    text: line.to_string(),
                },
                selected,
            ));
            while previous.len() > opts.context_before {
                previous.pop_front();
            }
        }
    }
    Ok(Some((count, matches)))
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
            include_globs: Vec::new(),
            exclude_globs: Vec::new(),
            context_before: 0,
            context_after: 0,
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

    #[test]
    fn file_globs_filter_by_basename_and_relative_path() {
        let include = vec!["**/*.rs".to_string()];
        let exclude = vec!["target/**".to_string()];
        assert!(
            matches_file_filters(Path::new("crates/minigrep/src/lib.rs"), &include, &exclude)
                .unwrap()
        );
        assert!(
            !matches_file_filters(Path::new("target/debug/lib.rs"), &include, &exclude).unwrap()
        );
        assert!(!matches_file_filters(Path::new("README.md"), &include, &exclude).unwrap());
        assert!(matches_file_filters(Path::new("Cargo.toml"), &["*.toml".into()], &[]).unwrap());
        assert!(!matches_file_filters(
            Path::new("D:/repo/target/debug/lib.rs"),
            &[],
            &["target/**".into()]
        )
        .unwrap());
    }

    #[test]
    fn search_collects_before_and_after_context_with_line_numbers() {
        let dir = std::env::temp_dir().join(format!("minigrep-context-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("context.txt");
        std::fs::write(&file, "zero\none\nHIT\nthree\nfour\nHIT again\nsix\n").unwrap();
        let opts = SearchOptions {
            ignore_case: false,
            invert: false,
            include_hidden: false,
            max_matches: 10,
            include_globs: Vec::new(),
            exclude_globs: Vec::new(),
            context_before: 1,
            context_after: 1,
        };
        let result = search(std::slice::from_ref(&file), &re("HIT"), &opts);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(result.matches.len(), 2);
        assert_eq!(
            (
                result.matches[0].before[0].line_no,
                result.matches[0].after[0].line_no
            ),
            (2, 4)
        );
        assert_eq!(
            (
                result.matches[1].before[0].line_no,
                result.matches[1].after[0].line_no
            ),
            (5, 7)
        );
    }

    #[test]
    fn overlapping_context_does_not_repeat_neighboring_matches_as_context() {
        let dir =
            std::env::temp_dir().join(format!("minigrep-overlap-context-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("context.txt");
        std::fs::write(&file, "HIT one\nHIT two\nplain\nHIT three\n").unwrap();
        let opts = SearchOptions {
            ignore_case: false,
            invert: false,
            include_hidden: false,
            max_matches: 10,
            include_globs: Vec::new(),
            exclude_globs: Vec::new(),
            context_before: 1,
            context_after: 1,
        };
        let result = search(std::slice::from_ref(&file), &re("HIT"), &opts);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(result.matches.len(), 3);
        assert!(result.matches[0].before.is_empty());
        assert!(result.matches[0].after.is_empty());
        assert!(result.matches[1].before.is_empty());
        assert_eq!(result.matches[1].after[0].line_no, 3);
        assert_eq!(result.matches[2].before[0].line_no, 3);
    }
}
