//! squeeze — a self-written Huffman compressor/decompressor.
//!
//! Subcommands:
//! - `compress <input> [-o <output>]`   (default output: `<input>.huf`)
//! - `decompress <input> [-o <output>]` (default output: strip `.huf`, else `<input>.out`)
//!
//! The on-disk format is documented in [`squeeze::huffman`].

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter};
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

/// Open `input` for reading and create `output`, refusing to clobber the input.
fn open_pair(input: &Path, output: &Path) -> common::Result<(File, File)> {
    let src =
        File::open(input).with_context(|| format!("reading input file {}", input.display()))?;
    if let (Ok(a), Ok(b)) = (input.canonicalize(), output.canonicalize()) {
        if a == b {
            anyhow::bail!("output {} is the input file", output.display());
        }
    }
    let dst = File::create(output)
        .with_context(|| format!("writing output file {}", output.display()))?;
    Ok((src, dst))
}

/// Pass `res` through; on error delete the half-written `output` so no corrupt
/// file is left behind.
fn or_remove<T>(output: &Path, res: common::Result<T>) -> common::Result<T> {
    if res.is_err() {
        let _ = fs::remove_file(output);
    }
    res
}

fn run_compress(input: &Path, out: Option<PathBuf>) -> common::Result<()> {
    let output = out.unwrap_or_else(|| default_compress_out(input));
    let (src, dst) = open_pair(input, &output)?;

    // Two streaming passes over the file: memory use stays constant.
    let stats = or_remove(
        &output,
        squeeze::compress_stream(&mut BufReader::new(src), BufWriter::new(dst))
            .with_context(|| format!("compressing {}", input.display())),
    )?;

    let orig = stats.input_bytes;
    let comp = stats.output_bytes;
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
    let output = out.unwrap_or_else(|| default_decompress_out(input));
    let (src, dst) = open_pair(input, &output)?;

    let stats = or_remove(
        &output,
        squeeze::decompress_stream(BufReader::new(src), BufWriter::new(dst))
            .with_context(|| format!("decompressing {}", input.display())),
    )?;

    println!(
        "decompressed {} ({}) -> {} ({})",
        input.display(),
        common::human_bytes(stats.input_bytes),
        output.display(),
        common::human_bytes(stats.output_bytes),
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
