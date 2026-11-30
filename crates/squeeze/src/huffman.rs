//! Self-written Huffman codec (pure Rust, no external compression crates).
//!
//! [`compress_stream`] / [`decompress_stream`] work in constant memory:
//! compression reads the input twice (count, rewind, encode), so files larger
//! than RAM work. [`compress`] / [`decompress`] are in-memory wrappers.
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
//!   `0`, and the decoder, on seeing a single-leaf tree, emits that byte once
//!   per bit read. Consuming the bits (rather than ignoring them) bounds the
//!   output by the stream size, so a corrupt header can't make it write forever.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::io::{self, Read, Seek, SeekFrom, Write};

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

/// I/O chunk size for both passes and for the bit reader/writer buffers.
const CHUNK: usize = 64 * 1024;

/// Byte counts reported by the streaming functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Bytes read from the input.
    pub input_bytes: u64,
    /// Bytes written to the output.
    pub output_bytes: u64,
}

/// Call `f` on each chunk of `r` until EOF (retrying on `Interrupted`).
fn for_each_chunk<R: Read>(
    r: &mut R,
    mut f: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        f(&buf[..n])?;
    }
}

/// Packs individual bits MSB-first, flushing whole chunks to `W`.
struct BitWriter<W: Write> {
    inner: W,
    buf: Vec<u8>,
    current: u8,
    filled: u8,
    written: u64,
}

impl<W: Write> BitWriter<W> {
    fn new(inner: W) -> Self {
        BitWriter {
            inner,
            buf: Vec::with_capacity(CHUNK),
            current: 0,
            filled: 0,
            written: 0,
        }
    }

    fn write_bit(&mut self, bit: bool) -> io::Result<()> {
        self.current = (self.current << 1) | (bit as u8);
        self.filled += 1;
        if self.filled == 8 {
            self.buf.push(self.current);
            self.current = 0;
            self.filled = 0;
            if self.buf.len() == CHUNK {
                self.flush_buf()?;
            }
        }
        Ok(())
    }

    fn flush_buf(&mut self) -> io::Result<()> {
        self.inner.write_all(&self.buf)?;
        self.written += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }

    /// Flush the final partial byte (zero-padded in the low bits); returns the
    /// number of stream bytes written.
    fn finish(mut self) -> io::Result<u64> {
        if self.filled > 0 {
            self.buf.push(self.current << (8 - self.filled));
        }
        self.flush_buf()?;
        self.inner.flush()?;
        Ok(self.written)
    }
}

/// Reads bits MSB-first from `R` through a chunk buffer.
struct BitReader<R: Read> {
    inner: R,
    buf: Vec<u8>,
    len: usize,
    byte_pos: usize,
    bit_pos: u8, // 0..8, counted from the most significant bit
    consumed: u64,
}

impl<R: Read> BitReader<R> {
    fn new(inner: R) -> Self {
        BitReader {
            inner,
            buf: vec![0u8; CHUNK],
            len: 0,
            byte_pos: 0,
            bit_pos: 0,
            consumed: 0,
        }
    }

