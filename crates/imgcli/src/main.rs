//! imgcli — batch image processing (scaffold).
//!
//! The real rayon-parallel pipeline lands in Task 6; for now the arg surface
//! compiles and `--help` works.

use std::path::PathBuf;

use clap::Parser;

/// Batch image processing: resize/crop/grayscale/brightness over files or dirs.
#[derive(Parser, Debug)]
#[command(name = "imgcli", version, about)]
struct Args {
    /// Input image files or directories.
    inputs: Vec<PathBuf>,

    /// Resize to WxH (e.g. 800x600).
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

    /// Output directory for processed images.
    #[arg(short = 'o', long = "out")]
    out: Option<PathBuf>,
}

fn main() -> common::Result<()> {
    let _args = Args::parse();
    eprintln!("not yet implemented");
    Ok(())
}
