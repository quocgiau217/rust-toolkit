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
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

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

/// A Huffman code: the low `len` bits of `bits`, sent MSB-first. `len == 0`
/// means the byte does not occur.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Code {
    bits: u64,
    len: u8,
}

/// Derive per-byte codes by walking the tree (left = `0`, right = `1`).
///
/// A single-leaf tree (one distinct symbol) is given the explicit 1-bit code `0`.
///
/// Codes fit in 64 bits: a leaf at depth `d` needs a total frequency of at
/// least Fibonacci(d + 2), and the total is below 256 × 2³² < Fib(61), so
/// `d ≤ 58`.
fn gen_codes(nodes: &[Node], root: Option<usize>) -> [Code; 256] {
    let mut codes = [Code::default(); 256];
    let Some(root) = root else {
        return codes;
    };

    // Iterative DFS carrying the path of bits from the root to each node.
    let mut stack: Vec<(usize, Code)> = vec![(root, Code::default())];
    while let Some((idx, path)) = stack.pop() {
        match &nodes[idx] {
            Node::Leaf(byte) => {
                // An empty path only happens for a single-leaf tree; give it `0`.
                let code = if path.len == 0 {
                    Code { bits: 0, len: 1 }
                } else {
                    path
                };
                codes[*byte as usize] = code;
            }
            Node::Internal(left, right) => {
                assert!(path.len < 64, "Huffman code longer than 64 bits");
                let next = |bit: u64| Code {
                    bits: (path.bits << 1) | bit,
                    len: path.len + 1,
                };
                stack.push((*left, next(0)));
                stack.push((*right, next(1)));
            }
        }
    }
    codes
}

/// I/O chunk size for both passes and for the bit reader/writer buffers.
const CHUNK: usize = 64 * 1024;

/// Bits looked up at once by the decoder's table (4096 entries).
const TABLE_BITS: u32 = 12;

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

/// Packs whole codes MSB-first through a 128-bit accumulator, flushing
/// complete chunks to `W`.
struct BitWriter<W: Write> {
    inner: W,
    buf: Vec<u8>,
    acc: u128,
    nbits: u32, // pending bits in the low end of `acc` (< 8 between calls)
    written: u64,
}

impl<W: Write> BitWriter<W> {
    fn new(inner: W) -> Self {
        BitWriter {
            inner,
            buf: Vec::with_capacity(CHUNK + 16),
            acc: 0,
            nbits: 0,
            written: 0,
        }
    }

    /// Append one code (≤ 64 bits; with < 8 pending this never overflows).
    #[inline]
    fn put(&mut self, code: Code) -> io::Result<()> {
        self.acc = (self.acc << code.len) | u128::from(code.bits);
        self.nbits += u32::from(code.len);
        while self.nbits >= 8 {
            self.nbits -= 8;
            self.buf.push((self.acc >> self.nbits) as u8);
        }
        if self.buf.len() >= CHUNK {
            self.flush_buf()?;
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
        if self.nbits > 0 {
            self.buf.push((self.acc << (8 - self.nbits)) as u8);
        }
        self.flush_buf()?;
        self.inner.flush()?;
        Ok(self.written)
    }
}

/// Reads bits MSB-first from `R` through a chunk buffer and a 64-bit
/// accumulator, so the decoder can peek several bits at once.
struct BitReader<R: Read> {
    inner: R,
    buf: Vec<u8>,
    len: usize,
    pos: usize,
    acc: u64,
    nbits: u32,  // valid bits in the low end of `acc`
    pulled: u64, // stream bytes moved into `acc` so far
}

impl<R: Read> BitReader<R> {
    fn new(inner: R) -> Self {
        BitReader {
            inner,
            buf: vec![0u8; CHUNK],
            len: 0,
            pos: 0,
            acc: 0,
            nbits: 0,
            pulled: 0,
        }
    }

