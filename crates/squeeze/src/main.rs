//! squeeze — Huffman compress/decompress (scaffold).
//!
//! The real codec lands in Task 3; for now the subcommand surface compiles and
//! `--help` works.

use std::path::PathBuf;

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
        /// Output file (defaults derived from input).
        #[arg(short = 'o', long = "out")]
        out: Option<PathBuf>,
    },
    /// Decompress a `.huf` file.
    Decompress {
        /// Input file.
        input: PathBuf,
        /// Output file (defaults derived from input).
        #[arg(short = 'o', long = "out")]
        out: Option<PathBuf>,
    },
}

fn main() -> common::Result<()> {
    let _args = Args::parse();
    eprintln!("not yet implemented");
    Ok(())
}
