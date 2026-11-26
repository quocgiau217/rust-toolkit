//! Self-written Huffman codec (pure Rust, no external compression crates).
//!
//! # File format (`.huf`)
//!
//! All multi-byte integers are **little-endian**. Byte layout, in order:
//!
//! | Offset        | Size              | Field                                    |
//! |---------------|-------------------|------------------------------------------|
//! | 0             | 4 bytes           | magic `b"HUF1"`                          |
//! | 4             | 8 bytes (`u64`)   | original (uncompressed) length in bytes  |
//! | 12            | 2 bytes (`u16`)   | `num_symbols` = number of distinct bytes |
//! | 14            | `num_symbols` × 5 | symbol table entries                     |
//! | 14 + 5·N      | rest              | bit-packed Huffman code stream           |
//!
//! Each **symbol table entry** is 5 bytes: one byte value (`u8`) followed by its
//! frequency (`u32` LE). Entries are written in ascending byte-value order. The
//! frequencies are exactly the values used to build the tree, so the decoder can
//! rebuild a bit-for-bit identical tree (see tie-breaking below). Frequencies are
//! counted with saturating adds, so a byte appearing more than `u32::MAX` times is
//! capped — the encoder builds its tree from the same capped values it stores, so
//! encoder and decoder always agree.
//!
//! The code stream packs each byte's Huffman code **MSB-first**. The final byte is
//! zero-padded in its low bits. Padding is never mis-decoded because the decoder
//! stops after emitting exactly `original length` bytes, ignoring trailing bits.
//!
//! ## Tree construction (deterministic)
//!
//! Leaves are pushed into a min-heap in ascending byte order. Each node (leaf or
//! internal) gets a monotonically increasing `order` id. The heap pops the lowest
//! frequency first, breaking ties by the lowest `order`. Because the encoder and
//! decoder perform the identical sequence of pushes/pops from the identical symbol
//! table, they build the identical tree and assign the identical codes.
//!
//! ## Edge cases
//!
//! - **Empty input**: `original length = 0`, `num_symbols = 0`, empty code stream.
//!   The decoder emits nothing.
//! - **Single distinct symbol** (one-symbol alphabet): a lone leaf has no natural
//!   branch, so it is handled explicitly — the encoder assigns it the 1-bit code
//!   `0`, and the decoder, on seeing a single-leaf tree, simply emits that byte
//!   `original length` times without consuming the bit stream.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use anyhow::{bail, Context, Result};

/// Magic bytes identifying a squeeze/HUF1 compressed stream.
pub const MAGIC: &[u8; 4] = b"HUF1";

/// A node in the Huffman tree, stored in a flat arena (`Vec<Node>`).
enum Node {
    /// A leaf carrying a concrete byte value.
    Leaf(u8),
    /// An internal node referencing its two children by arena index (left, right).
    Internal(usize, usize),
}

/// A heap element ordered so that the smallest `(freq, order)` has highest
/// priority (`BinaryHeap` is a max-heap, so `Ord` is reversed below).
struct HeapEntry {
    freq: u64,
    order: u32,
    idx: usize,
}

impl PartialEq for HeapEntry {
    fn eq(&self, other: &Self) -> bool {
        self.freq == other.freq && self.order == other.order
    }
}
impl Eq for HeapEntry {}

