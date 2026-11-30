//! `/api/*` — the dashboard's tool endpoints (contract: docs/SPEC-dashboard.md,
//! "HTTP API"). Every tool call runs inside `tokio::task::spawn_blocking`, and
//! `elapsed_ms` measures only that tool work (not the upload).

use std::fs::File;
use std::io::{BufReader, BufWriter, Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Instant;

use axum::{
    body::{Body, Bytes},
    extract::{
        multipart::{Multipart, MultipartRejection},
        rejection::{BytesRejection, JsonRejection, QueryRejection},
        Query,
    },
    http::{header, HeaderMap, HeaderName, HeaderValue},
    response::IntoResponse,
    routing::post,
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use image::{DynamicImage, GenericImageView, ImageFormat};
use loganalyzer::parser::LogFormat;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::AppError;
use crate::spool;

/// Longest grep line (in chars) returned before it is cut and ends with `…`.
const MAX_LINE_CHARS: usize = 400;

/// Largest upload `/api/squeeze/*` accepts. These routes stream through temp
/// files (memory stays constant), so the cap only bounds temp disk use.
pub const SQUEEZE_MAX_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// The `/api` routes (mounted under `/api` by `main::app`).
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/grep", post(grep))
        .route("/squeeze/compress", post(squeeze_compress))
        .route("/squeeze/decompress", post(squeeze_decompress))
        .route("/logs/analyze", post(logs_analyze))
        .route("/images/process", post(images_process))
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

    let response = tokio::task::spawn_blocking(move || {
        let root = PathBuf::from(&path);
        if !root.exists() {
            return Err(AppError::BadRequest(format!("path not found: {path}")));
        }
        let opts = minigrep::SearchOptions {
            ignore_case: req.ignore_case,
            invert: req.invert,
            include_hidden: req.hidden,
            max_matches: req.max_matches,
        };
        let start = Instant::now();
        let summary = minigrep::search(std::slice::from_ref(&root), &re, &opts);
        let elapsed = elapsed_ms(start);

        let matches = summary
            .matches
            .iter()
            .map(|m| GrepMatch {
                path: m.path.display().to_string(),
                line: m.line_no,
                segments: segments(&m.text, &m.spans),
            })
            .collect();
        Ok(GrepResponse {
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

    let (output, stats, elapsed, verified) = tokio::task::spawn_blocking(move || {
        let output = spool::TempPath::new("huf").map_err(io_err("creating temp file"))?;
        let start = Instant::now();
        let src = File::open(input.path()).map_err(io_err("reading upload"))?;
        let dst = File::create(output.path()).map_err(io_err("creating result file"))?;
        let stats = squeeze::compress_stream(&mut BufReader::new(src), BufWriter::new(dst))
            .map_err(io_err("compressing"))?;
        let elapsed = elapsed_ms(start);

        // Verify outside the timed region: decompress(compress(x)) == x,
        // streaming both sides.
        let packed = File::open(output.path()).map_err(io_err("reading result file"))?;
        let original = File::open(input.path()).map_err(io_err("reading upload"))?;
        let mut cmp = spool::CompareWriter::new(original);
        let verified = squeeze::decompress_stream(BufReader::new(packed), &mut cmp).is_ok()
            && cmp.finish().unwrap_or(false);
        Ok::<_, AppError>((output, stats, elapsed, verified))
    })
    .await??;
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
        let stats =
            squeeze::decompress_stream(BufReader::new(src), BufWriter::new(dst)).map_err(|e| {
                AppError::BadRequest(format!("File .huf bị hỏng hoặc thiếu dữ liệu ({e:#})."))
            })?;
        Ok::<_, AppError>((output, stats, elapsed_ms(start)))
    })
    .await??;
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
}

#[derive(Debug, Serialize)]
struct LogsResponse {
    report: loganalyzer::Report,
    elapsed_ms: u64,
    input_bytes: usize,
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
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<LogsResponse>, AppError> {
    let Query(q) = query?;
    let input = body?;
    let format = parse_log_format(q.format.as_deref().unwrap_or("auto"))?;
    let top = q.top.unwrap_or(10).clamp(1, 100) as usize;
    let input_bytes = input.len();

    let (report, elapsed) = tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let mut analyzer = loganalyzer::Analyzer::new(format);
        analyzer
            .feed(Cursor::new(&input[..]))
            .map_err(|e| AppError::Internal(format!("reading log input: {e}")))?;
        let report = analyzer.report(top);
        Ok::<_, AppError>((report, elapsed_ms(start)))
    })
    .await??;
    Ok(Json(LogsResponse {
        report,
        elapsed_ms: elapsed,
        input_bytes,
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
}

/// Trimmed value, or `None` when absent/blank.
fn non_blank(v: &Option<String>) -> Option<&str> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty())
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
    let grayscale = match non_blank(&f.grayscale)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        None | Some("false" | "0" | "off" | "no") => false,
        Some("true" | "1" | "on" | "yes") => true,
        Some(other) => {
            return Err(AppError::BadRequest(format!(
                "Ảnh xám \"{other}\" không hợp lệ: dùng true hoặc false."
            )))
        }
    };
    let brightness = non_blank(&f.brightness)
        .map(|s| {
            s.parse::<i32>().map_err(|_| {
                AppError::BadRequest(format!("Độ sáng \"{s}\" không hợp lệ: cần một số nguyên."))
            })
        })
        .transpose()?;
    Ok(imgcli::Ops {
        resize,
        crop,
        grayscale,
        brightness,
    })
}

#[derive(Debug, Serialize)]
struct ImageResult {
    name: String,
    ok: bool,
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
}

impl ImageResult {
    fn failed(name: String, error: String) -> Self {
        ImageResult {
            name,
            ok: false,
            error: Some(error),
            in_w: None,
            in_h: None,
            out_w: None,
            out_h: None,
            out_bytes: None,
            data_url: None,
        }
    }
}

#[derive(Debug, Serialize)]
struct ImagesResponse {
    elapsed_ms: u64,
    ok: usize,
    failed: usize,
    results: Vec<ImageResult>,
}

/// Encode as PNG; float/odd color types fall back to RGBA8.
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
fn process_image(name: &str, bytes: &[u8], ops: &imgcli::Ops) -> ImageResult {
    let run = || -> Result<ImageResult, String> {
        let img = image::load_from_memory(bytes).map_err(|e| decode_error_vi(&e))?;
        let (in_w, in_h) = img.dimensions();
        let out = imgcli::apply(img, ops);
        let (out_w, out_h) = out.dimensions();
        if out_w == 0 || out_h == 0 {
            return Err(format!(
                "Kết quả rỗng ({out_w}x{out_h}): vùng cắt nằm ngoài ảnh {in_w}x{in_h}."
            ));
        }
        let png = encode_png(&out).map_err(|e| format!("Không ghi được ảnh PNG: {e}"))?;
        Ok(ImageResult {
            name: name.to_string(),
            ok: true,
            error: None,
            in_w: Some(in_w),
            in_h: Some(in_h),
            out_w: Some(out_w),
            out_h: Some(out_h),
            out_bytes: Some(png.len()),
            data_url: Some(format!("data:image/png;base64,{}", BASE64.encode(&png))),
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

async fn images_process(
    multipart: Result<Multipart, MultipartRejection>,
) -> Result<Json<ImagesResponse>, AppError> {
    let mut multipart = multipart?;
    let mut files: Vec<(String, Bytes)> = Vec::new();
    let mut fields = ImageFields::default();

    while let Some(field) = multipart.next_field().await? {
        let field_name = field.name().unwrap_or_default().to_string();
        if field_name == "files" {
            let name = field
                .file_name()
                .map(str::to_string)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("image-{}", files.len() + 1));
            files.push((name, field.bytes().await?));
            continue;
        }
        let slot = match field_name.as_str() {
            "resize" => &mut fields.resize,
            "width" => &mut fields.width,
            "height" => &mut fields.height,
            "crop" => &mut fields.crop,
            "grayscale" => &mut fields.grayscale,
            "brightness" => &mut fields.brightness,
            _ => continue, // unknown fields are ignored
        };
        *slot = Some(field.text().await?);
    }

    let ops = build_ops(&fields)?;
    if files.is_empty() {
        return Err(AppError::BadRequest(
            "Chưa có ảnh nào được gửi lên (cần ít nhất một trường `files`).".into(),
        ));
    }

    let response = tokio::task::spawn_blocking(move || {
        let start = Instant::now();
        let results: Vec<ImageResult> = files
            .par_iter()
            .map(|(name, bytes)| process_image(name, bytes, &ops))
            .collect();
        let elapsed = elapsed_ms(start);
        let ok = results.iter().filter(|r| r.ok).count();
        ImagesResponse {
            elapsed_ms: elapsed,
            ok,
            failed: results.len() - ok,
            results,
        }
    })
    .await?;
    Ok(Json(response))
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
    fn temp_dir(tag: &str) -> PathBuf {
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
        Text(&'a str, &'a str),
    }

    fn multipart_request(parts: &[Part]) -> Request<Body> {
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
        Request::post("/api/images/process")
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
