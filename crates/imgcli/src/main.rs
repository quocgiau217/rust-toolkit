//! imgcli — batch image processing, parallelized with `rayon` (thin CLI over
//! the `imgcli` library).
//!
//! Loads each input image, applies an ordered pipeline of operations
//! (`resize` → `crop` → `grayscale` → `brightness`, see [`imgcli::apply`]), and
//! writes the result to an output directory (or alongside the source with an
//! `_out` suffix). Files are processed in parallel; a corrupt/unreadable file
//! logs an error but does not abort the rest of the batch.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{anyhow, Context};
use clap::Parser;
use rayon::prelude::*;

use imgcli::{parse_crop, resolve_resize, Ops};

/// Image extensions we attempt to process (what `image` can typically read).
const SUPPORTED_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "bmp", "gif", "webp"];

/// Batch image processing: resize/crop/grayscale/brightness over files or dirs.
#[derive(Parser, Debug)]
#[command(name = "imgcli", version, about)]
struct Args {
    /// Input image files or directories (at least one required).
    inputs: Vec<PathBuf>,

    /// Resize to WxH (e.g. 800x600). Exact dimensions, aspect ratio not kept.
    #[arg(long = "resize")]
    resize: Option<String>,

    /// Target width (keeps aspect ratio if height is omitted).
    #[arg(long = "width")]
    width: Option<u32>,

    /// Target height (keeps aspect ratio if width is omitted).
    #[arg(long = "height")]
    height: Option<u32>,

    /// Crop region as x,y,w,h.
    #[arg(long = "crop")]
    crop: Option<String>,

    /// Convert to grayscale.
    #[arg(long = "grayscale")]
    grayscale: bool,

    /// Brightness delta (can be negative).
    #[arg(long = "brightness")]
    brightness: Option<i32>,

    /// Recurse into input directories.
    #[arg(long = "recursive")]
    recursive: bool,

    /// Output directory for processed images (created if missing).
    #[arg(short = 'o', long = "out")]
    out: Option<PathBuf>,
}

/// Derive the output path for a source image.
///
/// With `out_dir` set, the original file name is reused inside that directory.
/// Without it, the file is written next to the source as `<stem>_out.<ext>`.
fn output_path(src: &Path, out_dir: Option<&Path>) -> PathBuf {
    if let Some(dir) = out_dir {
        let name = src
            .file_name()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("out.png"));
        return dir.join(name);
    }
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("out");
    let ext = src.extension().and_then(|s| s.to_str()).unwrap_or("png");
    let parent = src.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{stem}_out.{ext}"))
}

/// True when `path` has one of the supported image extensions.
fn has_supported_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            SUPPORTED_EXTS.contains(&e.as_str())
        })
        .unwrap_or(false)
}

/// Load, transform, and save a single image. Returns the written path.
fn process_one(src: &Path, ops: &Ops, out_dir: Option<&Path>) -> common::Result<PathBuf> {
    let img = image::open(src).with_context(|| format!("failed to open {}", src.display()))?;
    let img = imgcli::apply(img, ops);

    let dst = output_path(src, out_dir);
    img.save(&dst)
        .with_context(|| format!("failed to save {}", dst.display()))?;
    Ok(dst)
}

fn main() -> common::Result<()> {
    let args = Args::parse();

    if args.inputs.is_empty() {
        return Err(anyhow!(
            "no inputs given: pass one or more image files or directories"
        ));
    }

    let ops = Ops {
        resize: resolve_resize(args.resize.as_deref(), args.width, args.height)?,
        crop: args.crop.as_deref().map(parse_crop).transpose()?,
        grayscale: args.grayscale,
        brightness: args.brightness,
    };
    let out_dir = args.out.clone();

    if let Some(dir) = &out_dir {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("failed to create output dir {}", dir.display()))?;
    }

    // Expand inputs into image files only.
    let files: Vec<PathBuf> = common::discover_files(&args.inputs, args.recursive, false)
        .into_iter()
        .filter(|p| has_supported_ext(p))
        .collect();

    if files.is_empty() {
        return Err(anyhow!(
            "no supported image files found in the given inputs"
        ));
    }

    let started = Instant::now();

    // Process in parallel; each file's outcome is collected independently so
    // one failure never aborts the batch.
    let results: Vec<(PathBuf, common::Result<PathBuf>)> = files
        .par_iter()
        .map(|src| (src.clone(), process_one(src, &ops, out_dir.as_deref())))
        .collect();

    let mut ok = 0usize;
    let mut failed = 0usize;
    for (src, res) in &results {
        match res {
            Ok(dst) => {
                ok += 1;
                println!("ok   {} -> {}", src.display(), dst.display());
            }
            Err(e) => {
                failed += 1;
                eprintln!("ERR  {}: {:#}", src.display(), e);
            }
        }
    }

    let elapsed = started.elapsed();
    println!(
        "\nprocessed {} file(s): {} ok, {} failed in {:.3?}",
        results.len(),
        ok,
        failed,
        elapsed
    );

    if failed > 0 {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_path_with_out_dir() {
        let p = output_path(Path::new("/src/photo.png"), Some(Path::new("/out")));
        assert_eq!(p, PathBuf::from("/out").join("photo.png"));
    }

    #[test]
    fn output_path_suffix_when_no_dir() {
        let p = output_path(Path::new("/src/photo.jpg"), None);
        assert_eq!(p, PathBuf::from("/src").join("photo_out.jpg"));
    }

    #[test]
    fn supported_ext_detection() {
        assert!(has_supported_ext(Path::new("a.PNG")));
        assert!(has_supported_ext(Path::new("a.jpeg")));
        assert!(!has_supported_ext(Path::new("a.txt")));
        assert!(!has_supported_ext(Path::new("noext")));
    }
}