    /// Top up `acc` to at least 57 bits, or as many as the stream has left.
    #[inline]
    fn refill(&mut self) -> io::Result<()> {
        while self.nbits <= 56 {
            if self.pos == self.len {
                match self.inner.read(&mut self.buf) {
                    Ok(0) => return Ok(()),
                    Ok(n) => {
                        self.len = n;
                        self.pos = 0;
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                }
            }
            self.acc = (self.acc << 8) | u64::from(self.buf[self.pos]);
            self.pos += 1;
            self.nbits += 8;
            self.pulled += 1;
        }
        Ok(())
    }

    /// The next `k` bits (zero-padded past the end of the stream).
    #[inline]
    fn peek(&self, k: u32) -> usize {
        let mask = (1u64 << k) - 1;
        let v = if self.nbits >= k {
            self.acc >> (self.nbits - k)
        } else {
            self.acc << (k - self.nbits)
        };
        (v & mask) as usize
    }

    /// Take one bit; the caller ensures `nbits > 0`.
    #[inline]
    fn take_bit(&mut self) -> bool {
        self.nbits -= 1;
        (self.acc >> self.nbits) & 1 == 1
    }

    /// Stream bytes touched so far (a partly read byte counts).
    fn bytes_used(&self) -> u64 {
        self.pulled - u64::from(self.nbits / 8)
    }
}

/// One decoder table slot: the node reached after reading `bits` bits of a
/// `TABLE_BITS`-bit prefix (a leaf, or an internal node for codes longer
/// than the table).
#[derive(Clone, Copy)]
struct Slot {
    node: u32,
    bits: u8,
}

/// For every `TABLE_BITS`-bit prefix, walk the tree as far as the prefix (or
/// the first leaf) goes. A single-leaf root maps every prefix to itself with
/// its 1-bit code.
fn build_table(nodes: &[Node], root: usize) -> Vec<Slot> {
    (0..1usize << TABLE_BITS)
        .map(|prefix| {
            if let Node::Leaf(_) = nodes[root] {
                return Slot {
                    node: root as u32,
                    bits: 1,
                };
            }
            let mut node = root;
            let mut used = 0;
            while let Node::Internal(left, right) = nodes[node] {
                if used == TABLE_BITS {
                    break;
                }
                let bit = (prefix >> (TABLE_BITS - 1 - used)) & 1;
                node = if bit == 1 { right } else { left };
                used += 1;
            }
            Slot {
                node: node as u32,
                bits: used as u8,
            }
        })
        .collect()
}

/// Compress `input` into `output` in the `.huf` format, in two passes over the
/// input (count frequencies, rewind, encode) so memory use is constant.
///
/// The input is read from its current position to EOF. If it changes between
/// the two passes the call fails instead of writing a corrupt stream.
pub fn compress_stream<R: Read + Seek, W: Write>(input: &mut R, output: W) -> io::Result<Stats> {
    compress_stream_inner(input, output, &|| false)
}

/// Compress a stream while periodically observing a cooperative cancel flag.
pub fn compress_stream_cancellable<R: Read + Seek, W: Write>(
    input: &mut R,
    output: W,
    cancelled: &AtomicBool,
) -> io::Result<Stats> {
    compress_stream_inner(input, output, &|| cancelled.load(AtomicOrdering::Relaxed))
}

fn compress_stream_inner<R: Read + Seek, W: Write>(
    input: &mut R,
    output: W,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Stats> {
    let start = input.stream_position()?;

    // Pass 1: count byte frequencies (saturating so a >u32::MAX run can't
    // overflow; the tree is built from the same capped values we store).
    let mut counts = [0u32; 256];
    let mut len: u64 = 0;
    for_each_chunk(input, |chunk| {
        if cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "operation cancelled",
            ));
        }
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
        if cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "operation cancelled",
            ));
        }
        seen += chunk.len() as u64;
        if seen > len {
            return Err(changed());
        }
        for &b in chunk {
            let code = codes[b as usize];
            if code.len == 0 {
                return Err(changed());
            }
            writer.put(code)?;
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
    decompress_stream_inner(&mut input, output, &|| false)
}

/// Decompress a stream while periodically observing a cooperative cancel flag.
pub fn decompress_stream_cancellable<R: Read, W: Write>(
    mut input: R,
    output: W,
    cancelled: &AtomicBool,
) -> Result<Stats> {
    decompress_stream_inner(&mut input, output, &|| {
        cancelled.load(AtomicOrdering::Relaxed)
    })
}

