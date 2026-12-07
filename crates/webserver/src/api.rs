//! `/api/*` — the dashboard's tool endpoints (contract: docs/SPEC-dashboard.md,
//! "HTTP API"). Every tool call runs inside `tokio::task::spawn_blocking`, and
//! `elapsed_ms` measures only that tool work (not the upload).

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Cursor, Read, Seek, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use axum::{
    body::{Body, Bytes},
    extract::{
        multipart::{Field, Multipart, MultipartRejection},
        rejection::{JsonRejection, QueryRejection},
        Query, State,
    },
    http::{header, HeaderMap, HeaderName, HeaderValue},
    response::IntoResponse,
    routing::post,
    Extension, Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use image::{DynamicImage, GenericImageView, ImageFormat};
use loganalyzer::parser::LogFormat;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::spool;
use crate::API_BODY_LIMIT;
use crate::{indexer, AppState};

/// Longest grep line (in chars) returned before it is cut and ends with `…`.
const MAX_LINE_CHARS: usize = 400;

/// Largest upload `/api/squeeze/*` accepts. These routes stream through temp
/// files (memory stays constant), so the cap only bounds temp disk use.
pub const SQUEEZE_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Dropping a cancelled HTTP request signals its blocking worker to stop.
struct OperationGuard {
    cancelled: Arc<AtomicBool>,
    finished: bool,
}
impl OperationGuard {
    fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            finished: false,
        }
    }
    fn token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }
    fn finish(mut self) {
        self.finished = true;
    }
}
impl Drop for OperationGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.cancelled
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// The `/api` routes (mounted under `/api` by `main::app`).
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/grep", post(grep))
        .route("/squeeze/compress", post(squeeze_compress))
        .route("/squeeze/decompress", post(squeeze_decompress))
        .route("/logs/analyze", post(logs_analyze))
        .route("/logs/compare", post(logs_compare))
        .route("/images/process", post(images_process))
        .route("/images/archive", post(images_archive))
        .route("/index/build", post(index_build))
        .route("/index/search", post(index_search))
        .route("/index/status", axum::routing::get(index_status))
}

#[derive(Debug, Deserialize)]
struct IndexBuildRequest {
    root: String,
    #[serde(default)]
    extensions: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct IndexQuery {
    root: String,
}

#[derive(Debug, Serialize)]
struct IndexSearchResponse {
    status: indexer::IndexStatus,
    hits: Vec<indexer::IndexHit>,
    mode: indexer::SearchMode,
    query: String,
}

async fn index_build(
    State(state): State<AppState>,
    Extension(security): Extension<Arc<crate::security::Security>>,
    body: Result<Json<IndexBuildRequest>, JsonRejection>,
) -> Result<Json<indexer::IndexStatus>, AppError> {
    let Json(request) = body?;
    let root = security
        .resolve_path(Path::new(if request.root.trim().is_empty() {
            "."
        } else {
            request.root.trim()
        }))
        .map_err(AppError::BadRequest)?;
    if !root.is_dir() {
        return Err(AppError::BadRequest(
            "Thư mục lập chỉ mục không tồn tại.".into(),
        ));
    }
    Ok(Json(
        state
            .index
            .start(root, request.extensions)
            .map_err(AppError::BadRequest)?,
    ))
}

async fn index_status(
    State(state): State<AppState>,
    Extension(security): Extension<Arc<crate::security::Security>>,
    query: Result<Query<IndexQuery>, QueryRejection>,
) -> Result<Json<serde_json::Value>, AppError> {
    let Query(query) = query?;
    let root = security
        .resolve_path(Path::new(if query.root.trim().is_empty() {
            "."
        } else {
            query.root.trim()
        }))
        .map_err(AppError::BadRequest)?;
    if !root.is_dir() {
        return Err(AppError::BadRequest(
            "Chỉ mục cần đường dẫn thư mục dự án.".into(),
        ));
    }
    let status = state
        .index
        .status(&root)
        .ok_or_else(|| AppError::NotFound)?;
    Ok(Json(serde_json::json!({ "status": status })))
}

async fn index_search(
    State(state): State<AppState>,
    Extension(security): Extension<Arc<crate::security::Security>>,
    body: Result<Json<indexer::SearchRequest>, JsonRejection>,
) -> Result<Json<IndexSearchResponse>, AppError> {
    let Json(request) = body?;
    if request.query.chars().count() > 256 {
        return Err(AppError::BadRequest(
            "Từ khóa tìm trong chỉ mục tối đa 256 ký tự.".into(),
        ));
    }
    let root = security
        .resolve_path(Path::new(if request.root.trim().is_empty() {
            "."
        } else {
            request.root.trim()
        }))
        .map_err(AppError::BadRequest)?;
    if !root.is_dir() {
        return Err(AppError::BadRequest(
            "Chỉ mục cần đường dẫn thư mục dự án.".into(),
        ));
    }
    let mode = request.mode.unwrap_or(indexer::SearchMode::Text);
    let status = if let Some((status, hits)) =
        state
            .index
            .search(&root, &request.query, mode, request.limit)
    {
        return Ok(Json(IndexSearchResponse {
            status,
            hits,
            mode,
            query: request.query,
        }));
    } else {
        state
            .index
            .start(root, Vec::new())
            .map_err(AppError::BadRequest)?
    };
    Ok(Json(IndexSearchResponse {
        status,
        hits: Vec::new(),
        mode,
        query: request.query,
    }))
}

/// Milliseconds since `start`, rounded to the nearest integer.
fn elapsed_ms(start: Instant) -> u64 {
    (start.elapsed().as_secs_f64() * 1000.0).round() as u64
}

// ---------------------------------------------------------------------------
// POST /api/grep
// ---------------------------------------------------------------------------

fn default_path() -> String {
    ".".to_string()
}

fn default_max_matches() -> usize {
    500
}

#[derive(Debug, Deserialize)]
struct GrepRequest {
    pattern: String,
    #[serde(default = "default_path")]
    path: String,
    #[serde(default)]
    ignore_case: bool,
    #[serde(default)]
    invert: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default = "default_max_matches")]
    max_matches: usize,
    #[serde(default)]
    include_globs: Vec<String>,
    #[serde(default)]
    exclude_globs: Vec<String>,
    #[serde(default)]
    context_before: usize,
    #[serde(default)]
    context_after: usize,
}

/// One plain (`m: false`) or hit (`m: true`) run of a line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Segment {
    t: String,
    m: bool,
}

#[derive(Debug, Serialize)]
struct GrepMatch {
    path: String,
    line: usize,
    segments: Vec<Segment>,
    before: Vec<ContextSegment>,
    after: Vec<ContextSegment>,
}

#[derive(Debug, Serialize)]
struct ContextSegment {
    line: usize,
    text: String,
}

#[derive(Debug, Serialize)]
struct GrepResponse {
    files_scanned: usize,
    files_matched: usize,
    total_matches: u64,
    truncated: bool,
    elapsed_ms: u64,
    errors: Vec<String>,
    matches: Vec<GrepMatch>,
}

/// Split `text` into plain/hit runs from byte-offset `spans`, skipping empty
/// runs, then cap the line at [`MAX_LINE_CHARS`] chars (ending with `…`).
fn segments(text: &str, spans: &[(usize, usize)]) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut push = |t: &str, m: bool| {
        if !t.is_empty() {
            out.push(Segment {
                t: t.to_string(),
                m,
            });
        }
    };
    for &(start, end) in spans {
        // Spans come from the regex over this exact string, so they are in
        // order and on char boundaries; `get` guards against anything else.
        let start = start.max(pos);
        if let Some(plain) = text.get(pos..start) {
            push(plain, false);
        }
        if let Some(hit) = text.get(start..end) {
            push(hit, true);
        }
        pos = pos.max(end);
    }
    if let Some(rest) = text.get(pos..) {
        push(rest, false);
    }
    cap_segments(out, MAX_LINE_CHARS)
}

/// Keep at most `max` chars across `segs`; if anything was cut, drop the
/// remainder and append `…` to the last kept segment.
fn cap_segments(segs: Vec<Segment>, max: usize) -> Vec<Segment> {
    let total: usize = segs.iter().map(|s| s.t.chars().count()).sum();
    if total <= max {
        return segs;
    }
    let mut out = Vec::new();
    let mut budget = max;
    for seg in segs {
        let n = seg.t.chars().count();
        if n <= budget {
            budget -= n;
            out.push(seg);
            if budget == 0 {
                break;
            }
        } else {
            let cut: String = seg.t.chars().take(budget).collect();
            if !cut.is_empty() {
                out.push(Segment { t: cut, m: seg.m });
            }
            break;
        }
    }
    if let Some(last) = out.last_mut() {
        last.t.push('…');
    }
    out
}

