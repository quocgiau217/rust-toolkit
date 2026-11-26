//! squeeze library — a self-written Huffman codec.
//!
//! The on-disk format is documented in [`huffman`].

pub mod huffman;

pub use huffman::{compress, decompress};