fn decompress_stream_inner<R: Read, W: Write>(
    input: &mut R,
    output: W,
    cancelled: &dyn Fn() -> bool,
) -> Result<Stats> {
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
    read_field(input, &mut b8, "header (length)")?;
    let orig_len = u64::from_le_bytes(b8);
    let mut b2 = [0u8; 2];
    read_field(input, &mut b2, "header (symbol count)")?;
    let num_symbols = u16::from_le_bytes(b2) as usize;
    if num_symbols > 256 {
        bail!("corrupt HUF1: {num_symbols} symbols (at most 256)");
    }

    let mut symbols: Vec<(u8, u32)> = Vec::with_capacity(num_symbols);
    let mut seen = [false; 256];
    let mut entry = [0u8; 5];
    for _ in 0..num_symbols {
        read_field(input, &mut entry, "symbol table")?;
        let byte = entry[0];
        let freq = u32::from_le_bytes(entry[1..].try_into().unwrap());
        if freq == 0 {
            bail!("corrupt HUF1: symbol frequency must be non-zero");
        }
        if seen[byte as usize] {
            bail!("corrupt HUF1: duplicate symbol in table");
        }
        seen[byte as usize] = true;
        symbols.push((byte, freq));
    }
    if (orig_len == 0) != symbols.is_empty() {
        bail!("corrupt HUF1: empty input and symbol table disagree");
    }
    let stored_total: u64 = symbols.iter().map(|(_, freq)| u64::from(*freq)).sum();
    if stored_total > orig_len {
        bail!("corrupt HUF1: symbol frequencies exceed original length");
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

    // Decode up to 12 bits at once. Short Huffman codes finish in one table
    // lookup; longer ones continue walking from the internal node at depth 12.
    // A one-symbol tree consumes one bit per output byte, so a corrupt length
    // can never make the decoder write indefinitely.
    let mut reader = BitReader::new(input);
    let table = build_table(&nodes, root);
    let ended = || anyhow::anyhow!("corrupt HUF1: code stream ended before all bytes decoded");
    let mut written: u64 = 0;
    let mut out_buf = Vec::with_capacity(CHUNK);
    while written < orig_len {
        if cancelled() {
            bail!("operation cancelled");
        }
        reader.refill()?;
        let (mut cursor, byte) = if reader.nbits >= TABLE_BITS {
            let slot = table[reader.peek(TABLE_BITS)];
            for _ in 0..slot.bits {
                reader.take_bit();
            }
            let cursor = slot.node as usize;
            match nodes[cursor] {
                Node::Leaf(byte) => (root, Some(byte)),
                Node::Internal(_, _) => (cursor, None),
            }
        } else {
            (root, None)
        };

        let byte = if let Some(byte) = byte {
            byte
        } else {
            loop {
                if reader.nbits == 0 {
                    reader.refill()?;
                    if reader.nbits == 0 {
                        return Err(ended());
                    }
                }
                let bit = reader.take_bit();
                if let Node::Internal(left, right) = nodes[cursor] {
                    cursor = if bit { right } else { left };
                }
                if let Node::Leaf(byte) = nodes[cursor] {
                    break byte;
                }
            }
        };
        out_buf.push(byte);
        written += 1;
        if out_buf.len() == CHUNK {
            out.write_all(&out_buf)?;
            out_buf.clear();
        }
    }
    out.write_all(&out_buf)?;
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
    fn decompress_rejects_invalid_symbol_tables() {
        fn header(original: u64, symbols: &[(u8, u32)]) -> Vec<u8> {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(MAGIC);
            bytes.extend_from_slice(&original.to_le_bytes());
            bytes.extend_from_slice(&(symbols.len() as u16).to_le_bytes());
            for (byte, freq) in symbols {
                bytes.push(*byte);
                bytes.extend_from_slice(&freq.to_le_bytes());
            }
            bytes
        }
        assert!(
            decompress(&header(0, &[(b'a', 1)])).is_err(),
            "empty stream with symbols"
        );
        assert!(
            decompress(&header(1, &[(b'a', 0)])).is_err(),
            "zero frequency"
        );
        assert!(
            decompress(&header(2, &[(b'a', 1), (b'a', 1)])).is_err(),
            "duplicate symbol"
        );
        assert!(
            decompress(&header(1, &[(b'a', 2)])).is_err(),
            "frequency exceeds length"
        );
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
    fn large_stream_round_trip() {
        let data = lcg_bytes(0x00D3_C0DE, 8 * 1024 * 1024 + 123);
        let mut packed = Vec::new();
        compress_stream(&mut io::Cursor::new(&data), &mut packed).unwrap();
        let mut restored = Vec::new();
        decompress_stream(&packed[..], &mut restored).unwrap();
        assert_eq!(restored, data);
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