async fn grep(
    Extension(security): Extension<Arc<crate::security::Security>>,
    body: Result<Json<GrepRequest>, JsonRejection>,
) -> Result<Json<GrepResponse>, AppError> {
    let Json(req) = body?;
    let re = minigrep::build_regex(&req.pattern, req.ignore_case)
        .map_err(|e| AppError::BadRequest(e.to_string()))?;
    let path = if req.path.trim().is_empty() {
        default_path()
    } else {
        req.path.clone()
    };

    let operation = OperationGuard::new();
    let cancelled = operation.token();
    let response = tokio::task::spawn_blocking(move || {
        let root = security
            .resolve_path(Path::new(&path))
            .map_err(AppError::BadRequest)?;
        let opts = minigrep::SearchOptions {
            ignore_case: req.ignore_case,
            invert: req.invert,
            include_hidden: req.hidden,
            max_matches: req.max_matches.clamp(1, 500),
            include_globs: req.include_globs,
            exclude_globs: req.exclude_globs,
            context_before: req.context_before.min(5),
            context_after: req.context_after.min(5),
        };
        let start = Instant::now();
        let summary =
            minigrep::search_cancellable(std::slice::from_ref(&root), &re, &opts, &cancelled);
        let elapsed = elapsed_ms(start);

        let matches = summary
            .matches
            .iter()
            .map(|m| GrepMatch {
                path: m.path.display().to_string(),
                line: m.line_no,
                segments: segments(&m.text, &m.spans),
                before: m
                    .before
                    .iter()
                    .map(|line| ContextSegment {
                        line: line.line_no,
                        text: line.text.clone(),
                    })
                    .collect(),
                after: m
                    .after
                    .iter()
                    .map(|line| ContextSegment {
                        line: line.line_no,
                        text: line.text.clone(),
                    })
                    .collect(),
            })
            .collect();
        Ok::<_, AppError>(GrepResponse {
            files_scanned: summary.files_scanned,
            files_matched: summary.files_matched,
            total_matches: summary.total_matches,
            truncated: summary.truncated,
            elapsed_ms: elapsed,
            errors: summary.errors,
            matches,
        })
    })
    .await??;
    operation.finish();
    Ok(Json(response))
}

// ---------------------------------------------------------------------------
// POST /api/squeeze/{compress,decompress}
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct NameQuery {
    name: Option<String>,
}

/// Make a client-supplied name safe for a `content-disposition` header:
/// drop quotes, path separators and control chars (incl. CR/LF). Blank → "file".
fn sanitize_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !matches!(c, '"' | '/' | '\\') && !c.is_control())
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "file".to_string()
    } else {
        cleaned.to_string()
    }
}

/// RFC 5987 percent-encoding of a UTF-8 string (`attr-char` passes through).
fn pct_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `attachment; filename="..."`, plus `filename*=UTF-8''...` for non-ASCII names
/// (the plain `filename` then carries an ASCII fallback with `_` substitutes).
fn content_disposition(filename: &str) -> HeaderValue {
    let value = if filename.is_ascii() {
        format!("attachment; filename=\"{filename}\"")
    } else {
        let fallback: String = filename
            .chars()
            .map(|c| if c.is_ascii() { c } else { '_' })
            .collect();
        format!(
            "attachment; filename=\"{fallback}\"; filename*=UTF-8''{}",
            pct_encode(filename)
        )
    };
    HeaderValue::from_str(&value).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

/// Output name for a decompressed file: strip `.huf` (any case), else add `.out`.
fn decompressed_name(name: &str) -> String {
    let n = name.len();
    match name.get(n.saturating_sub(4)..) {
        Some(ext) if n > 4 && ext.eq_ignore_ascii_case(".huf") => name[..n - 4].to_string(),
        _ => format!("{name}.out"),
    }
}

/// File download response streamed from disk, with the size/elapsed headers.
/// The file at `output` is deleted once the download ends.
fn download(
    output: &Path,
    filename: &str,
    stats: squeeze::Stats,
    elapsed: u64,
    verified: Option<bool>,
) -> Result<impl IntoResponse, AppError> {
    let body = spool::file_body(output).map_err(io_err("opening result file"))?;
    let mut headers = HeaderMap::new();
    let num = |n: u64| HeaderValue::from_str(&n.to_string()).expect("digits are a valid header");
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(header::CONTENT_LENGTH, num(stats.output_bytes));
    headers.insert(header::CONTENT_DISPOSITION, content_disposition(filename));
    headers.insert(
        HeaderName::from_static("x-original-size"),
        num(stats.input_bytes),
    );
    headers.insert(
        HeaderName::from_static("x-output-size"),
        num(stats.output_bytes),
    );
    headers.insert(HeaderName::from_static("x-elapsed-ms"), num(elapsed));
    if let Some(v) = verified {
        headers.insert(
            HeaderName::from_static("x-verified"),
            HeaderValue::from_static(if v { "true" } else { "false" }),
        );
    }
    Ok((headers, body))
}

/// `map_err` helper: an I/O failure on our side is a 500 with context.
fn io_err(what: &'static str) -> impl Fn(std::io::Error) -> AppError {
    move |e| AppError::Internal(format!("{what}: {e}"))
}

/// Stream the upload to a temp file (413 past [`SQUEEZE_MAX_BYTES`]); returns
/// the file and its size.
async fn spool_upload(body: Body, tag: &str) -> Result<(spool::TempPath, u64), AppError> {
    let input = spool::TempPath::new(tag).map_err(io_err("creating temp file"))?;
    let size = spool::spool_body(body, input.path(), SQUEEZE_MAX_BYTES).await?;
    Ok((input, size))
}

/// Compress the upload. Everything streams through temp files, so memory use
/// is constant whatever the file size (up to [`SQUEEZE_MAX_BYTES`]).
async fn squeeze_compress(
    query: Result<Query<NameQuery>, QueryRejection>,
    body: Body,
) -> Result<impl IntoResponse, AppError> {
    let Query(q) = query?;
    let name = sanitize_name(q.name.as_deref().unwrap_or("file"));
    let (input, _) = spool_upload(body, "in").await?;

    let operation = OperationGuard::new();
    let cancelled = operation.token();
    let (output, stats, elapsed, verified) = tokio::task::spawn_blocking(move || {
        let output = spool::TempPath::new("huf").map_err(io_err("creating temp file"))?;
        let start = Instant::now();
        let src = File::open(input.path()).map_err(io_err("reading upload"))?;
        let dst = File::create(output.path()).map_err(io_err("creating result file"))?;
        let stats = squeeze::huffman::compress_stream_cancellable(
            &mut BufReader::new(src),
            BufWriter::new(dst),
            &cancelled,
        )
        .map_err(io_err("compressing"))?;
        let elapsed = elapsed_ms(start);

        // Verify outside the timed region: decompress(compress(x)) == x,
        // streaming both sides.
        let packed = File::open(output.path()).map_err(io_err("reading result file"))?;
        let original = File::open(input.path()).map_err(io_err("reading upload"))?;
        let mut cmp = spool::CompareWriter::new(original);
        let verified = squeeze::huffman::decompress_stream_cancellable(
            BufReader::new(packed),
            &mut cmp,
            &cancelled,
        )
        .is_ok()
            && cmp.finish().unwrap_or(false);
        Ok::<_, AppError>((output, stats, elapsed, verified))
    })
    .await??;
    operation.finish();
    let response = download(
        output.path(),
        &format!("{name}.huf"),
        stats,
        elapsed,
        Some(verified),
    )?;
    drop(output); // the open response body now owns the file's lifetime
    Ok(response)
}

/// Decompress the upload, streaming through temp files like the compressor.
async fn squeeze_decompress(
    query: Result<Query<NameQuery>, QueryRejection>,
    body: Body,
) -> Result<impl IntoResponse, AppError> {
    let Query(q) = query?;
    let name = sanitize_name(q.name.as_deref().unwrap_or("file"));
    let (input, uploaded) = spool_upload(body, "in").await?;

    let operation = OperationGuard::new();
    let cancelled = operation.token();
    let (output, stats, elapsed) = tokio::task::spawn_blocking(move || {
        let output = spool::TempPath::new("out").map_err(io_err("creating temp file"))?;
        let start = Instant::now();
        let mut src = File::open(input.path()).map_err(io_err("reading upload"))?;
        let mut magic = [0u8; 4];
        if src.read_exact(&mut magic).is_err() || &magic != squeeze::huffman::MAGIC {
            return Err(AppError::BadRequest(
                "File này không phải file .huf do công cụ Nén tạo ra.".into(),
            ));
        }
        src.rewind().map_err(io_err("reading upload"))?;
        let dst = File::create(output.path()).map_err(io_err("creating result file"))?;
        let stats = squeeze::huffman::decompress_stream_cancellable(
            BufReader::new(src),
            BufWriter::new(dst),
            &cancelled,
        )
        .map_err(|e| {
            AppError::BadRequest(format!("File .huf bị hỏng hoặc thiếu dữ liệu ({e:#})."))
        })?;
        Ok::<_, AppError>((output, stats, elapsed_ms(start)))
    })
    .await??;
    operation.finish();
    // `x-original-size` is the uploaded size (trailing bytes included).
    let stats = squeeze::Stats {
        input_bytes: uploaded,
        ..stats
    };
    let response = download(
        output.path(),
        &decompressed_name(&name),
        stats,
        elapsed,
        None,
    )?;
    drop(output);
    Ok(response)
}

// ---------------------------------------------------------------------------
// POST /api/logs/analyze
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct LogsQuery {
    top: Option<i64>,
    format: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

#[derive(Debug, Serialize)]
struct LogsResponse {
    report: loganalyzer::Report,
    elapsed_ms: u64,
    input_bytes: u64,
    filtered_lines: u64,
    from: Option<String>,
    to: Option<String>,
}

#[derive(Debug, Serialize)]
struct LogPathDelta {
    path: String,
    baseline: u64,
    current: u64,
    delta: i64,
}

#[derive(Debug, Serialize)]
struct LogsCompareResponse {
    baseline: loganalyzer::Report,
    current: loganalyzer::Report,
    request_delta: i64,
    bytes_delta: i64,
    baseline_error_rate: f64,
    current_error_rate: f64,
    error_rate_delta_points: f64,
    top_path_deltas: Vec<LogPathDelta>,
    alerts: Vec<String>,
    elapsed_ms: u64,
}

async fn spool_multipart_field(
    mut field: Field<'_>,
    tag: &str,
    limit: u64,
) -> Result<(spool::TempPath, u64), AppError> {
    use tokio::io::AsyncWriteExt;
    let path = spool::TempPath::new(tag).map_err(io_err("creating comparison log temp file"))?;
    let mut file = tokio::fs::File::create(path.path())
        .await
        .map_err(io_err("creating comparison log"))?;
    let mut bytes = 0u64;
    while let Some(chunk) = field.chunk().await? {
        bytes = bytes.saturating_add(chunk.len() as u64);
        if bytes > limit {
            return Err(AppError::PayloadTooLarge(
                "Mỗi file so sánh log tối đa 128 MiB.".into(),
            ));
        }
        file.write_all(&chunk)
            .await
            .map_err(io_err("writing comparison log"))?;
    }
    file.flush()
        .await
        .map_err(io_err("flushing comparison log"))?;
    Ok((path, bytes))
}

async fn logs_compare(
    multipart: Result<Multipart, MultipartRejection>,
) -> Result<Json<LogsCompareResponse>, AppError> {
    let mut multipart = multipart?;
    let mut baseline = None;
    let mut current = None;
    let mut format = LogFormat::Auto;
    let mut top = 10usize;
    let mut total = 0u64;
    while let Some(field) = multipart.next_field().await? {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "baseline" | "current" => {
                let tag = name.clone();
                let file_name = if name == "baseline" {
                    &mut baseline
                } else {
                    &mut current
                };
                if file_name.is_some() {
                    return Err(AppError::BadRequest(format!("Chỉ gửi một file {name}.")));
                }
                let (path, size) = spool_multipart_field(field, &tag, 128 * 1024 * 1024).await?;
                total = total.saturating_add(size);
                if total > API_BODY_LIMIT as u64 {
                    return Err(AppError::PayloadTooLarge(
                        "Tổng hai file so sánh tối đa 256 MiB.".into(),
                    ));
                }
                *file_name = Some(path);
            }
            "format" => format = parse_log_format(&field.text().await?)?,
            "top" => {
                top = field
                    .text()
                    .await?
                    .parse::<usize>()
                    .map_err(|_| AppError::BadRequest("Số mục nổi bật không hợp lệ.".into()))?
                    .clamp(1, 100)
            }
            _ => {}
        }
    }
    let baseline =
        baseline.ok_or_else(|| AppError::BadRequest("Chọn file log mốc để so sánh.".into()))?;
    let current =
        current.ok_or_else(|| AppError::BadRequest("Chọn file log mới để so sánh.".into()))?;
    let operation = OperationGuard::new();
    let cancelled = operation.token();
    let result = tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let analyze = |path: &Path| -> Result<loganalyzer::Report, AppError> {
            let mut analyzer = loganalyzer::Analyzer::new(format);
            analyzer
                .feed_cancellable(
                    BufReader::with_capacity(
                        64 * 1024,
                        File::open(path).map_err(io_err("opening comparison log"))?,
                    ),
                    &cancelled,
                )
                .map_err(|e| AppError::Internal(format!("analyzing comparison log: {e}")))?;
            Ok(analyzer.report(top))
        };
        let baseline_report = analyze(baseline.path())?;
        let current_report = analyze(current.path())?;
        let error_rate = |report: &loganalyzer::Report| {
            let errors: u64 = report
                .status_classes
                .iter()
                .filter(|(key, _)| key.as_str() == "4xx" || key.as_str() == "5xx")
                .map(|(_, n)| *n)
                .sum();
            if report.parsed == 0 {
                0.0
            } else {
                errors as f64 * 100.0 / report.parsed as f64
            }
        };
        let baseline_error_rate = error_rate(&baseline_report);
        let current_error_rate = error_rate(&current_report);
        let error_rate_delta_points = current_error_rate - baseline_error_rate;
        let mut paths = std::collections::HashMap::<String, (u64, u64)>::new();
        for row in &baseline_report.top_paths {
            paths.entry(row.key.clone()).or_default().0 = row.count;
        }
        for row in &current_report.top_paths {
            paths.entry(row.key.clone()).or_default().1 = row.count;
        }
        let mut top_path_deltas: Vec<_> = paths
            .into_iter()
            .map(|(path, (before, after))| LogPathDelta {
                path,
                baseline: before,
                current: after,
                delta: after as i64 - before as i64,
            })
            .collect();
        top_path_deltas.sort_by(|a, b| {
            b.delta
                .unsigned_abs()
                .cmp(&a.delta.unsigned_abs())
                .then_with(|| a.path.cmp(&b.path))
        });
        top_path_deltas.truncate(top);
        let mut alerts = Vec::new();
        if error_rate_delta_points >= 5.0 {
            alerts.push(format!(
                "Tỷ lệ lỗi tăng {:.1} điểm phần trăm.",
                error_rate_delta_points
            ));
        }
        if baseline_report.parsed > 0
            && current_report.parsed > baseline_report.parsed.saturating_mul(2)
        {
            alerts.push("Lưu lượng request tăng hơn gấp đôi so với file mốc.".into());
        }
        Ok::<_, AppError>(LogsCompareResponse {
            request_delta: current_report.parsed as i64 - baseline_report.parsed as i64,
            bytes_delta: current_report.total_bytes as i64 - baseline_report.total_bytes as i64,
            baseline_error_rate,
            current_error_rate,
            error_rate_delta_points,
            baseline: baseline_report,
            current: current_report,
            top_path_deltas,
            alerts,
            elapsed_ms: elapsed_ms(start),
        })
    })
    .await??;
    operation.finish();
    Ok(Json(result))
}

