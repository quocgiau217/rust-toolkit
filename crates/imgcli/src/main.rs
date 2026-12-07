//! imgcli — batch image processing, parallelized with `rayon` (thin CLI over
//! the `imgcli` library).
//!
//! Loads each input image, applies an ordered pipeline of operations
//! (`resize` → `crop` → color adjustments → rotation/flip → `sharpen`, see [`imgcli::apply`]), and
//! writes the result to an output directory (or alongside the source with an
//! `_out` suffix). Files are processed in parallel; a corrupt/unreadable file
//! logs an error but does not abort the rest of the batch.
//!
//! With `--out`, files found inside an input directory keep their path
//! relative to that directory (`photos/2024/a.png` → `out/2024/a.png`), so
//! `--recursive` never makes same-named files overwrite each other. Two inputs
//! that still map to one output path are reported as errors, not overwritten.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{anyhow, Context};
use clap::Parser;
use rayon::prelude::*;

use imgcli::{parse_crop, resolve_resize, Ops};

/// Image extensions we attempt to process (what `image` can typically read).
const SUPPORTED_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "bmp", "gif", "webp"];

/// Suffix added to the file stem when writing next to the source.
const OUT_SUFFIX: &str = "_out";

/// Batch image processing: resize/crop/color/orientation/sharpen over files or dirs.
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

    /// Contrast adjustment from -100 to 100.
    #[arg(long = "contrast", value_parser = clap::value_parser!(i32).range(-100..=100))]
    contrast: Option<i32>,

    /// Rotate clockwise by 90, 180, or 270 degrees.
    #[arg(long = "rotate", value_parser = parse_rotation)]
    rotate: Option<u16>,

    /// Flip horizontally.
    #[arg(long = "flip-horizontal")]
    flip_horizontal: bool,

    /// Flip vertically.
    #[arg(long = "flip-vertical")]
    flip_vertical: bool,

    /// Apply a mild unsharp mask to clarify edges.
    #[arg(long = "sharpen")]
    sharpen: bool,

    /// Reduce mild sensor/compression noise.
    #[arg(long = "denoise")]
    denoise: bool,

    /// Correct color cast with an automatic gray-world white balance.
    #[arg(long = "white-balance")]
    white_balance: bool,

    /// Keep the stored pixel orientation instead of applying JPEG EXIF orientation.
    #[arg(long = "no-auto-orient")]
    no_auto_orient: bool,

    /// Recurse into input directories.
    #[arg(long = "recursive")]
    recursive: bool,

    /// Output directory (created if missing). Subfolder structure of input
    /// directories is kept inside it.
    #[arg(short = 'o', long = "out")]
    out: Option<PathBuf>,
}

fn parse_rotation(value: &str) -> Result<u16, String> {
    match value.parse::<u16>() {
        Ok(degrees @ (90 | 180 | 270)) => Ok(degrees),
        _ => Err("rotation must be one of 90, 180, or 270 degrees".into()),
    }
}

/// One image to process: where it is read from and where it is written.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Job {
    src: PathBuf,
    dst: PathBuf,
}

/// Derive the output path for a source image.
///
/// `rel` is `src` relative to the input directory it was found in (just the
/// file name for a file given directly). With `out_dir` set, `rel` is placed
/// inside it; without it, the file is written next to the source as
/// `<stem>_out.<ext>`.
fn output_path(src: &Path, rel: &Path, out_dir: Option<&Path>) -> PathBuf {
    if let Some(dir) = out_dir {
        return dir.join(rel);
    }
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("out");
    let ext = src.extension().and_then(|s| s.to_str()).unwrap_or("png");
    let parent = src.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{stem}{OUT_SUFFIX}.{ext}"))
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

/// True for a file this tool wrote next to its source (`<stem>_out.<ext>`).
fn is_own_output(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.ends_with(OUT_SUFFIX))
}