impl Ord for HeapEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reversed: a *smaller* freq (then smaller order) is treated as "greater"
        // so that `BinaryHeap::pop` yields the minimum first. Ties break on the
        // lower `order` id, which makes tree construction deterministic.
        other
            .freq
            .cmp(&self.freq)
            .then_with(|| other.order.cmp(&self.order))
    }
}
impl PartialOrd for HeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Build a Huffman tree from a symbol table sorted ascending by byte value.
///
/// Returns the arena of nodes and the root index (`None` when there are no
/// symbols, i.e. empty input). The construction is deterministic for a given
/// symbol table, so the decoder reproduces the same tree.
fn build_tree(symbols: &[(u8, u32)]) -> (Vec<Node>, Option<usize>) {
    let mut nodes: Vec<Node> = Vec::with_capacity(symbols.len().saturating_mul(2));
    let mut heap: BinaryHeap<HeapEntry> = BinaryHeap::with_capacity(symbols.len());
    let mut order: u32 = 0;

    for &(byte, freq) in symbols {
        let idx = nodes.len();
        nodes.push(Node::Leaf(byte));
        heap.push(HeapEntry {
            freq: freq as u64,
            order,
            idx,
        });
        order += 1;
    }

    while heap.len() > 1 {
        // Two lowest-priority (smallest-frequency) subtrees become children.
        let a = heap.pop().expect("heap has >= 2 entries");
        let b = heap.pop().expect("heap has >= 2 entries");
        let idx = nodes.len();
        nodes.push(Node::Internal(a.idx, b.idx));
        heap.push(HeapEntry {
            freq: a.freq + b.freq, // sum is bounded by total length (<= u64::MAX)
            order,
            idx,
        });
        order += 1;
    }

    let root = heap.pop().map(|e| e.idx);
    (nodes, root)
}

/// Derive per-byte codes by walking the tree (left = `0`, right = `1`).
///
/// A single-leaf tree (one distinct symbol) is given the explicit 1-bit code `0`.
fn gen_codes(nodes: &[Node], root: Option<usize>) -> Vec<Option<Vec<bool>>> {
    let mut codes: Vec<Option<Vec<bool>>> = vec![None; 256];
    let Some(root) = root else {
        return codes;
    };

    // Iterative DFS carrying the path of bits from the root to each node.
    let mut stack: Vec<(usize, Vec<bool>)> = vec![(root, Vec::new())];
    while let Some((idx, path)) = stack.pop() {
        match &nodes[idx] {
            Node::Leaf(byte) => {
                // An empty path only happens for a single-leaf tree; give it `0`.
                let code = if path.is_empty() { vec![false] } else { path };
                codes[*byte as usize] = Some(code);
            }
            Node::Internal(left, right) => {
                let mut left_path = path.clone();
                left_path.push(false);
                let mut right_path = path;
                right_path.push(true);
                stack.push((*left, left_path));
                stack.push((*right, right_path));
            }
        }
    }
    codes
}

/// Packs individual bits MSB-first into a byte buffer.
struct BitWriter {
    out: Vec<u8>,
    current: u8,
    filled: u8,
}

impl BitWriter {
    fn new() -> Self {
        BitWriter {
            out: Vec::new(),
            current: 0,
            filled: 0,
        }
    }

    fn write_bit(&mut self, bit: bool) {
        self.current = (self.current << 1) | (bit as u8);
        self.filled += 1;
        if self.filled == 8 {
            self.out.push(self.current);
            self.current = 0;
            self.filled = 0;
        }
    }

    /// Flush the final partial byte (zero-padded in the low bits) and return bytes.
    fn finish(mut self) -> Vec<u8> {
        if self.filled > 0 {
            self.current <<= 8 - self.filled;
            self.out.push(self.current);
        }
        self.out
    }
}

/// Reads bits MSB-first from a byte slice.
struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: u8, // 0..8, counted from the most significant bit
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        BitReader {
            data,
            byte_pos: 0,
            bit_pos: 0,
        }
    }

    fn read_bit(&mut self) -> Option<bool> {
        if self.byte_pos >= self.data.len() {
            return None;
        }
        let byte = self.data[self.byte_pos];
        let bit = (byte >> (7 - self.bit_pos)) & 1;
        self.bit_pos += 1;
        if self.bit_pos == 8 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
        Some(bit == 1)
    }
}