fn parse_date_filter(value: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let parts: Vec<_> = value.split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
        return Err(AppError::BadRequest(format!(
            "Ngày \"{value}\" phải có dạng YYYY-MM-DD."
        )));
    }
    let parsed = parts
        .iter()
        .map(|part| part.parse::<u32>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| AppError::BadRequest(format!("Ngày \"{value}\" không hợp lệ.")))?;
    let (year, month, day) = (parsed[0], parsed[1], parsed[2]);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    if year == 0 || day == 0 || day > month_days {
        return Err(AppError::BadRequest(format!(
            "Ngày \"{value}\" không tồn tại."
        )));
    }
    Ok(Some(value.to_string()))
}

fn parse_log_format(s: &str) -> Result<LogFormat, AppError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(LogFormat::Auto),
        "common" => Ok(LogFormat::Common),
        "combined" => Ok(LogFormat::Combined),
        other => Err(AppError::BadRequest(format!(
            "unknown format `{other}` (expected auto, common or combined)"
        ))),
    }
}

async fn logs_analyze(
    query: Result<Query<LogsQuery>, QueryRejection>,
    body: Body,
) -> Result<Json<LogsResponse>, AppError> {
    let Query(q) = query?;
    let format = parse_log_format(q.format.as_deref().unwrap_or("auto"))?;
    let top = q.top.unwrap_or(10).clamp(1, 100) as usize;
    let from = parse_date_filter(q.from.as_deref())?;
    let to = parse_date_filter(q.to.as_deref())?;
    if matches!((&from, &to), (Some(start), Some(end)) if start > end) {
        return Err(AppError::BadRequest(
            "Ngày bắt đầu phải nhỏ hơn hoặc bằng ngày kết thúc.".into(),
        ));
    }
    let input = spool::TempPath::new("logs").map_err(io_err("creating log temp file"))?;
    let input_bytes = spool::spool_body(body, input.path(), API_BODY_LIMIT as u64).await?;
    let filtered = if from.is_some() || to.is_some() {
        Some(
            spool::TempPath::new("logs-filtered")
                .map_err(io_err("creating filtered log temp file"))?,
        )
    } else {
        None
    };
    let from_filter = from.clone();
    let to_filter = to.clone();

    let operation = OperationGuard::new();
    let cancelled = operation.token();
    let (report, elapsed, filtered_lines) = tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let mut filtered_lines = 0u64;
        if let Some(filtered) = filtered {
            let mut source = BufReader::with_capacity(
                64 * 1024,
                File::open(input.path()).map_err(io_err("opening uploaded log"))?,
            );
            let mut destination = BufWriter::with_capacity(
                64 * 1024,
                File::create(filtered.path()).map_err(io_err("creating filtered log"))?,
            );
            let mut line = Vec::new();
            loop {
                if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err(AppError::BadRequest("Đã hủy phân tích log.".into()));
                }
                line.clear();
                if source
                    .read_until(b'\n', &mut line)
                    .map_err(io_err("filtering log"))?
                    == 0
                {
                    break;
                }
                let text = String::from_utf8_lossy(&line);
                let date = loganalyzer::parser::parse_line(&text, format)
                    .and_then(|entry| entry.date_bucket());
                let in_range = date.as_deref().is_some_and(|date| {
                    from_filter.as_deref().is_none_or(|start| date >= start)
                        && to_filter.as_deref().is_none_or(|end| date <= end)
                });
                if in_range {
                    destination
                        .write_all(&line)
                        .map_err(io_err("writing filtered log"))?;
                } else {
                    filtered_lines += 1;
                }
            }
            destination
                .flush()
                .map_err(io_err("flushing filtered log"))?;
            let mut analyzer = loganalyzer::Analyzer::new(format);
            analyzer
                .feed_cancellable(
                    BufReader::with_capacity(
                        64 * 1024,
                        File::open(filtered.path()).map_err(io_err("opening filtered log"))?,
                    ),
                    &cancelled,
                )
                .map_err(|e| AppError::Internal(format!("reading filtered log: {e}")))?;
            return Ok::<_, AppError>((analyzer.report(top), elapsed_ms(start), filtered_lines));
        }
        let mut analyzer = loganalyzer::Analyzer::new(format);
        let file = File::open(input.path()).map_err(io_err("opening uploaded log"))?;
        analyzer
            .feed_cancellable(BufReader::with_capacity(64 * 1024, file), &cancelled)
            .map_err(|e| AppError::Internal(format!("reading log input: {e}")))?;
        let report = analyzer.report(top);
        Ok::<_, AppError>((report, elapsed_ms(start), filtered_lines))
    })
    .await??;
    operation.finish();
    Ok(Json(LogsResponse {
        report,
        elapsed_ms: elapsed,
        input_bytes,
        filtered_lines,
        from,
        to,
    }))
}

