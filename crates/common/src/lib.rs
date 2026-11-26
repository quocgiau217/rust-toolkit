//! Shared helpers for the rust-toolkit workspace.
//!
//! Intentionally tiny: human-readable byte sizes, a thin file-discovery
//! helper over `walkdir`, and a shared `Result` alias. No tool-specific logic.

use std::path::{Path, PathBuf};

use walkdir::WalkDir;

/// Shared result alias used across the toolkit crates.
pub type Result<T> = anyhow::Result<T>;

/// Format a byte count as a human-readable string using binary (IEC) units.
///
/// Values below 1024 are rendered as plain bytes (`"<n> B"`); larger values
/// use `KiB`/`MiB`/`GiB`/`TiB`/`PiB` with two decimal places.
///
/// # Examples
/// ```
/// assert_eq!(common::human_bytes(0), "0 B");
/// assert_eq!(common::human_bytes(512), "512 B");
/// assert_eq!(common::human_bytes(1536), "1.50 KiB");
/// ```
pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["KiB", "MiB", "GiB", "TiB", "PiB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut value = n as f64 / 1024.0;
    let mut unit = 0usize;
    // Step up while we still have whole units above 1024 and room to grow.
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.2} {}", UNITS[unit])
}

/// Rebuild a path from its components so it uses the platform's separator only.
///
/// On Windows a user-typed `crates/` joined with walked children yields mixed
/// output like `crates/squeeze\src`; this turns it into `crates\squeeze\src`.
/// It also drops redundant separators. On Unix it is effectively a no-op.
pub fn normalize_separators(path: &Path) -> PathBuf {
    path.components().collect()
}

/// Expand a set of input paths into a flat list of files.
///
/// Returned paths use the platform separator consistently
/// (see [`normalize_separators`]).
///
/// - Plain file paths pass through (separator-normalized).
/// - Directories are expanded via `walkdir`; recursion only happens when
///   `recursive` is true (otherwise only direct children are considered).
/// - Dotfiles and dot-directories are skipped unless `include_hidden` is true.
/// - Only files (not directories) are returned.
pub fn discover_files(paths: &[PathBuf], recursive: bool, include_hidden: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();

    for path in paths {
        if path.is_file() {
            // Plain file paths pass through regardless of hidden status.
            out.push(normalize_separators(path));
            continue;
        }
        if !path.is_dir() {
            // Non-existent / special paths are ignored here.
            continue;
        }

        let max_depth = if recursive { usize::MAX } else { 1 };
        let walker = WalkDir::new(path)
            .min_depth(1)
            .max_depth(max_depth)
            .into_iter()
            .filter_entry(|e| include_hidden || !is_hidden(e));

        for entry in walker.filter_map(|e| e.ok()) {
            if entry.file_type().is_file() {
                out.push(normalize_separators(entry.path()));
            }
        }
    }

    out
}

/// A dir entry is "hidden" when its file name starts with a dot.
fn is_hidden(entry: &walkdir::DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .map(|s| s.starts_with('.'))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_bytes_zero() {
        assert_eq!(human_bytes(0), "0 B");
    }

    #[test]
    fn human_bytes_bytes() {
        assert_eq!(human_bytes(1), "1 B");
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(1023), "1023 B");
    }

    #[test]
    fn human_bytes_kib() {
        assert_eq!(human_bytes(1024), "1.00 KiB");
        assert_eq!(human_bytes(1536), "1.50 KiB");
    }

    #[test]
    fn human_bytes_mib_boundary() {
        assert_eq!(human_bytes(1024 * 1024), "1.00 MiB");
        assert_eq!(human_bytes(1024 * 1024 * 3 / 2), "1.50 MiB");
    }

    #[test]
    fn human_bytes_gib() {
        assert_eq!(human_bytes(1024 * 1024 * 1024), "1.00 GiB");
    }

    #[test]
    fn normalize_drops_redundant_separators() {
        assert_eq!(
            normalize_separators(Path::new("a//b/c")),
            ["a", "b", "c"].iter().collect::<PathBuf>()
        );
    }

    #[cfg(windows)]
    #[test]
    fn normalize_unifies_mixed_separators_on_windows() {
        assert_eq!(
            normalize_separators(Path::new("crates/squeeze\\src/huffman.rs")).as_os_str(),
            "crates\\squeeze\\src\\huffman.rs"
        );
        assert_eq!(
            normalize_separators(Path::new("C:/Users/x\\y")).as_os_str(),
            "C:\\Users\\x\\y"
        );
    }

    #[test]
    fn discover_files_output_has_no_mixed_separators() {
        let dir = std::env::temp_dir().join(format!("common-norm-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub").join("f.txt"), "x").unwrap();
        // Feed the root with forward slashes, as a user would type it.
        let typed = PathBuf::from(dir.to_string_lossy().replace('\\', "/"));
        let files = discover_files(&[typed], true, false);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(files.len(), 1);
        let s = files[0].to_string_lossy().into_owned();
        let other = if cfg!(windows) { '/' } else { '\\' };
        assert!(!s.contains(other), "mixed separators in {s:?}");
    }
}
