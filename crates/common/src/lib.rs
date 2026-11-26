//! Shared helpers for the rust-toolkit workspace.
//!
//! Intentionally tiny: human-readable byte sizes, a thin file-discovery
//! helper over `walkdir`, and a shared `Result` alias. No tool-specific logic.

use std::path::PathBuf;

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

/// Expand a set of input paths into a flat list of files.
///
/// - Plain file paths pass through unchanged.
/// - Directories are expanded via `walkdir`; recursion only happens when
///   `recursive` is true (otherwise only direct children are considered).
/// - Dotfiles and dot-directories are skipped unless `include_hidden` is true.
/// - Only files (not directories) are returned.
pub fn discover_files(paths: &[PathBuf], recursive: bool, include_hidden: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();

    for path in paths {
        if path.is_file() {
            // Plain file paths pass through regardless of hidden status.
            out.push(path.clone());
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
                out.push(entry.into_path());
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
}