// ---------------------------------------------------------------------------
// POST /api/images/process
// ---------------------------------------------------------------------------

/// Raw option fields as they arrive in the multipart form (last one wins).
#[derive(Debug, Default)]
struct ImageFields {
    resize: Option<String>,
    width: Option<String>,
    height: Option<String>,
    crop: Option<String>,
    grayscale: Option<String>,
    brightness: Option<String>,
    sharpen: Option<String>,
    contrast: Option<String>,
    rotate: Option<String>,
    flip_horizontal: Option<String>,
    flip_vertical: Option<String>,
    output_format: Option<String>,
    quality: Option<String>,
    denoise: Option<String>,
    white_balance: Option<String>,
    auto_orient: Option<String>,
    keep_metadata: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Png,
    Jpeg,
    Webp,
}

impl OutputFormat {
    fn parse(value: Option<&str>) -> Result<Self, AppError> {
        match value.unwrap_or("png").trim().to_ascii_lowercase().as_str() {
            "png" => Ok(Self::Png),
            "jpg" | "jpeg" => Ok(Self::Jpeg),
            "webp" => Ok(Self::Webp),
            other => Err(AppError::BadRequest(format!(
                "Định dạng đầu ra \"{other}\" không hỗ trợ (chọn PNG, JPEG hoặc WebP)."
            ))),
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ImageOutputOptions {
    format: OutputFormat,
    quality: u8,
    keep_metadata: bool,
    auto_orient: bool,
}

/// Trimmed value, or `None` when absent/blank.
fn non_blank(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

fn parse_toggle(label: &str, value: &Option<String>) -> Result<bool, AppError> {
    match non_blank(value).map(str::to_ascii_lowercase).as_deref() {
        None | Some("false" | "0" | "off" | "no") => Ok(false),
        Some("true" | "1" | "on" | "yes") => Ok(true),
        Some(other) => Err(AppError::BadRequest(format!(
            "{label} \"{other}\" không hợp lệ: dùng true hoặc false."
        ))),
    }
}

/// `label` is the field's name as the dashboard shows it ("Rộng", "Cao").
fn parse_dim(label: &str, v: &Option<String>) -> Result<Option<u32>, AppError> {
    let Some(s) = non_blank(v) else {
        return Ok(None);
    };
    match s.parse::<u32>() {
        Ok(0) => Err(AppError::BadRequest(format!("{label} phải lớn hơn 0."))),
        Ok(n) => Ok(Some(n)),
        Err(_) => Err(AppError::BadRequest(format!(
            "{label} \"{s}\" không hợp lệ: cần một số nguyên dương."
        ))),
    }
}

/// Vietnamese wording for an imgcli option error, in the dashboard's terms.
fn option_error_vi(e: &imgcli::OptionError) -> String {
    use imgcli::{Axis, OptionError as E};
    match e {
        E::ResizeFormat(s) => format!("Kích thước \"{s}\" phải có dạng RộngxCao, ví dụ 800x600."),
        E::ResizeNumber { axis, input } => {
            let side = match axis {
                Axis::Width => "chiều rộng",
                Axis::Height => "chiều cao",
            };
            format!("Kích thước \"{input}\" có {side} không phải số nguyên dương.")
        }
        E::ResizeZero(s) => format!("Kích thước \"{s}\" phải lớn hơn 0 ở cả hai chiều."),
        E::CropFormat(s) => {
            format!(
                "Vùng cắt \"{s}\" cần đủ 4 số x,y,w,h cách nhau bằng dấu phẩy, ví dụ 0,0,800,600."
            )
        }
        E::CropNumber { value, input } => {
            format!("Vùng cắt \"{input}\": \"{value}\" không phải số nguyên không âm.")
        }
        E::CropZero(s) => format!("Vùng cắt \"{s}\": chiều rộng và chiều cao phải lớn hơn 0."),
    }
}

/// Validate the option fields into an [`imgcli::Ops`] (before any image work).
fn build_ops(f: &ImageFields) -> Result<imgcli::Ops, AppError> {
    let bad = |e: imgcli::OptionError| AppError::BadRequest(option_error_vi(&e));
    let width = parse_dim("Rộng", &f.width)?;
    let height = parse_dim("Cao", &f.height)?;
    let resize = imgcli::resolve_resize(non_blank(&f.resize), width, height).map_err(bad)?;
    let crop = non_blank(&f.crop)
        .map(imgcli::parse_crop)
        .transpose()
        .map_err(bad)?;
    let grayscale = parse_toggle("Ảnh xám", &f.grayscale)?;
    let brightness = non_blank(&f.brightness)
        .map(|s| {
            s.parse::<i32>().map_err(|_| {
                AppError::BadRequest(format!("Độ sáng \"{s}\" không hợp lệ: cần một số nguyên."))
            })
        })
        .transpose()?;
    let sharpen = parse_toggle("Tăng độ nét", &f.sharpen)?;
    let denoise = parse_toggle("Giảm nhiễu", &f.denoise)?;
    let white_balance = parse_toggle("Cân bằng trắng", &f.white_balance)?;
    let flip_horizontal = parse_toggle("Lật ngang", &f.flip_horizontal)?;
    let flip_vertical = parse_toggle("Lật dọc", &f.flip_vertical)?;
    let contrast = non_blank(&f.contrast)
        .map(|s| {
            let value = s.parse::<i32>().map_err(|_| {
                AppError::BadRequest(format!("Tương phản \"{s}\" không phải số nguyên."))
            })?;
            if !(-100..=100).contains(&value) {
                return Err(AppError::BadRequest(
                    "Tương phản phải nằm trong khoảng -100 đến 100.".into(),
                ));
            }
            Ok(value)
        })
        .transpose()?;
    let rotate = non_blank(&f.rotate)
        .map(|s| match s.parse::<u16>() {
            Ok(value @ (90 | 180 | 270)) => Ok(value),
            _ => Err(AppError::BadRequest(
                "Góc xoay phải là 90, 180 hoặc 270 độ.".into(),
            )),
        })
        .transpose()?;
    Ok(imgcli::Ops {
        resize,
        crop,
        grayscale,
        brightness,
        contrast,
        rotate,
        flip_horizontal,
        flip_vertical,
        sharpen,
        denoise,
        white_balance,
    })
}

fn build_output_options(fields: &ImageFields) -> Result<ImageOutputOptions, AppError> {
    let format = OutputFormat::parse(non_blank(&fields.output_format))?;
    let quality = non_blank(&fields.quality)
        .map(|raw| {
            let value = raw.parse::<u8>().map_err(|_| {
                AppError::BadRequest("Chất lượng phải là số nguyên từ 1 đến 100.".into())
            })?;
            if !(1..=100).contains(&value) {
                return Err(AppError::BadRequest(
                    "Chất lượng phải nằm trong khoảng 1 đến 100.".into(),
                ));
            }
            Ok(value)
        })
        .transpose()?
        .unwrap_or(90);
    let keep_metadata = parse_toggle("Giữ EXIF", &fields.keep_metadata)?;
    if keep_metadata && format != OutputFormat::Jpeg {
        return Err(AppError::BadRequest(
            "Chỉ có thể giữ EXIF khi định dạng đầu ra là JPEG.".into(),
        ));
    }
    let auto_orient = if fields.auto_orient.is_none() {
        true
    } else {
        parse_toggle("Tự xoay theo EXIF", &fields.auto_orient)?
    };
    Ok(ImageOutputOptions {
        format,
        quality,
        keep_metadata,
        auto_orient,
    })
}

#[derive(Debug, Serialize)]
struct ImageResult {
    name: String,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    in_w: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    in_h: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    out_w: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    out_h: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    out_bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quality: Option<imgcli::QualityMetrics>,
}

impl ImageResult {
    fn failed(name: String, error: String) -> Self {
        ImageResult {
            name,
            ok: false,
            format: None,
            error: Some(error),
            in_w: None,
            in_h: None,
            out_w: None,
            out_h: None,
            out_bytes: None,
            data_url: None,
            quality: None,
        }
    }
}

#[derive(Debug, Serialize)]
struct ImagesResponse {
    elapsed_ms: u64,
    ok: usize,
    failed: usize,
    format: String,
    results: Vec<ImageResult>,
}

/// Encode as PNG; float/odd color types fall back to RGBA8.
#[cfg(test)]
fn encode_png(img: &DynamicImage) -> Result<Vec<u8>, image::ImageError> {
    let mut buf = Cursor::new(Vec::new());
    match img.write_to(&mut buf, ImageFormat::Png) {
        Ok(()) => Ok(buf.into_inner()),
        Err(_) => {
            let mut buf = Cursor::new(Vec::new());
            DynamicImage::ImageRgba8(img.to_rgba8()).write_to(&mut buf, ImageFormat::Png)?;
            Ok(buf.into_inner())
        }
    }
}

fn encode_image(
    img: &DynamicImage,
    options: ImageOutputOptions,
) -> Result<Vec<u8>, image::ImageError> {
    match options.format {
        OutputFormat::Png | OutputFormat::Webp => {
            let format = if options.format == OutputFormat::Png {
                ImageFormat::Png
            } else {
                ImageFormat::WebP
            };
            let mut buf = Cursor::new(Vec::new());
            img.write_to(&mut buf, format)?;
            Ok(buf.into_inner())
        }
        OutputFormat::Jpeg => {
            let mut buf = Cursor::new(Vec::new());
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, options.quality)
                .encode_image(img)?;
            Ok(buf.into_inner())
        }
    }
}

/// Vietnamese wording for a decode failure.
fn decode_error_vi(e: &image::ImageError) -> String {
    match e {
        image::ImageError::Unsupported(_) => {
            "Không nhận ra định dạng ảnh. Hỗ trợ PNG, JPEG, GIF, BMP, WebP.".to_string()
        }
        image::ImageError::Decoding(_) => format!("File ảnh bị hỏng, không đọc được ({e})."),
        image::ImageError::Limits(_) => "Ảnh quá lớn để xử lý.".to_string(),
        _ => format!("Không đọc được ảnh: {e}"),
    }
}

/// Decode → apply ops → PNG → data URL. Never panics outward: a panic inside
/// the image crate becomes a per-file error.
fn process_image(
    name: &str,
    bytes: &[u8],
    ops: &imgcli::Ops,
    options: ImageOutputOptions,
) -> ImageResult {
    let run = || -> Result<ImageResult, String> {
        let mut img = image::load_from_memory(bytes).map_err(|e| decode_error_vi(&e))?;
        let quality = imgcli::analyze_quality(&img);
        if options.auto_orient {
            img = imgcli::apply_exif_orientation(
                img,
                imgcli::jpeg_exif_orientation(bytes).unwrap_or(1),
            );
        }
        let (in_w, in_h) = img.dimensions();
        let out = imgcli::apply(img, ops);
        let (out_w, out_h) = out.dimensions();
        if out_w == 0 || out_h == 0 {
            return Err(format!(
                "Kết quả rỗng ({out_w}x{out_h}): vùng cắt nằm ngoài ảnh {in_w}x{in_h}."
            ));
        }
        let mut encoded = encode_image(&out, options)
            .map_err(|e| format!("Không ghi được ảnh {}: {e}", options.format.extension()))?;
        if options.keep_metadata && options.format == OutputFormat::Jpeg {
            if let Some(exif) = imgcli::jpeg_exif_payload(bytes) {
                encoded = insert_jpeg_exif(encoded, &normalize_exif_orientation(exif))
                    .map_err(|e| format!("Không giữ được EXIF: {e}"))?;
            }
        }
        Ok(ImageResult {
            name: name.to_string(),
            ok: true,
            format: Some(options.format.extension().into()),
            error: None,
            in_w: Some(in_w),
            in_h: Some(in_h),
            out_w: Some(out_w),
            out_h: Some(out_h),
            out_bytes: Some(encoded.len()),
            data_url: Some(format!(
                "data:{};base64,{}",
                options.format.mime(),
                BASE64.encode(&encoded)
            )),
            quality: Some(quality),
        })
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
        Ok(Ok(result)) => result,
        Ok(Err(e)) => ImageResult::failed(name.to_string(), e),
        Err(_) => ImageResult::failed(
            name.to_string(),
            "Lỗi nội bộ khi xử lý ảnh này.".to_string(),
        ),
    }
}

fn normalize_exif_orientation(exif: &[u8]) -> Vec<u8> {
    let mut output = exif.to_vec();
    let base = if output.starts_with(b"Exif\0\0") {
        6
    } else {
        0
    };
    let Some(byte_order) = output.get(base..base + 2) else {
        return output;
    };
    let little = match byte_order {
        b"II" => true,
        b"MM" => false,
        _ => return output,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = output.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = output.get(at..at + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    if u16_at(base + 2) != Some(42) {
        return output;
    }
    let Some(ifd) = u32_at(base + 4)
        .and_then(|v| usize::try_from(v).ok())
        .and_then(|v| base.checked_add(v))
    else {
        return output;
    };
    let Some(count) = u16_at(ifd).map(usize::from) else {
        return output;
    };
    for i in 0..count {
        let Some(entry) = i.checked_mul(12).and_then(|n| ifd.checked_add(2 + n)) else {
            break;
        };
        if u16_at(entry) == Some(0x0112) {
            let normal = if little {
                1u16.to_le_bytes()
            } else {
                1u16.to_be_bytes()
            };
            if let Some(slot) = output.get_mut(entry + 8..entry + 10) {
                slot.copy_from_slice(&normal);
            }
            break;
        }
    }
    output
}

fn insert_jpeg_exif(mut jpeg: Vec<u8>, exif: &[u8]) -> Result<Vec<u8>, &'static str> {
    if jpeg.get(..2) != Some(&[0xff, 0xd8]) {
        return Err("Đầu ra không phải JPEG hợp lệ.");
    }
    let segment_len = exif
        .len()
        .checked_add(2)
        .filter(|size| *size <= u16::MAX as usize)
        .ok_or("EXIF quá lớn.")?;
    let mut output = Vec::with_capacity(jpeg.len() + exif.len() + 4);
    output.extend_from_slice(&jpeg[..2]);
    output.extend_from_slice(&[0xff, 0xe1]);
    output.extend_from_slice(&(segment_len as u16).to_be_bytes());
    output.extend_from_slice(exif);
    output.extend_from_slice(&jpeg.split_off(2));
    Ok(output)
}

async fn read_image_request(
    multipart: Multipart,
) -> Result<(imgcli::Ops, ImageOutputOptions, Vec<(String, Bytes)>), AppError> {
    let mut multipart = multipart;
    let mut files: Vec<(String, Bytes)> = Vec::new();
    let mut fields = ImageFields::default();
    let mut total_bytes = 0usize;

    while let Some(field) = multipart.next_field().await? {
        let field_name = field.name().unwrap_or_default().to_string();
        if field_name == "files" {
            if files.len() >= 100 {
                return Err(AppError::PayloadTooLarge(
                    "Có thể xử lý tối đa 100 ảnh mỗi lần.".into(),
                ));
            }
            let name = field
                .file_name()
                .map(str::to_string)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("image-{}", files.len() + 1));
            let bytes = field.bytes().await?;
            if bytes.len() > 32 * 1024 * 1024 {
                return Err(AppError::PayloadTooLarge(format!(
                    "Ảnh {name} vượt giới hạn 32 MiB."
                )));
            }
            total_bytes += bytes.len();
            if total_bytes > 128 * 1024 * 1024 {
                return Err(AppError::PayloadTooLarge(
                    "Tổng dung lượng ảnh tối đa 128 MiB mỗi lần.".into(),
                ));
            }
            files.push((name, bytes));
            continue;
        }
        let slot = match field_name.as_str() {
            "resize" => &mut fields.resize,
            "width" => &mut fields.width,
            "height" => &mut fields.height,
            "crop" => &mut fields.crop,
            "grayscale" => &mut fields.grayscale,
            "brightness" => &mut fields.brightness,
            "sharpen" => &mut fields.sharpen,
            "contrast" => &mut fields.contrast,
            "rotate" => &mut fields.rotate,
            "flip_horizontal" => &mut fields.flip_horizontal,
            "flip_vertical" => &mut fields.flip_vertical,
            "output_format" => &mut fields.output_format,
            "quality" => &mut fields.quality,
            "denoise" => &mut fields.denoise,
            "white_balance" => &mut fields.white_balance,
            "auto_orient" => &mut fields.auto_orient,
            "keep_metadata" => &mut fields.keep_metadata,
            _ => continue, // unknown fields are ignored
        };
        *slot = Some(field.text().await?);
    }

    let ops = build_ops(&fields)?;
    let output = build_output_options(&fields)?;
    if files.is_empty() {
        return Err(AppError::BadRequest(
            "Chưa có ảnh nào được gửi lên (cần ít nhất một trường `files`).".into(),
        ));
    }

    Ok((ops, output, files))
}

async fn images_process(
    multipart: Result<Multipart, MultipartRejection>,
) -> Result<Json<ImagesResponse>, AppError> {
    let (ops, output_options, files) = read_image_request(multipart?).await?;
    let operation = OperationGuard::new();
    let cancelled = operation.token();
    let response = tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let results: Vec<ImageResult> = files
            .par_iter()
            .map(|(name, bytes)| {
                if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                    ImageResult::failed(name.clone(), "Đã hủy xử lý.".into())
                } else {
                    process_image(name, bytes, &ops, output_options)
                }
            })
            .collect();
        let elapsed = elapsed_ms(start);
        let ok = results.iter().filter(|r| r.ok).count();
        ImagesResponse {
            elapsed_ms: elapsed,
            ok,
            failed: results.len() - ok,
            format: output_options.format.extension().into(),
            results,
        }
    })
    .await?;
    operation.finish();
    Ok(Json(response))
}

