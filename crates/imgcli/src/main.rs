//! imgcli — batch image processing, parallelized with `rayon`.
//!
//! Loads each input image, applies an ordered pipeline of operations
//! (`resize` → `crop` → `grayscale` → `brightness`), and writes the result to
//! an output directory (or alongside the source with an `_out` suffix). Files
//! are processed in parallel; a corrupt/unreadable file logs an error but does
//! not abort the rest of the batch.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{anyhow, Context};
use clap::Parser;
use image::{imageops::FilterType, GenericImageView};
use rayon::prelude::*;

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

/// How a resize should be computed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResizeSpec {
    /// Exact width x height (aspect ratio not preserved).
    Exact(u32, u32),
    /// Fixed width; height derived to preserve aspect ratio.
    Width(u32),
    /// Fixed height; width derived to preserve aspect ratio.
    Height(u32),
}

/// A fully-resolved, thread-safe description of the work to apply per image.
#[derive(Clone, Debug)]
struct Pipeline {
    resize: Option<ResizeSpec>,
    crop: Option<(u32, u32, u32, u32)>,
    grayscale: bool,
    brightness: Option<i32>,
    out_dir: Option<PathBuf>,
}

/// Parse a `WxH` string (e.g. `"800x600"`) into a `(width, height)` pair.
fn parse_resize(s: &str) -> common::Result<(u32, u32)> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| anyhow!("--resize expects WxH (e.g. 800x600), got {s:?}"))?;
    let w: u32 = w
        .trim()
        .parse()
        .with_context(|| format!("invalid width in --resize {s:?}"))?;
    let h: u32 = h
        .trim()
        .parse()
        .with_context(|| format!("invalid height in --resize {s:?}"))?;
    if w == 0 || h == 0 {
        return Err(anyhow!("--resize dimensions must be non-zero, got {s:?}"));
    }
    Ok((w, h))
}

/// Parse a `x,y,w,h` crop string into a 4-tuple.
fn parse_crop(s: &str) -> common::Result<(u32, u32, u32, u32)> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return Err(anyhow!("--crop expects x,y,w,h (4 values), got {s:?}"));
    }
    let mut vals = [0u32; 4];
    for (i, p) in parts.iter().enumerate() {
        vals[i] = p
            .parse()
            .with_context(|| format!("invalid number {p:?} in --crop {s:?}"))?;
    }
    if vals[2] == 0 || vals[3] == 0 {
        return Err(anyhow!("--crop width/height must be non-zero, got {s:?}"));
    }
    Ok((vals[0], vals[1], vals[2], vals[3]))
}

/// Resolve the `--resize`/`--width`/`--height` flags into a single spec.
///
/// `--resize WxH` wins when present. Otherwise width and/or height build the
/// spec: both → exact, one only → aspect-preserving along that axis.
fn resolve_resize(
    resize: &Option<String>,
    width: Option<u32>,
    height: Option<u32>,
) -> common::Result<Option<ResizeSpec>> {
    if let Some(r) = resize {
        let (w, h) = parse_resize(r)?;
        return Ok(Some(ResizeSpec::Exact(w, h)));
    }
    Ok(match (width, height) {
        (Some(w), Some(h)) => Some(ResizeSpec::Exact(w, h)),
        (Some(w), None) => Some(ResizeSpec::Width(w)),
        (None, Some(h)) => Some(ResizeSpec::Height(h)),
        (None, None) => None,
    })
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
fn process_one(src: &Path, pipeline: &Pipeline) -> common::Result<PathBuf> {
    let mut img = image::open(src).with_context(|| format!("failed to open {}", src.display()))?;

    if let Some(spec) = pipeline.resize {
        let (ow, oh) = img.dimensions();
        let (nw, nh) = match spec {
            ResizeSpec::Exact(w, h) => (w, h),
            ResizeSpec::Width(w) => {
                let h = ((oh as u64 * w as u64) / ow.max(1) as u64).max(1) as u32;
                (w, h)
            }
            ResizeSpec::Height(h) => {
                let w = ((ow as u64 * h as u64) / oh.max(1) as u64).max(1) as u32;
                (w, h)
            }
        };
        img = img.resize_exact(nw, nh, FilterType::Lanczos3);
    }

    if let Some((x, y, w, h)) = pipeline.crop {
        img = img.crop_imm(x, y, w, h);
    }

    if pipeline.grayscale {
        img = img.grayscale();
    }

    if let Some(delta) = pipeline.brightness {
        img = img.brighten(delta);
    }

    let dst = output_path(src, pipeline.out_dir.as_deref());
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

    let pipeline = Pipeline {
        resize: resolve_resize(&args.resize, args.width, args.height)?,
        crop: args.crop.as_deref().map(parse_crop).transpose()?,
        grayscale: args.grayscale,
        brightness: args.brightness,
        out_dir: args.out.clone(),
    };

    if let Some(dir) = &pipeline.out_dir {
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
        .map(|src| (src.clone(), process_one(src, &pipeline)))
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
    fn parse_resize_ok() {
        assert_eq!(parse_resize("800x600").unwrap(), (800, 600));
        assert_eq!(parse_resize("32X32").unwrap(), (32, 32));
        assert_eq!(parse_resize(" 10 x 20 ").unwrap(), (10, 20));
    }

    #[test]
    fn parse_resize_rejects_bad() {
        assert!(parse_resize("800").is_err());
        assert!(parse_resize("0x10").is_err());
        assert!(parse_resize("axb").is_err());
    }

    #[test]
    fn parse_crop_ok() {
        assert_eq!(parse_crop("1,2,3,4").unwrap(), (1, 2, 3, 4));
        assert_eq!(parse_crop(" 0, 0, 16, 16 ").unwrap(), (0, 0, 16, 16));
    }

    #[test]
    fn parse_crop_rejects_bad() {
        assert!(parse_crop("1,2,3").is_err());
        assert!(parse_crop("1,2,0,4").is_err());
        assert!(parse_crop("a,b,c,d").is_err());
    }

    #[test]
    fn resolve_resize_precedence() {
        assert_eq!(
            resolve_resize(&Some("4x8".into()), Some(100), Some(200)).unwrap(),
            Some(ResizeSpec::Exact(4, 8))
        );
        assert_eq!(
            resolve_resize(&None, Some(50), None).unwrap(),
            Some(ResizeSpec::Width(50))
        );
        assert_eq!(
            resolve_resize(&None, None, Some(50)).unwrap(),
            Some(ResizeSpec::Height(50))
        );
        assert_eq!(resolve_resize(&None, None, None).unwrap(), None);
    }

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