/// Expand the inputs into jobs.
///
/// Files found while walking a directory are skipped when they are this
/// tool's own earlier output: `*_out.*` files (no `--out`), or anything inside
/// the output directory (`--out` pointing inside an input dir). Files named
/// directly on the command line are always processed.
fn plan_jobs(inputs: &[PathBuf], recursive: bool, out_dir: Option<&Path>) -> Vec<Job> {
    let out_canon = out_dir.and_then(|d| d.canonicalize().ok());
    let inside_out = |p: &Path| {
        out_canon
            .as_deref()
            .is_some_and(|o| p.canonicalize().is_ok_and(|c| c.starts_with(o)))
    };

    let mut jobs = Vec::new();
    for input in inputs {
        let input = common::normalize_separators(input);
        let walked = input.is_dir();
        for src in common::discover_files(std::slice::from_ref(&input), recursive, false) {
            if !has_supported_ext(&src) {
                continue;
            }
            if walked && ((out_dir.is_none() && is_own_output(&src)) || inside_out(&src)) {
                continue;
            }
            let rel = match src.strip_prefix(&input) {
                Ok(rel) if walked => rel.to_path_buf(),
                _ => src.file_name().map(PathBuf::from).unwrap_or_default(),
            };
            let dst = output_path(&src, &rel, out_dir);
            jobs.push(Job { src, dst });
        }
    }
    jobs
}

/// Split jobs into runnable ones and errors for jobs whose output path is
/// already claimed by an earlier job (so nothing is silently overwritten).
fn dedupe_outputs(jobs: Vec<Job>) -> (Vec<Job>, Vec<(PathBuf, String)>) {
    let mut claimed: HashMap<PathBuf, PathBuf> = HashMap::new();
    let mut run = Vec::new();
    let mut clashes = Vec::new();
    for job in jobs {
        if let Some(first) = claimed.get(&job.dst) {
            if *first != job.src {
                clashes.push((
                    job.src.clone(),
                    format!(
                        "output {} is already written from {}; skipped",
                        job.dst.display(),
                        first.display()
                    ),
                ));
            }
            continue; // same file listed twice: process it once
        }
        claimed.insert(job.dst.clone(), job.src.clone());
        run.push(job);
    }
    (run, clashes)
}