/// Compress `input` into the `.huf` byte format documented at the top of this file.
pub fn compress(input: &[u8]) -> Vec<u8> {
    // 1. Count byte frequencies (saturating so a >u32::MAX run can't overflow).
    let mut counts = [0u32; 256];
    for &b in input {
        counts[b as usize] = counts[b as usize].saturating_add(1);
    }

    // 2. Collect present symbols in ascending byte order (deterministic input to
    //    the tree builder, matched exactly by the decoder).
    let symbols: Vec<(u8, u32)> = (0..256)
        .filter(|&i| counts[i] > 0)
        .map(|i| (i as u8, counts[i]))
        .collect();

    // 3. Build tree and derive codes.
    let (nodes, root) = build_tree(&symbols);
    let codes = gen_codes(&nodes, root);

    // 4. Write header.
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(input.len() as u64).to_le_bytes());
    out.extend_from_slice(&(symbols.len() as u16).to_le_bytes());
    for &(byte, freq) in &symbols {
        out.push(byte);
        out.extend_from_slice(&freq.to_le_bytes());
    }

    // 5. Pack the code stream MSB-first.
    let mut writer = BitWriter::new();
    for &b in input {
        let code = codes[b as usize]
            .as_ref()
            .expect("every present byte has a code");
        for &bit in code {
            writer.write_bit(bit);
        }
    }
    out.extend_from_slice(&writer.finish());
    out
}

/// Read a little-endian `u64` at `*pos`, advancing `pos`. Errors if out of range.
fn read_u64(data: &[u8], pos: &mut usize) -> Result<u64> {
    let end = *pos + 8;
    let bytes = data
        .get(*pos..end)
        .context("corrupt HUF1: truncated header (length)")?;
    *pos = end;
    Ok(u64::from_le_bytes(bytes.try_into().unwrap()))
}

/// Read a little-endian `u16` at `*pos`, advancing `pos`. Errors if out of range.
fn read_u16(data: &[u8], pos: &mut usize) -> Result<u16> {
    let end = *pos + 2;
    let bytes = data
        .get(*pos..end)
        .context("corrupt HUF1: truncated header (symbol count)")?;
    *pos = end;
    Ok(u16::from_le_bytes(bytes.try_into().unwrap()))
}