async fn images_archive(
    multipart: Result<Multipart, MultipartRejection>,
) -> Result<impl IntoResponse, AppError> {
    let (ops, output_options, files) = read_image_request(multipart?).await?;
    let operation = OperationGuard::new();
    let cancelled = operation.token();
    let bytes = tokio::task::spawn_blocking(move || {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut names = std::collections::HashSet::new();
        let mut successes = 0usize;
        for (name, source) in &files {
            if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(AppError::BadRequest("Đã hủy xử lý.".into()));
            }
            let result = process_image(name, source, &ops, output_options);
            if !result.ok {
                continue;
            }
            let Some(data_url) = result.data_url else {
                continue;
            };
            let prefix = format!("data:{};base64,", output_options.format.mime());
            let encoded = data_url.strip_prefix(&prefix).unwrap_or_default();
            let encoded = BASE64
                .decode(encoded)
                .map_err(|e| AppError::Internal(format!("encoding image archive: {e}")))?;
            let stem = Path::new(name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("image");
            let safe_stem: String = stem
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || "-_".contains(c) {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let mut entry = format!("{safe_stem}_out.{}", output_options.format.extension());
            let mut suffix = 2usize;
            while !names.insert(entry.clone()) {
                entry = format!(
                    "{safe_stem}_out_{suffix}.{}",
                    output_options.format.extension()
                );
                suffix += 1;
            }
            archive
                .start_file(entry, options)
                .map_err(|e| AppError::Internal(format!("creating ZIP entry: {e}")))?;
            archive
                .write_all(&encoded)
                .map_err(|e| AppError::Internal(format!("writing ZIP entry: {e}")))?;
            successes += 1;
        }
        if successes == 0 {
            return Err(AppError::BadRequest(
                "Không có ảnh hợp lệ để đóng gói.".into(),
            ));
        }
        archive
            .finish()
            .map(|cursor| cursor.into_inner())
            .map_err(|e| AppError::Internal(format!("finishing ZIP archive: {e}")))
    })
    .await??;
    operation.finish();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("attachment; filename=\"processed-images.zip\""),
    );
    Ok((headers, Body::from(bytes)))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_app;
    use axum::body::{to_bytes, Body};
    use axum::http::{Request, StatusCode};
    use axum::response::Response;
    use tower::ServiceExt;

    async fn call(req: Request<Body>) -> Response {
        test_app().await.oneshot(req).await.unwrap()
    }

    async fn body_bytes(resp: Response) -> Vec<u8> {
        to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec()
    }

    async fn json_of(resp: Response) -> serde_json::Value {
        let bytes = body_bytes(resp).await;
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| panic!("body is not JSON: {:?}", String::from_utf8_lossy(&bytes)))
    }

    fn post_json(uri: &str, body: serde_json::Value) -> Request<Body> {
        Request::post(uri)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    fn post_raw(uri: &str, body: Vec<u8>) -> Request<Body> {
        Request::post(uri)
            .header("content-type", "application/octet-stream")
            .body(Body::from(body))
            .unwrap()
    }

    fn header(resp: &Response, name: &str) -> String {
        resp.headers()
            .get(name)
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default()
    }

    /// A unique, empty temp directory.
    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "webserver-api-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // --- segments ---

    #[test]
    fn segments_split_plain_and_hits() {
        let segs = segments("the quick fox", &[(4, 9)]);
        assert_eq!(
            segs,
            vec![
                Segment {
                    t: "the ".into(),
                    m: false
                },
                Segment {
                    t: "quick".into(),
                    m: true
                },
                Segment {
                    t: " fox".into(),
                    m: false
                },
            ]
        );
        // Adjacent hits at the start/end produce no empty runs.
        let segs = segments("oo", &[(0, 1), (1, 2)]);
        assert_eq!(segs.len(), 2);
        assert!(segs.iter().all(|s| s.m && !s.t.is_empty()));
        // Inverted lines (no spans) are one plain run; empty lines are no runs.
        assert_eq!(
            segments("abc", &[]),
            vec![Segment {
                t: "abc".into(),
                m: false
            }]
        );
        assert!(segments("", &[]).is_empty());
    }

    #[test]
    fn long_lines_are_cut_at_400_chars_with_ellipsis() {
        // Multi-byte chars: the cut must count chars, not bytes.
        let line = "é".repeat(390) + "HIT" + &"x".repeat(50);
        let start = "é".len() * 390;
        let segs = segments(&line, &[(start, start + 3)]);
        let text: String = segs.iter().map(|s| s.t.as_str()).collect();
        assert_eq!(text.chars().count(), 401);
        assert!(text.ends_with('…'));
        assert_eq!(
            segs[1],
            Segment {
                t: "HIT".into(),
                m: true
            }
        );
        assert_eq!(segs.last().unwrap().t, "x".repeat(7) + "…");

        // Exactly 400 chars is not cut.
        let line = "a".repeat(400);
        assert_eq!(segments(&line, &[])[0].t, line);
    }

    // --- content-disposition ---

    #[test]
    fn filenames_are_sanitized() {
        assert_eq!(sanitize_name("a\"b/c\\d\r\ne.txt"), "abcde.txt");
        assert_eq!(sanitize_name("  "), "file");
        assert_eq!(decompressed_name("notes.txt.HUF"), "notes.txt");
        assert_eq!(decompressed_name("notes.txt"), "notes.txt.out");
        assert_eq!(decompressed_name(".huf"), ".huf.out");
        assert_eq!(
            content_disposition("a.txt.huf").to_str().unwrap(),
            "attachment; filename=\"a.txt.huf\""
        );
        assert_eq!(
            content_disposition("bản.txt").to_str().unwrap(),
            "attachment; filename=\"b_n.txt\"; filename*=UTF-8''b%E1%BA%A3n.txt"
        );
    }

    // --- grep ---

    #[tokio::test]
    async fn grep_happy_path_returns_hit_segments() {
        let dir = temp_dir("grep");
        std::fs::write(dir.join("a.txt"), "alpha\nthe needle here\nomega\n").unwrap();
        let resp = call(post_json(
            "/api/grep",
            serde_json::json!({ "pattern": "need\\w+", "path": dir.display().to_string() }),
        ))
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let json = json_of(resp).await;
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(json["files_scanned"], 1);
        assert_eq!(json["files_matched"], 1);
        assert_eq!(json["total_matches"], 1);
        assert_eq!(json["truncated"], false);
        assert!(json["elapsed_ms"].is_u64());
        assert_eq!(json["errors"], serde_json::json!([]));
        let m = &json["matches"][0];
        assert_eq!(m["line"], 2);
        assert!(m["path"].as_str().unwrap().ends_with("a.txt"));
        let segs = m["segments"].as_array().unwrap();
        assert!(
            segs.iter().any(|s| s["m"] == true && s["t"] == "needle"),
            "{segs:?}"
        );
    }

    #[tokio::test]
    async fn grep_applies_file_globs_and_returns_context_lines() {
        let dir =
            std::env::temp_dir().join(format!("webserver-grep-context-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "before\nHIT one\nHIT two\nafter\n").unwrap();
        std::fs::write(dir.join("src/ignored.rs"), "HIT excluded\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "HIT ignored\n").unwrap();
        let request = serde_json::json!({
            "pattern": "HIT", "path": dir.to_string_lossy(), "include_globs": ["**/*.rs"],
            "exclude_globs": ["src/ignored.rs"], "context_before": 1, "context_after": 1
        });
        let response = json_of(call(post_json("/api/grep", request)).await).await;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(response["total_matches"], 2);
        assert!(response["matches"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["path"].as_str().unwrap().ends_with("main.rs")));
        assert_eq!(response["matches"][0]["before"][0]["text"], "before");
        assert_eq!(response["matches"][0]["after"].as_array().unwrap().len(), 0);
        assert_eq!(
            response["matches"][1]["before"].as_array().unwrap().len(),
            0
        );
        assert_eq!(response["matches"][1]["after"][0]["text"], "after");
    }

    #[tokio::test]
    async fn grep_invalid_regex_is_json_400() {
        let resp = call(post_json(
            "/api/grep",
            serde_json::json!({ "pattern": "(" }),
        ))
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let json = json_of(resp).await;
        assert!(
            json["error"].as_str().unwrap().contains("invalid pattern"),
            "{json}"
        );
    }

    #[tokio::test]
    async fn grep_missing_path_is_json_400() {
        let resp = call(post_json(
            "/api/grep",
            serde_json::json!({ "pattern": "x", "path": "definitely/not/here/xyz" }),
        ))
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(json_of(resp).await["error"].is_string());
    }

    #[tokio::test]
    async fn grep_bad_body_is_json_400() {
        let resp = call(post_json("/api/grep", serde_json::json!({ "path": "." }))).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(json_of(resp).await["error"].is_string());
    }

    #[tokio::test]
    async fn indexed_search_builds_project_and_finds_symbols_and_json_keys() {
        let root = temp_dir("index-api");
        std::fs::write(root.join("lib.rs"), "pub async fn indexed_hello() {}\n").unwrap();
        std::fs::write(root.join("settings.json"), "{\"feature_flag\": true}").unwrap();
        let app = crate::test_support::test_app().await;
        let built = app
            .clone()
            .oneshot(post_json(
                "/api/index/build",
                serde_json::json!({"root": root}),
            ))
            .await
            .unwrap();
        assert_eq!(built.status(), StatusCode::OK);
        let mut symbols = serde_json::Value::Null;
        for _ in 0..100 {
            let response = app
                .clone()
                .oneshot(post_json(
                    "/api/index/search",
                    serde_json::json!({"root": root, "query": "indexed_hello", "mode": "symbols"}),
                ))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            symbols = json_of(response).await;
            if !symbols["hits"].as_array().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(symbols["hits"][0]["symbol"], "indexed_hello");
        let key = app
            .oneshot(post_json(
                "/api/index/search",
                serde_json::json!({"root": root, "query": "feature_flag", "mode": "symbols"}),
            ))
            .await
            .unwrap();
        assert_eq!(json_of(key).await["hits"][0]["kind"], "key");
        std::fs::remove_dir_all(root).unwrap();
    }

    // --- squeeze ---

    #[tokio::test]
    async fn squeeze_compress_decompress_roundtrip() {
        let original: Vec<u8> = b"hello hello hello huffman world\n".repeat(50);

        let resp = call(post_raw(
            "/api/squeeze/compress?name=notes.txt",
            original.clone(),
        ))
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(header(&resp, "content-type"), "application/octet-stream");
        assert_eq!(header(&resp, "x-verified"), "true");
        assert_eq!(header(&resp, "x-original-size"), original.len().to_string());
        assert!(header(&resp, "x-elapsed-ms").parse::<u64>().is_ok());
        assert_eq!(
            header(&resp, "content-disposition"),
            "attachment; filename=\"notes.txt.huf\""
        );
        let out_size = header(&resp, "x-output-size");
        let packed = body_bytes(resp).await;
        assert_eq!(out_size, packed.len().to_string());
        assert!(packed.len() < original.len());

        let resp = call(post_raw(
            "/api/squeeze/decompress?name=notes.txt.huf",
            packed.clone(),
        ))
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(header(&resp, "x-verified"), "");
        assert_eq!(header(&resp, "x-original-size"), packed.len().to_string());
        assert_eq!(
            header(&resp, "content-disposition"),
            "attachment; filename=\"notes.txt\""
        );
        assert_eq!(body_bytes(resp).await, original);
    }

    #[tokio::test]
    async fn squeeze_decompress_garbage_is_json_400() {
        let resp = call(post_raw(
            "/api/squeeze/decompress",
            b"not a huf file".to_vec(),
        ))
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(json_of(resp).await["error"]
            .as_str()
            .unwrap()
            .contains("không phải file .huf"));

        // Right magic, truncated body: a "damaged file" message instead.
        let mut packed = squeeze::compress(b"some text long enough to need several bytes");
        packed.truncate(packed.len() - 3);
        let resp = call(post_raw("/api/squeeze/decompress", packed)).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let err = json_of(resp).await["error"].as_str().unwrap().to_string();
        assert!(err.contains("bị hỏng"), "{err}");
    }

    // --- logs ---

    #[tokio::test]
    async fn logs_analyze_counts_parsed_and_unparsed() {
        let log = "1.1.1.1 - - [10/Oct/2000:13:55:36 -0700] \"GET /a HTTP/1.0\" 200 10\n\
                   this line is not a log entry\n\
                   2.2.2.2 - - [10/Oct/2000:14:00:00 -0700] \"GET /b HTTP/1.0\" 404 5 \"-\" \"ua\"\n";
        let resp = call(post_raw("/api/logs/analyze?top=5&format=auto", log.into())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let json = json_of(resp).await;
        assert_eq!(json["report"]["total_lines"], 3);
        assert_eq!(json["report"]["parsed"], 2);
        assert_eq!(json["report"]["unparsed"], 1);
        assert_eq!(json["input_bytes"], log.len());
        assert!(json["elapsed_ms"].is_u64());
    }

    #[tokio::test]
    async fn logs_analyze_filters_by_valid_date_range() {
        let log = concat!(
            "1.1.1.1 - - [10/Oct/2000:13:55:36 -0700] \"GET /old HTTP/1.0\" 200 10\n",
            "2.2.2.2 - - [11/Oct/2000:14:00:00 -0700] \"GET /new HTTP/1.0\" 404 5\n"
        );
        let response = call(post_raw(
            "/api/logs/analyze?format=common&from=2000-10-11&to=2000-10-11",
            log.as_bytes().to_vec(),
        ))
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        let json = json_of(response).await;
        assert_eq!(json["report"]["parsed"], 1);
        assert_eq!(json["filtered_lines"], 1);
        assert_eq!(json["from"], "2000-10-11");
    }

    #[tokio::test]
    async fn logs_analyze_rejects_invalid_or_reversed_date_range() {
        for uri in [
            "/api/logs/analyze?from=2025-02-29",
            "/api/logs/analyze?from=2025-02-02&to=2025-02-01",
        ] {
            let response = call(post_raw(uri, b"".to_vec())).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
            assert!(json_of(response).await["error"].is_string());
        }
    }

    #[tokio::test]
    async fn logs_compare_requires_both_files() {
        let response = call(multipart_request_to("/api/logs/compare", &[])).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(json_of(response).await["error"].is_string());
    }

    #[tokio::test]
    async fn logs_compare_reports_request_and_error_rate_deltas() {
        let baseline = b"1.1.1.1 - - [10/Oct/2000:13:55:36 -0700] \"GET /a HTTP/1.0\" 200 10\n";
        let current = b"1.1.1.1 - - [10/Oct/2000:13:55:36 -0700] \"GET /a HTTP/1.0\" 500 20\n\
                         2.2.2.2 - - [10/Oct/2000:13:56:36 -0700] \"GET /b HTTP/1.0\" 404 5\n";
        let request = multipart_request_to(
            "/api/logs/compare",
            &[
                Part::Upload("baseline", "before.log", baseline),
                Part::Upload("current", "after.log", current),
                Part::Text("format", "common"),
            ],
        );
        let response = call(request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let json = json_of(response).await;
        assert_eq!(json["request_delta"], 1);
        assert_eq!(json["baseline_error_rate"], 0.0);
        assert_eq!(json["current_error_rate"], 100.0);
        assert!(!json["alerts"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn logs_bad_format_or_top_is_json_400() {
        for uri in [
            "/api/logs/analyze?format=apache",
            "/api/logs/analyze?top=abc",
        ] {
            let resp = call(post_raw(uri, b"x\n".to_vec())).await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{uri}");
            assert!(json_of(resp).await["error"].is_string());
        }
    }

    // --- images ---

    const BOUNDARY: &str = "XBOUNDARYX";

    enum Part<'a> {
        File(&'a str, &'a [u8]),
        Upload(&'a str, &'a str, &'a [u8]),
        Text(&'a str, &'a str),
    }

    fn multipart_request(parts: &[Part]) -> Request<Body> {
        multipart_request_to("/api/images/process", parts)
    }

    fn multipart_request_to(uri: &str, parts: &[Part]) -> Request<Body> {
        let mut body: Vec<u8> = Vec::new();
        for part in parts {
            body.extend_from_slice(format!("--{BOUNDARY}\r\n").as_bytes());
            match part {
                Part::File(name, bytes) => {
                    body.extend_from_slice(
                        format!(
                            "Content-Disposition: form-data; name=\"files\"; filename=\"{name}\"\r\n\
                             Content-Type: application/octet-stream\r\n\r\n"
                        )
                        .as_bytes(),
                    );
                    body.extend_from_slice(bytes);
                }
                Part::Upload(field, filename, bytes) => {
                    body.extend_from_slice(
                        format!("Content-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
                    );
                    body.extend_from_slice(bytes);
                }
                Part::Text(name, value) => {
                    body.extend_from_slice(
                        format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}")
                            .as_bytes(),
                    );
                }
            }
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
        Request::post(uri)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={BOUNDARY}"),
            )
            .body(Body::from(body))
            .unwrap()
    }

    fn tiny_png(w: u32, h: u32) -> Vec<u8> {
        let img =
            image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8 * 20, y as u8 * 20, 128]));
        encode_png(&DynamicImage::ImageRgb8(img)).unwrap()
    }

    #[tokio::test]
    async fn images_process_mixed_batch() {
        let png = tiny_png(8, 6);
        let req = multipart_request(&[
            Part::File("dot.png", &png),
            Part::File("junk.bin", b"definitely not an image"),
            Part::Text("width", "4"),
            Part::Text("grayscale", "true"),
        ]);
        let resp = call(req).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let json = json_of(resp).await;
        assert_eq!(json["ok"], 1);
        assert_eq!(json["failed"], 1);
        assert!(json["elapsed_ms"].is_u64());

        let good = &json["results"][0];
        assert_eq!(good["name"], "dot.png");
        assert_eq!(good["ok"], true);
        assert_eq!(
            (good["in_w"].as_u64(), good["in_h"].as_u64()),
            (Some(8), Some(6))
        );
        assert_eq!(
            (good["out_w"].as_u64(), good["out_h"].as_u64()),
            (Some(4), Some(3))
        );
        let url = good["data_url"].as_str().unwrap();
        let b64 = url.strip_prefix("data:image/png;base64,").unwrap();
        let decoded = BASE64.decode(b64).unwrap();
        assert_eq!(good["out_bytes"].as_u64(), Some(decoded.len() as u64));
        let back = image::load_from_memory(&decoded).unwrap();
        assert_eq!(back.dimensions(), (4, 3));

        let bad = &json["results"][1];
        assert_eq!(bad["name"], "junk.bin");
        assert_eq!(bad["ok"], false);
        assert!(bad["error"].is_string());
    }

    #[tokio::test]
    async fn images_sharpen_option_changes_pixels_and_keeps_dimensions() {
        let png = tiny_png(8, 6);
        let resp = call(multipart_request(&[
            Part::File("soft-edge.png", &png),
            Part::Text("sharpen", "true"),
            Part::Text("contrast", "20"),
            Part::Text("rotate", "90"),
        ]))
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let json = json_of(resp).await;
        let result = &json["results"][0];
        assert_eq!(result["ok"], true);
        assert_eq!(
            (result["out_w"].as_u64(), result["out_h"].as_u64()),
            (Some(6), Some(8))
        );
        let encoded = result["data_url"]
            .as_str()
            .unwrap()
            .strip_prefix("data:image/png;base64,")
            .unwrap();
        let processed = BASE64.decode(encoded).unwrap();
        assert_ne!(processed, png, "sharpen option must affect image pixels");
    }

    #[tokio::test]
    async fn images_can_export_jpeg_and_webp_in_requested_format() {
        let png = tiny_png(8, 6);
        for (format, extension, quality, mime) in [
            ("jpeg", "jpg", "72", "data:image/jpeg;base64,"),
            ("webp", "webp", "90", "data:image/webp;base64,"),
        ] {
            let resp = call(multipart_request(&[
                Part::File("sample.png", &png),
                Part::Text("output_format", format),
                Part::Text("quality", quality),
            ]))
            .await;
            assert_eq!(resp.status(), StatusCode::OK);
            let json = json_of(resp).await;
            let result = &json["results"][0];
            assert_eq!(result["format"], extension);
            let encoded = result["data_url"].as_str().unwrap();
            assert!(encoded.starts_with(mime), "{encoded}");
            let decoded = BASE64.decode(encoded.strip_prefix(mime).unwrap()).unwrap();
            assert_eq!(
                image::load_from_memory(&decoded).unwrap().dimensions(),
                (8, 6)
            );
        }
    }

    #[test]
    fn jpeg_exif_is_stripped_by_default_or_preserved_with_normalized_orientation() {
        let mut tiff = b"II".to_vec();
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&6u16.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let mut exif = b"Exif\0\0".to_vec();
        exif.extend_from_slice(&tiff);
        let mut cursor = Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new(&mut cursor)
            .encode_image(&DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
                3,
                2,
                image::Rgb([120, 80, 40]),
            )))
            .unwrap();
        let source = insert_jpeg_exif(cursor.into_inner(), &exif).unwrap();
        assert_eq!(imgcli::jpeg_exif_orientation(&source), Some(6));
        let base_ops = imgcli::Ops::default();
        let stripped = process_image(
            "source.jpg",
            &source,
            &base_ops,
            ImageOutputOptions {
                format: OutputFormat::Jpeg,
                quality: 85,
                keep_metadata: false,
                auto_orient: true,
            },
        );
        let preserved = process_image(
            "source.jpg",
            &source,
            &base_ops,
            ImageOutputOptions {
                format: OutputFormat::Jpeg,
                quality: 85,
                keep_metadata: true,
                auto_orient: true,
            },
        );
        let stripped_bytes = BASE64
            .decode(stripped.data_url.unwrap().split_once(',').unwrap().1)
            .unwrap();
        let preserved_bytes = BASE64
            .decode(preserved.data_url.unwrap().split_once(',').unwrap().1)
            .unwrap();
        assert!(imgcli::jpeg_exif_payload(&stripped_bytes).is_none());
        assert_eq!(imgcli::jpeg_exif_orientation(&preserved_bytes), Some(1));
        assert_eq!(
            image::load_from_memory(&preserved_bytes)
                .unwrap()
                .dimensions(),
            (2, 3)
        );
    }

    #[tokio::test]
    async fn images_archive_returns_valid_png_entries_with_safe_unique_names() {
        let png = tiny_png(8, 6);
        let resp = call(multipart_request_to(
            "/api/images/archive",
            &[
                Part::File("../photo.png", &png),
                Part::File("photo.png", &png),
                Part::File("broken.bin", b"not an image"),
                Part::Text("width", "4"),
            ],
        ))
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "application/zip");
        let archive_bytes = body_bytes(resp).await;
        let mut archive = zip::ZipArchive::new(Cursor::new(archive_bytes)).unwrap();
        assert_eq!(archive.len(), 2);
        let mut names = Vec::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).unwrap();
            names.push(entry.name().to_string());
            let mut png_bytes = Vec::new();
            entry.read_to_end(&mut png_bytes).unwrap();
            assert_eq!(
                image::load_from_memory(&png_bytes).unwrap().dimensions(),
                (4, 3)
            );
        }
        names.sort();
        assert_eq!(names, ["photo_out.png", "photo_out_2.png"]);
    }

    #[tokio::test]
    async fn images_archive_rejects_when_no_image_can_be_processed() {
        let resp = call(multipart_request_to(
            "/api/images/archive",
            &[Part::File("broken.bin", b"not an image")],
        ))
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(json_of(resp).await["error"]
            .as_str()
            .unwrap()
            .contains("Không có ảnh hợp lệ"));
    }

    #[tokio::test]
    async fn images_bad_crop_is_json_400() {
        let png = tiny_png(4, 4);
        let req = multipart_request(&[Part::File("a.png", &png), Part::Text("crop", "1,2,3")]);
        let resp = call(req).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let err = json_of(resp).await["error"].as_str().unwrap().to_string();
        assert!(err.contains("Vùng cắt \"1,2,3\""), "{err}");
        assert!(!err.contains("--crop"), "CLI wording leaked: {err}");
    }

    #[tokio::test]
    async fn images_option_errors_are_vietnamese() {
        let png = tiny_png(4, 4);
        for (field, value, needle) in [
            ("width", "0", "Rộng phải lớn hơn 0"),
            ("height", "abc", "Cao \"abc\" không hợp lệ"),
            ("crop", "0,0,x,4", "\"x\" không phải số"),
            ("crop", "0,0,0,4", "phải lớn hơn 0"),
            ("resize", "800", "RộngxCao"),
            ("brightness", "1.5", "Độ sáng"),
            ("sharpen", "maybe", "Tăng độ nét"),
            ("contrast", "101", "Tương phản"),
            ("rotate", "45", "Góc xoay"),
            ("flip_horizontal", "maybe", "Lật ngang"),
            ("output_format", "bmp", "Định dạng đầu ra"),
            ("quality", "0", "Chất lượng"),
            ("grayscale", "maybe", "Ảnh xám"),
        ] {
            let req = multipart_request(&[Part::File("a.png", &png), Part::Text(field, value)]);
            let resp = call(req).await;
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{field}={value}");
            let err = json_of(resp).await["error"].as_str().unwrap().to_string();
            assert!(err.contains(needle), "{field}={value}: {err}");
        }
    }

    #[tokio::test]
    async fn images_reject_metadata_preservation_for_non_jpeg_output() {
        let png = tiny_png(2, 2);
        let response = call(multipart_request(&[
            Part::File("small.png", &png),
            Part::Text("keep_metadata", "true"),
        ]))
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(json_of(response).await["error"]
            .as_str()
            .unwrap()
            .contains("JPEG"));
    }

    #[tokio::test]
    async fn images_per_file_errors_are_vietnamese() {
        let png = tiny_png(4, 4);
        let req = multipart_request(&[
            Part::File("junk.bin", b"definitely not an image"),
            Part::File("a.png", &png),
            Part::Text("crop", "10,10,2,2"),
        ]);
        let json = json_of(call(req).await).await;
        let junk = json["results"][0]["error"].as_str().unwrap();
        assert!(junk.contains("Không nhận ra định dạng ảnh"), "{junk}");
        let outside = json["results"][1]["error"].as_str().unwrap();
        assert!(outside.contains("vùng cắt nằm ngoài ảnh 4x4"), "{outside}");
    }

    #[tokio::test]
    async fn images_without_files_or_multipart_is_json_400() {
        let resp = call(multipart_request(&[Part::Text("width", "4")])).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(json_of(resp).await["error"].is_string());

        let resp = call(post_raw("/api/images/process", b"x".to_vec())).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(json_of(resp).await["error"].is_string());
    }
}