    /// Next bit, `Ok(None)` at end of stream.
    fn read_bit(&mut self) -> io::Result<Option<bool>> {
        if self.byte_pos >= self.len {
            loop {
                match self.inner.read(&mut self.buf) {
                    Ok(0) => return Ok(None),
                    Ok(n) => {
                        self.len = n;
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
            self.byte_pos = 0;
            self.consumed += self.len as u64;
        }
        let bit = (self.buf[self.byte_pos] >> (7 - self.bit_pos)) & 1;
        self.bit_pos += 1;
        if self.bit_pos == 8 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
        Ok(Some(bit == 1))
    }

    /// Stream bytes touched so far (a partly read byte counts).
    fn bytes_used(&self) -> u64 {
        let unread = (self.len - self.byte_pos) as u64;
        self.consumed - unread + u64::from(self.bit_pos > 0)
    }
}

/// Compress `input` into `output` in the `.huf` format, in two passes over the
/// input (count frequencies, rewind, encode) so memory use is constant.
///
/// The input is read from its current position to EOF. If it changes between
/// the two passes the call fails instead of writing a corrupt stream.
pub fn compress_stream<R: Read + Seek, W: Write>(input: &mut R, output: W) -> io::Result<Stats> {
    let start = input.stream_position()?;

    // Pass 1: count byte frequencies (saturating so a >u32::MAX run can't
    // overflow; the tree is built from the same capped values we store).
    let mut counts = [0u32; 256];
    let mut len: u64 = 0;
    for_each_chunk(input, |chunk| {
        len += chunk.len() as u64;
        for &b in chunk {
            counts[b as usize] = counts[b as usize].saturating_add(1);
        }
        Ok(())
    })?;

    // Present symbols in ascending byte order (the decoder rebuilds the same
    // tree from this exact table).
    let symbols: Vec<(u8, u32)> = (0..256)
        .filter(|&i| counts[i] > 0)
        .map(|i| (i as u8, counts[i]))
        .collect();
    let (nodes, root) = build_tree(&symbols);
    let codes = gen_codes(&nodes, root);

    // Header.
    let mut header = Vec::with_capacity(14 + 5 * symbols.len());
    header.extend_from_slice(MAGIC);
    header.extend_from_slice(&len.to_le_bytes());
    header.extend_from_slice(&(symbols.len() as u16).to_le_bytes());
    for &(byte, freq) in &symbols {
        header.push(byte);
        header.extend_from_slice(&freq.to_le_bytes());
    }
    let mut writer = BitWriter::new(output);
    writer.inner.write_all(&header)?;

    // Pass 2: rewind and pack the code stream MSB-first.
    input.seek(SeekFrom::Start(start))?;
    let changed = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "input changed while compressing",
        )
    };
    let mut seen: u64 = 0;
    for_each_chunk(input, |chunk| {
        seen += chunk.len() as u64;
        if seen > len {
            return Err(changed());
        }
        for &b in chunk {
            let code = codes[b as usize].as_ref().ok_or_else(changed)?;
            for &bit in code {
                writer.write_bit(bit)?;
            }
        }
        Ok(())
    })?;
    if seen != len {
        return Err(changed());
    }

    let stream = writer.finish()?;
    Ok(Stats {
        input_bytes: len,
        output_bytes: header.len() as u64 + stream,
    })
}

/// `read_exact`, turning a short read into a "corrupt HUF1" error.
fn read_field<R: Read>(r: &mut R, buf: &mut [u8], what: &str) -> Result<()> {
    match r.read_exact(buf) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
            bail!("corrupt HUF1: truncated {what}")
        }
        Err(e) => Err(e).context("reading compressed input"),
    }
}