/// Read a little-endian `u32` at `*pos`, advancing `pos`. Errors if out of range.
fn read_u32(data: &[u8], pos: &mut usize) -> Result<u32> {
    let end = *pos + 4;
    let bytes = data
        .get(*pos..end)
        .context("corrupt HUF1: truncated symbol table")?;
    *pos = end;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

/// Decompress a `.huf` byte stream back to the exact original bytes.
///
/// Errors on a missing/incorrect magic or a truncated/corrupt stream.
pub fn decompress(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < 4 || &data[..4] != MAGIC {
        bail!("not a HUF1-compressed file (bad magic)");
    }

    let mut pos = 4;
    let orig_len = read_u64(data, &mut pos)?;
    let num_symbols = read_u16(data, &mut pos)? as usize;

    let mut symbols: Vec<(u8, u32)> = Vec::with_capacity(num_symbols);
    for _ in 0..num_symbols {
        let byte = *data
            .get(pos)
            .context("corrupt HUF1: truncated symbol table")?;
        pos += 1;
        let freq = read_u32(data, &mut pos)?;
        symbols.push((byte, freq));
    }

    if orig_len == 0 {
        return Ok(Vec::new());
    }

    // Every encoded byte costs at least one bit (the single-symbol case writes
    // code `0` per byte too), so a valid stream can never claim more bytes than
    // it has bits. Reject before allocating, so a corrupt/hostile header can't
    // trigger a huge allocation.
    let stream_bits = (data.len() - pos) as u64 * 8;
    if orig_len > stream_bits {
        bail!(
            "corrupt HUF1: header claims {orig_len} bytes but stream has only {stream_bits} bits"
        );
    }
    let mut out = Vec::with_capacity(orig_len as usize);

    let (nodes, root) = build_tree(&symbols);
    let root = root.context("corrupt HUF1: non-zero length but no symbols")?;

    // Single-symbol alphabet: no branch to walk, emit the byte `orig_len` times.
    if let Node::Leaf(byte) = &nodes[root] {
        out.resize(orig_len as usize, *byte);
        return Ok(out);
    }

    // Walk the tree bit-by-bit, emitting a byte at each leaf, until we have
    // produced exactly `orig_len` bytes. Trailing padding bits are ignored.
    let mut reader = BitReader::new(&data[pos..]);
    let mut cursor = root;
    while (out.len() as u64) < orig_len {
        let bit = reader
            .read_bit()
            .context("corrupt HUF1: code stream ended before all bytes decoded")?;
        cursor = match &nodes[cursor] {
            Node::Internal(left, right) => {
                if bit {
                    *right
                } else {
                    *left
                }
            }
            Node::Leaf(_) => unreachable!("cursor is reset to an internal root"),
        };
        if let Node::Leaf(byte) = &nodes[cursor] {
            out.push(*byte);
            cursor = root;
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round-trip helper: assert `decompress(compress(x)) == x`.
    fn assert_round_trip(data: &[u8]) {
        let compressed = compress(data);
        // Every compressed stream starts with the magic.
        assert_eq!(&compressed[..4], MAGIC, "missing magic");
        let restored = decompress(&compressed).expect("decompress must succeed");
        assert_eq!(restored, data, "round-trip mismatch (len {})", data.len());
    }

    #[test]
    fn empty_input() {
        assert_round_trip(&[]);
    }

    #[test]
    fn single_byte_total() {
        assert_round_trip(&[0x42]);
        assert_round_trip(&[0x00]);
        assert_round_trip(&[0xFF]);
    }

    #[test]
    fn single_symbol_repeated() {
        // One distinct byte repeated — the explicit one-symbol-alphabet case.
        assert_round_trip(&[b'A'; 1]);
        assert_round_trip(&[b'A'; 2]);
        assert_round_trip(&vec![0u8; 1000]);
        assert_round_trip(&vec![0xAB; 65_537]);
    }

    #[test]
    fn two_symbols() {
        assert_round_trip(b"ababababab");
        assert_round_trip(b"aaaaaaaaab");
    }

    #[test]
    fn text_input() {
        let text = b"the quick brown fox jumps over the lazy dog. \
                     THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG. 0123456789!";
        assert_round_trip(text);
    }

    #[test]
    fn dominated_by_one_symbol() {
        // One symbol dominates, a few rare others — lopsided tree.
        let mut data = vec![b'x'; 10_000];
        data.push(b'y');
        data.push(b'z');
        data.push(b'y');
        assert_round_trip(&data);
    }

    #[test]
    fn all_256_byte_values() {
        // Every possible byte value present, each at least once.
        let data: Vec<u8> = (0..=255u8).cycle().take(256 * 7).collect();
        assert_round_trip(&data);
    }

    /// A tiny self-contained LCG (no external deps) for pseudo-random bytes.
    fn lcg_bytes(seed: u64, n: usize) -> Vec<u8> {
        let mut state = seed;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            // Numerical Recipes LCG constants.
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            out.push((state >> 33) as u8);
        }
        out
    }

    #[test]
    fn pseudo_random_data() {
        // Incompressible-ish data across several sizes and seeds must still
        // round-trip exactly (even if the output is larger than the input).
        for &seed in &[1u64, 42, 99, 123_456_789] {
            for &n in &[1usize, 2, 7, 100, 4096, 50_000] {
                assert_round_trip(&lcg_bytes(seed, n));
            }
        }
    }

    #[test]
    fn decompress_rejects_bad_magic() {
        assert!(decompress(b"").is_err());
        assert!(decompress(b"NOPE............").is_err());
        assert!(decompress(b"HUF0............").is_err());
    }

    #[test]
    fn decompress_rejects_truncated_header() {
        // Valid magic but not enough bytes for the length field.
        assert!(decompress(b"HUF1").is_err());
        assert!(decompress(b"HUF1\x00\x00").is_err());
    }

    #[test]
    fn decompress_rejects_huge_claimed_length() {
        // Valid header shape, single symbol, but claims far more bytes than the
        // (empty) stream could encode. Must error, not allocate/abort.
        let mut bogus = Vec::new();
        bogus.extend_from_slice(MAGIC);
        bogus.extend_from_slice(&(1u64 << 60).to_le_bytes());
        bogus.extend_from_slice(&1u16.to_le_bytes());
        bogus.push(b'A');
        bogus.extend_from_slice(&5u32.to_le_bytes());
        assert!(decompress(&bogus).is_err());
    }

    #[test]
    fn incompressible_still_round_trips_even_if_larger() {
        let data = lcg_bytes(7, 1000);
        let compressed = compress(&data);
        let restored = decompress(&compressed).unwrap();
        assert_eq!(restored, data);
        // Not asserting a size reduction: random data legitimately grows.
    }
}