/// Load, transform, and save a single image.
fn process_one(job: &Job, ops: &Ops, auto_orient: bool) -> common::Result<()> {
    let bytes =
        std::fs::read(&job.src).with_context(|| format!("failed to read {}", job.src.display()))?;
    let img = image::load_from_memory(&bytes)
        .with_context(|| format!("failed to decode {}", job.src.display()))?;
    let img = if auto_orient {
        imgcli::apply_exif_orientation(img, imgcli::jpeg_exif_orientation(&bytes).unwrap_or(1))
    } else {
        img
    };
    let img = imgcli::apply(img, ops);

    if let Some(parent) = job.dst.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    img.save(&job.dst)
        .with_context(|| format!("failed to save {}", job.dst.display()))?;
    Ok(())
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
        contrast: args.contrast,
        rotate: args.rotate,
        flip_horizontal: args.flip_horizontal,
        flip_vertical: args.flip_vertical,
        sharpen: args.sharpen,
        denoise: args.denoise,
        white_balance: args.white_balance,
    };
    let out_dir = args.out.as_deref().map(common::normalize_separators);

    if let Some(dir) = &out_dir {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("failed to create output dir {}", dir.display()))?;
    }

    let jobs = plan_jobs(&args.inputs, args.recursive, out_dir.as_deref());
    if jobs.is_empty() {
        return Err(anyhow!(
            "no supported image files found in the given inputs"
        ));
    }
    let (jobs, clashes) = dedupe_outputs(jobs);

    let started = Instant::now();

    // Process in parallel; each file's outcome is collected independently so
    // one failure never aborts the batch.
    let results: Vec<(&Job, common::Result<()>)> = jobs
        .par_iter()
        .map(|job| (job, process_one(job, &ops, !args.no_auto_orient)))
        .collect();

    let mut ok = 0usize;
    let mut failed = clashes.len();
    for (job, res) in &results {
        match res {
            Ok(()) => {
                ok += 1;
                println!("ok   {} -> {}", job.src.display(), job.dst.display());
            }
            Err(e) => {
                failed += 1;
                eprintln!("ERR  {}: {:#}", job.src.display(), e);
            }
        }
    }
    for (src, msg) in &clashes {
        eprintln!("ERR  {}: {msg}", src.display());
    }

    let elapsed = started.elapsed();
    println!(
        "\nprocessed {} file(s): {} ok, {} failed in {:.3?}",
        ok + failed,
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

    /// Fresh scratch dir under the system temp dir.
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("imgcli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"not really an image").unwrap();
    }

    #[test]
    fn rotation_flag_accepts_only_quarter_turns() {
        for degrees in [90, 180, 270] {
            assert_eq!(parse_rotation(&degrees.to_string()).unwrap(), degrees);
        }
        assert!(parse_rotation("45").is_err());
        assert!(parse_rotation("sideways").is_err());
    }

    #[test]
    fn output_path_with_out_dir() {
        let p = output_path(
            Path::new("/src/photo.png"),
            Path::new("photo.png"),
            Some(Path::new("/out")),
        );
        assert_eq!(p, PathBuf::from("/out").join("photo.png"));
    }

    #[test]
    fn output_path_keeps_subfolders() {
        let rel = Path::new("2024").join("photo.png");
        let p = output_path(
            Path::new("/src/2024/photo.png"),
            &rel,
            Some(Path::new("/out")),
        );
        assert_eq!(p, PathBuf::from("/out").join("2024").join("photo.png"));
    }

    #[test]
    fn output_path_suffix_when_no_dir() {
        let p = output_path(Path::new("/src/photo.jpg"), Path::new("photo.jpg"), None);
        assert_eq!(p, PathBuf::from("/src").join("photo_out.jpg"));
    }

    #[test]
    fn supported_ext_detection() {
        assert!(has_supported_ext(Path::new("a.PNG")));
        assert!(has_supported_ext(Path::new("a.jpeg")));
        assert!(!has_supported_ext(Path::new("a.txt")));
        assert!(!has_supported_ext(Path::new("noext")));
    }

    #[test]
    fn recursive_out_keeps_same_named_files_apart() {
        let root = temp_dir("rec");
        let photos = root.join("photos");
        touch(&photos.join("a.png"));
        touch(&photos.join("2023").join("a.png"));
        touch(&photos.join("2024").join("a.png"));
        let out = root.join("out");

        let jobs = plan_jobs(std::slice::from_ref(&photos), true, Some(&out));
        let mut dsts: Vec<PathBuf> = jobs.iter().map(|j| j.dst.clone()).collect();
        dsts.sort();
        let out = common::normalize_separators(&out);
        assert_eq!(
            dsts,
            vec![
                out.join("2023").join("a.png"),
                out.join("2024").join("a.png"),
                out.join("a.png"),
            ]
        );
        let (run, clashes) = dedupe_outputs(jobs);
        assert_eq!(run.len(), 3);
        assert!(clashes.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rerun_skips_own_outputs() {
        let root = temp_dir("rerun");
        touch(&root.join("a.png"));
        touch(&root.join("a_out.png"));
        // Without --out the earlier `_out` result is not reprocessed.
        let jobs = plan_jobs(std::slice::from_ref(&root), false, None);
        assert_eq!(jobs.len(), 1);
        assert!(jobs[0].src.ends_with("a.png"));

        // --out inside the input dir: files already in it are skipped too.
        let out = root.join("out");
        touch(&out.join("a.png"));
        let jobs = plan_jobs(std::slice::from_ref(&root), true, Some(&out));
        let mut srcs: Vec<_> = jobs.iter().map(|j| j.src.file_name().unwrap()).collect();
        srcs.sort();
        assert_eq!(srcs, ["a.png", "a_out.png"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn explicit_out_file_is_still_processed() {
        let root = temp_dir("explicit");
        let file = root.join("a_out.png");
        touch(&file);
        let jobs = plan_jobs(std::slice::from_ref(&file), false, None);
        assert_eq!(jobs.len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn clashing_outputs_are_reported_not_overwritten() {
        let jobs = vec![
            Job {
                src: PathBuf::from("x/a.png"),
                dst: PathBuf::from("out/a.png"),
            },
            Job {
                src: PathBuf::from("y/a.png"),
                dst: PathBuf::from("out/a.png"),
            },
            Job {
                src: PathBuf::from("x/a.png"),
                dst: PathBuf::from("out/a.png"),
            },
        ];
        let (run, clashes) = dedupe_outputs(jobs);
        assert_eq!(run.len(), 1);
        assert_eq!(clashes.len(), 1);
        assert_eq!(clashes[0].0, PathBuf::from("y/a.png"));
    }
}