/// Decompress a `.huf` stream from `input` into `output`, streaming with
/// constant memory. Bytes after the end of the code stream are ignored.
///
/// Errors on a missing/incorrect magic or a truncated/corrupt stream; output
/// already written before the error is left to the caller to discard.
pub fn decompress_stream<R: Read, W: Write>(mut input: R, output: W) -> Result<Stats> {
    let mut magic = [0u8; 4];
    match input.read_exact(&mut magic) {
        Ok(()) if &magic == MAGIC => {}
        Ok(()) => bail!("not a HUF1-compressed file (bad magic)"),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
            bail!("not a HUF1-compressed file (bad magic)")
        }
        Err(e) => return Err(e).context("reading compressed input"),
    }

    let mut b8 = [0u8; 8];
    read_field(&mut input, &mut b8, "header (length)")?;
    let orig_len = u64::from_le_bytes(b8);
    let mut b2 = [0u8; 2];
    read_field(&mut input, &mut b2, "header (symbol count)")?;
    let num_symbols = u16::from_le_bytes(b2) as usize;
    if num_symbols > 256 {
        bail!("corrupt HUF1: {num_symbols} symbols (at most 256)");
    }

    let mut symbols: Vec<(u8, u32)> = Vec::with_capacity(num_symbols);
    let mut entry = [0u8; 5];
    for _ in 0..num_symbols {
        read_field(&mut input, &mut entry, "symbol table")?;
        let freq = u32::from_le_bytes(entry[1..].try_into().unwrap());
        symbols.push((entry[0], freq));
    }
    let header_len = 14 + 5 * num_symbols as u64;

    let mut out = io::BufWriter::with_capacity(CHUNK, output);
    if orig_len == 0 {
        out.flush()?;
        return Ok(Stats {
            input_bytes: header_len,
            output_bytes: 0,
        });
    }

    let (nodes, root) = build_tree(&symbols);
    let root = root.context("corrupt HUF1: non-zero length but no symbols")?;

    // Walk the tree bit by bit, emitting a byte at each leaf, until exactly
    // `orig_len` bytes are out. A single-leaf tree (one-symbol alphabet) costs
    // one bit per byte too, so a header claiming more bytes than the stream
    // holds always runs out of bits instead of writing forever.
    let mut reader = BitReader::new(input);
    let ended = || anyhow::anyhow!("corrupt HUF1: code stream ended before all bytes decoded");
    let mut written: u64 = 0;
    while written < orig_len {
        let mut cursor = root;
        let byte = loop {
            let bit = reader.read_bit()?.ok_or_else(ended)?;
            if let Node::Internal(left, right) = &nodes[cursor] {
                cursor = if bit { *right } else { *left };
            }
            // A single-leaf root stays put: its one bit is the whole code.
            if let Node::Leaf(byte) = &nodes[cursor] {
                break *byte;
            }
        };
        out.write_all(&[byte])?;
        written += 1;
    }
    out.flush()?;

    Ok(Stats {
        input_bytes: header_len + reader.bytes_used(),
        output_bytes: written,
    })
}

/// Compress `input` into the `.huf` byte format documented at the top of this file.
pub fn compress(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    compress_stream(&mut io::Cursor::new(input), &mut out)
        .expect("in-memory compression cannot fail");
    out
}

/// Decompress a `.huf` byte stream back to the exact original bytes.
///
/// Errors on a missing/incorrect magic or a truncated/corrupt stream.
pub fn decompress(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    decompress_stream(data, &mut out)?;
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
    fn stream_round_trip_matches_in_memory_and_reports_sizes() {
        // Larger than one I/O chunk so buffer refills are exercised.
        let mut data = lcg_bytes(5, CHUNK * 3 + 17);
        data.extend(std::iter::repeat_n(b'e', CHUNK));
        let mut packed = Vec::new();
        let stats = compress_stream(&mut io::Cursor::new(&data), &mut packed).unwrap();
        assert_eq!(packed, compress(&data), "stream and slice APIs must agree");
        assert_eq!(stats.input_bytes, data.len() as u64);
        assert_eq!(stats.output_bytes, packed.len() as u64);

        // Trailing bytes after the stream are ignored and not counted.
        let mut with_tail = packed.clone();
        with_tail.extend_from_slice(b"TRAILING");
        let mut restored = Vec::new();
        let stats = decompress_stream(&with_tail[..], &mut restored).unwrap();
        assert_eq!(restored, data);
        assert_eq!(stats.output_bytes, data.len() as u64);
        assert!(stats.input_bytes <= with_tail.len() as u64);
        assert!(stats.input_bytes >= packed.len() as u64 - 1);
    }

    #[test]
    fn compress_stream_starts_at_current_position() {
        let mut cur = io::Cursor::new(b"skipHELLO".to_vec());
        cur.set_position(4);
        let mut packed = Vec::new();
        compress_stream(&mut cur, &mut packed).unwrap();
        assert_eq!(decompress(&packed).unwrap(), b"HELLO");
    }

    #[test]
    fn truncated_stream_is_an_error() {
        let packed = compress(b"some text that needs more than one byte of code");
        assert!(decompress(&packed[..packed.len() - 2]).is_err());
        // Single-symbol stream cut short: bits run out, no endless output.
        let single = compress(&[b'z'; 100]);
        let err = decompress(&single[..single.len() - 5]).unwrap_err();
        assert!(err.to_string().contains("ended before"), "{err}");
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
