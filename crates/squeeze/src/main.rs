//! squeeze — a self-written Huffman compressor/decompressor.
//!
//! Subcommands:
//! - `compress <input> [-o <output>]`   (default output: `<input>.huf`)
//! - `decompress <input> [-o <output>]` (default output: strip `.huf`, else `<input>.out`)
//!
//! The on-disk format is documented in [`huffman`].

mod huffman;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};

/// Huffman compress/decompress with a self-describing file format.
#[derive(Parser, Debug)]
#[command(name = "squeeze", version, about)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Compress a file.
    Compress {
        /// Input file.
        input: PathBuf,
        /// Output file (defaults to `<input>.huf`).
        #[arg(short = 'o', long = "out")]
        out: Option<PathBuf>,
    },
    /// Decompress a `.huf` file.
    Decompress {
        /// Input file.
        input: PathBuf,
        /// Output file (defaults to stripping `.huf`, else `<input>.out`).
        #[arg(short = 'o', long = "out")]
        out: Option<PathBuf>,
    },
}

/// Default output path for `compress`: append `.huf` to the whole input name.
fn default_compress_out(input: &Path) -> PathBuf {
    let mut name: OsString = input.as_os_str().to_owned();
    name.push(".huf");
    PathBuf::from(name)
}

/// Default output path for `decompress`: strip a trailing `.huf`, else add `.out`.
fn default_decompress_out(input: &Path) -> PathBuf {
    if input.extension().and_then(|e| e.to_str()) == Some("huf") {
        // Drop the `.huf` extension, keeping the rest of the path intact.
        input.with_extension("")
    } else {
        let mut name: OsString = input.as_os_str().to_owned();
        name.push(".out");
        PathBuf::from(name)
    }
}

fn run_compress(input: &Path, out: Option<PathBuf>) -> common::Result<()> {
    let data =
        fs::read(input).with_context(|| format!("reading input file {}", input.display()))?;
    let output = out.unwrap_or_else(|| default_compress_out(input));

    let compressed = huffman::compress(&data);
    fs::write(&output, &compressed)
        .with_context(|| format!("writing output file {}", output.display()))?;

    let orig = data.len() as u64;
    let comp = compressed.len() as u64;
    // Ratio = compressed / original (lower is better). Guard against empty input.
    let ratio = if orig == 0 {
        0.0
    } else {
        comp as f64 / orig as f64 * 100.0
    };
    println!(
        "compressed {} ({}) -> {} ({}) [{:.1}% of original]",
        input.display(),
        common::human_bytes(orig),
        output.display(),
        common::human_bytes(comp),
        ratio,
    );
    Ok(())
}

fn run_decompress(input: &Path, out: Option<PathBuf>) -> common::Result<()> {
    let data =
        fs::read(input).with_context(|| format!("reading input file {}", input.display()))?;
    let output = out.unwrap_or_else(|| default_decompress_out(input));

    let restored =
        huffman::decompress(&data).with_context(|| format!("decompressing {}", input.display()))?;
    fs::write(&output, &restored)
        .with_context(|| format!("writing output file {}", output.display()))?;

    println!(
        "decompressed {} ({}) -> {} ({})",
        input.display(),
        common::human_bytes(data.len() as u64),
        output.display(),
        common::human_bytes(restored.len() as u64),
    );
    Ok(())
}

fn main() -> common::Result<()> {
    let args = Args::parse();
    match args.command {
        Command::Compress { input, out } => run_compress(&input, out),
        Command::Decompress { input, out } => run_decompress(&input, out),
    }
}
