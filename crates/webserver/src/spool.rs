//! Disk spooling for large request/response bodies, so `/api/squeeze/*` runs in
//! constant memory: the upload is streamed to a temp file, the codec streams
//! file → file, and the result is streamed back from disk.
//!
//! Temp files live in `<system temp>/rust-toolkit-webserver/` and are removed
//! by [`TempPath`] on drop; the response file is opened so that the OS deletes
//! it when the last handle closes (after the download finishes or is aborted).

use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::{Body, Bytes};
use futures_util::{stream, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::AppError;

/// Chunk size for streaming the response back.
const CHUNK: usize = 64 * 1024;

/// A temp file path that is deleted (best effort) when dropped.
#[derive(Debug)]
pub struct TempPath(PathBuf);

impl TempPath {
    /// A fresh, unique path; the file itself is not created.
    pub fn new(tag: &str) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join("rust-toolkit-webserver");
        std::fs::create_dir_all(&dir)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Ok(TempPath(
            dir.join(format!("{}-{n}-{tag}.tmp", std::process::id())),
        ))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Stream `body` into a new file at `dst`, failing with 413 once more than
/// `limit` bytes arrive. Returns the number of bytes written.
pub async fn spool_body(body: Body, dst: &Path, limit: u64) -> Result<u64, AppError> {
    let mut file = tokio::fs::File::create(dst)
        .await
        .map_err(|e| AppError::Internal(format!("creating temp file: {e}")))?;
    let mut data = body.into_data_stream();
    let mut total: u64 = 0;
    while let Some(chunk) = data.next().await {
        let chunk =
            chunk.map_err(|e| AppError::BadRequest(format!("reading request body: {e}")))?;
        total += chunk.len() as u64;
        if total > limit {
            return Err(AppError::PayloadTooLarge(format!(
                "File quá lớn: tối đa {} cho mỗi lần nén/giải nén.",
                common::human_bytes(limit)
            )));
        }
        file.write_all(&chunk)
            .await
            .map_err(|e| AppError::Internal(format!("writing temp file: {e}")))?;
    }
    file.flush()
        .await
        .map_err(|e| AppError::Internal(format!("writing temp file: {e}")))?;
    Ok(total)
}

/// Open `path` for reading such that the file disappears once the returned
/// handle is closed (Windows: `FILE_FLAG_DELETE_ON_CLOSE`; Unix: unlinked
/// right after opening).
fn open_self_deleting(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const GENERIC_READ: u32 = 0x8000_0000;
        const DELETE: u32 = 0x0001_0000;
        const FILE_SHARE_READ_DELETE: u32 = 0x1 | 0x4;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
        std::fs::OpenOptions::new()
            .access_mode(GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ_DELETE)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .open(path)
    }
    #[cfg(not(windows))]
    {
        let file = File::open(path)?;
        std::fs::remove_file(path)?;
        Ok(file)
    }
}

/// A response body that streams the file at `path` and deletes it afterwards
/// (also when the client disconnects mid-download).
pub fn file_body(path: &Path) -> io::Result<Body> {
    let file = tokio::fs::File::from_std(open_self_deleting(path)?);
    let chunks = stream::unfold(Some(file), |state| async move {
        let mut file = state?;
        let mut buf = vec![0u8; CHUNK];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<_, io::Error>(Bytes::from(buf)), Some(file)))
            }
            Err(e) => Some((Err(e), None)),
        }
    });
    Ok(Body::from_stream(chunks))
}

/// A `Write` sink that checks the bytes written equal the contents of a file,
/// without buffering either side.
pub struct CompareWriter {
    expected: BufReader<File>,
    scratch: Vec<u8>,
    equal: bool,
}

impl CompareWriter {
    pub fn new(expected: File) -> Self {
        CompareWriter {
            expected: BufReader::with_capacity(CHUNK, expected),
            scratch: Vec::new(),
            equal: true,
        }
    }

    /// True when everything written matched and the expected file is fully
    /// consumed.
    pub fn finish(mut self) -> io::Result<bool> {
        let mut probe = [0u8; 1];
        Ok(self.equal && self.expected.read(&mut probe)? == 0)
    }
}

impl Write for CompareWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.equal {
            self.scratch.resize(buf.len(), 0);
            match self.expected.read_exact(&mut self.scratch) {
                Ok(()) => self.equal = self.scratch == buf,
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => self.equal = false,
                Err(e) => return Err(e),
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_with(tag: &str, bytes: &[u8]) -> TempPath {
        let t = TempPath::new(tag).unwrap();
        std::fs::write(t.path(), bytes).unwrap();
        t
    }

    #[test]
    fn temp_path_is_removed_on_drop() {
        let t = temp_with("drop", b"x");
        let p = t.path().to_path_buf();
        assert!(p.exists());
        drop(t);
        assert!(!p.exists());
    }

    #[test]
    fn compare_writer_detects_equal_shorter_longer_and_different() {
        let t = temp_with("cmp", b"hello world");
        let check = |chunks: &[&[u8]]| {
            let mut w = CompareWriter::new(File::open(t.path()).unwrap());
            for c in chunks {
                w.write_all(c).unwrap();
            }
            w.finish().unwrap()
        };
        assert!(check(&[b"hello", b" world"]));
        assert!(!check(&[b"hello"]));
        assert!(!check(&[b"hello world!"]));
        assert!(!check(&[b"hellO world"]));
    }

    #[tokio::test]
    async fn file_body_streams_then_deletes() {
        let data: Vec<u8> = (0..(CHUNK * 2 + 5)).map(|i| i as u8).collect();
        let t = temp_with("body", &data);
        let body = file_body(t.path()).unwrap();
        let got = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        assert_eq!(&got[..], &data[..]);
        assert!(
            !t.path().exists(),
            "file must be gone once the body is done"
        );
    }

    #[tokio::test]
    async fn spool_body_enforces_the_limit() {
        let t = TempPath::new("limit").unwrap();
        let n = spool_body(Body::from(vec![7u8; 100]), t.path(), 100)
            .await
            .unwrap();
        assert_eq!(n, 100);
        let err = spool_body(Body::from(vec![7u8; 101]), t.path(), 100)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::PayloadTooLarge(_)));
    }
}
