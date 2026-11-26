# SPEC — Phase 2: web dashboard

A browser UI for all five tools, served by `webserver` at `http://127.0.0.1:3000/`.
Approved design: the interactive mockup shown to the user on 2026-11-26 (sidebar + five panels).
Phase 1 behavior (CLIs, `/health`, `/tasks`) must keep working unchanged.

## Architecture
- Each tool crate becomes **lib + thin bin**: `src/lib.rs` holds the logic, `src/main.rs` only parses args and prints.
  CLI output and exit codes must stay identical to phase 1.
- `webserver` depends on `minigrep`, `squeeze`, `loganalyzer`, `imgcli` as path deps and exposes them under `/api/*`.
- UI is three static files in `crates/webserver/ui/` (`index.html`, `style.css`, `app.js`), embedded with
  `include_str!` so the binary is self-contained. Vanilla JS, no build step, **no external CDN/fonts** (offline tool).
- CPU-heavy work runs in `tokio::task::spawn_blocking`. Image batches parallelize with `rayon` inside that.
- Server binds `127.0.0.1` only. `/api/*` body limit: 256 MiB.

## Library APIs (task 7)
`minigrep` (`crates/minigrep/src/lib.rs`):
```rust
pub fn build_regex(pattern: &str, ignore_case: bool) -> anyhow::Result<regex::Regex>;
pub fn find_spans(re: &Regex, line: &str) -> Vec<(usize, usize)>;          // byte offsets
/// Stream one file; calls `on_line(line_no, text, spans)` for each SELECTED line
/// (matching, or non-matching when invert). spans are empty for inverted lines.
/// Returns Ok(None) for a skipped binary file, else Ok(Some(selected_count)).
pub fn search_file(path: &Path, re: &Regex, invert: bool,
                   on_line: impl FnMut(usize, &str, &[(usize, usize)])) -> std::io::Result<Option<u64>>;
pub struct SearchOptions { pub ignore_case: bool, pub invert: bool, pub include_hidden: bool, pub max_matches: usize }
pub struct LineMatch { pub path: PathBuf, pub line_no: usize, pub text: String, pub spans: Vec<(usize, usize)> }
pub struct SearchSummary { pub matches: Vec<LineMatch>, pub files_scanned: usize, pub files_matched: usize,
                           pub total_matches: u64, pub truncated: bool, pub errors: Vec<String> }
/// Collects up to max_matches lines but keeps counting total_matches past the cap.
pub fn search(paths: &[PathBuf], re: &Regex, opts: &SearchOptions) -> SearchSummary;
```
`squeeze`: `pub mod huffman;` plus `pub use huffman::{compress, decompress};`.
`loganalyzer`: `pub mod parser;` plus
```rust
pub struct Analyzer { /* Stats */ }
impl Analyzer { pub fn new(format: LogFormat) -> Self;
                pub fn feed<R: BufRead>(&mut self, reader: R) -> std::io::Result<()>;   // lossy UTF-8, as today
                pub fn report(&self, top: usize) -> Report; }
pub fn render_text(report: &Report) -> String;
// Report, Ranked<K>, HourCount stay serde::Serialize with today's field names.
```
`imgcli`:
```rust
pub enum ResizeSpec { Exact(u32,u32), Width(u32), Height(u32) }
pub struct Ops { pub resize: Option<ResizeSpec>, pub crop: Option<(u32,u32,u32,u32)>, pub grayscale: bool, pub brightness: Option<i32> }
pub fn parse_resize(s: &str) -> anyhow::Result<(u32,u32)>;
pub fn parse_crop(s: &str) -> anyhow::Result<(u32,u32,u32,u32)>;
pub fn resolve_resize(resize: Option<&str>, width: Option<u32>, height: Option<u32>) -> anyhow::Result<Option<ResizeSpec>>;
pub fn apply(img: image::DynamicImage, ops: &Ops) -> image::DynamicImage;   // resize -> crop -> grayscale -> brightness
```

## HTTP API (task 8)
All errors are `{"error": "<message>"}` with a 4xx/5xx status (reuse `AppError`). All JSON is UTF-8.

| Method + path | Request | Response |
|---|---|---|
| `GET /` , `/style.css`, `/app.js` | — | embedded UI files, correct `content-type`, `cache-control: no-cache` |
| `POST /api/grep` | JSON `{pattern, path=".", ignore_case=false, invert=false, hidden=false, max_matches=500}` | `{files_scanned, files_matched, total_matches, truncated, elapsed_ms, errors:[str], matches:[{path, line, segments:[{t:str, m:bool}]}]}` |
| `POST /api/squeeze/compress?name=<file>` | raw file bytes | raw `.huf` bytes; headers `x-original-size`, `x-output-size`, `x-elapsed-ms`, `x-verified: true/false` (decompress(compress(x)) == x), `content-disposition: attachment; filename="<name>.huf"` |
| `POST /api/squeeze/decompress?name=<file>` | raw `.huf` bytes | raw original bytes; same headers (no x-verified); filename = name minus `.huf` (else `+ .out`); bad magic → 400 |
| `POST /api/logs/analyze?top=10&format=auto` | raw log bytes | `{report: <loganalyzer Report>, elapsed_ms, input_bytes}` |
| `POST /api/images/process` | `multipart/form-data`: `files` (repeated), optional text fields `resize` ("WxH"), `width`, `height`, `crop` ("x,y,w,h"), `grayscale` ("true"), `brightness` (int) | `{elapsed_ms, ok, failed, results:[{name, ok, error?, in_w, in_h, out_w, out_h, out_bytes, data_url}]}`; output always PNG, `data_url` = `data:image/png;base64,...` |

Rules:
- grep `segments` split each line into plain/hit runs so the browser never handles byte offsets. Lines longer than
  400 chars are cut at a char boundary and end with `…`. A missing path or invalid regex → 400. `path` is resolved
  against the server's working directory; paths in the response are shown as the tool prints them.
- elapsed_ms measures only the tool work (not upload). One bad image never fails the whole request.

## UI design (task 9) — implement exactly
Language: Vietnamese. Copy: sentence case, no "!", no "vui lòng", buttons verb-first.

**Tokens** (`:root`, plus dark under `@media (prefers-color-scheme: dark)`):

| token | light | dark |
|---|---|---|
| `--page` (body bg) | `#f9f9f7` | `#0d0d0d` |
| `--surface` (main panel, cards) | `#fcfcfb` | `#1a1a19` |
| `--surface-sunken` (stat tiles, sidebar active, drop zone hover) | `#f1f0ec` | `#252523` |
| `--text` | `#0b0b0b` | `#f0efec` |
| `--text-2` (secondary) | `#52514e` | `#c3c2b7` |
| `--text-3` (muted, axis, line numbers) | `#898781` | `#898781` |
| `--border` | `rgba(11,11,11,0.10)` | `rgba(255,255,255,0.10)` |
| `--border-strong` | `rgba(11,11,11,0.22)` | `rgba(255,255,255,0.22)` |
| `--accent` (primary button, focus, single-series bars) | `#2a78d6` | `#3987e5` |
| `--on-accent` | `#ffffff` | `#ffffff` |
| `--good` / `--warning` / `--critical` | `#0ca30c` / `#fab219` / `#d03b3b` | same |
| `--neutral-mark` (3xx bars) | `#898781` | `#898781` |
| `--highlight` (grep `<mark>`) | `rgba(250,178,25,0.35)` | `rgba(250,178,25,0.35)` |
| `--danger-text` | `#b42323` | `#e66767` |
| `--success-text` | `#006300` | `#0ca30c` |

Font `system-ui, -apple-system, "Segoe UI", sans-serif`; mono `ui-monospace, Consolas, monospace`. Weights 400/500 only.
Sizes: body 14px, panel title 18px/500, labels 12px `--text-2`, stat value 22px/500. Radius 8px controls, 12px cards.
Borders 1px `--border`. No shadows, no gradients. Focus: `outline: 2px solid var(--accent); outline-offset: 2px`.

**Layout:** sidebar 208px (brand "rust-toolkit" + 5 nav items with simple inline SVG icons 16px) | main column,
content max-width 1080px, padding 24px. Below 760px the sidebar becomes a horizontal scrollable nav on top.
Routing via `location.hash`: `#grep` (default), `#squeeze`, `#logs`, `#images`, `#tasks`. Active nav item: `--surface-sunken` bg + `--text`.
Each panel header: title left, a muted meta line right (e.g. "access.log · 36,5 MB · 212 ms") once a result exists.

**Common states:** empty = one muted invitation line; busy = the action button shows "Đang xử lý…" with
`aria-busy="true"` and repeat clicks are ignored; error = inline `--danger-text` line under the controls showing the
server's `error` message; numbers via `Intl.NumberFormat('vi-VN')`; byte sizes as B / KB / MB / GB with 1 decimal (1024 base).
Drop zone: dashed 1px `--border-strong`, 12px radius, centered text "Kéo file vào đây hoặc bấm để chọn", click opens a
hidden `<input type=file>`, drag-over → `--surface-sunken` + `--accent` border; shows chosen file name + size.

1. **Tìm kiếm (`#grep`)**: row = pattern input (mono, placeholder `unsafe fn`, flex 2) + path input (placeholder `.`, flex 2) + primary "Tìm" button; Enter submits.
   Checkboxes: "Không phân biệt hoa thường", "Đảo ngược", "Gồm file ẩn". Summary: "4.203 kết quả · 1.118 file · 180 ms"
   (+ " · chỉ hiện 500 đầu tiên" if truncated). Results grouped by file: file header (path, mono 12px, `--text-2`, count badge),
   rows = line number (mono, `--text-3`, right-aligned 48px) + line text (mono 12px) with hits in `<mark>`. Build DOM with
   `textContent`, never innerHTML for user/file data. Empty: "Nhập biểu thức regex và thư mục để bắt đầu tìm."
2. **Nén file (`#squeeze`)**: drop zone (any file) + buttons "Nén" (primary) and "Giải nén .huf" (secondary).
   Result card: file name, "36,5 MB → 22,0 MB", a ratio bar (track `--surface-sunken`, fill `--accent`, width = output/original,
   capped at 100%, label "60,4% kích thước gốc"), time, `x-verified` badge "Giải nén lại khớp từng byte" in `--success-text`
   with a check icon, and a download button using a Blob URL with the server's filename. Keep a session history list of
   results (newest first) below.
3. **Phân tích log (`#logs`)**: drop zone + selects "Top" (5/10/20, default 10) and "Định dạng" (auto/common/combined) + primary "Phân tích".
   Stat tiles (4, grid auto-fit min 160px, `--surface-sunken`, no border): "Tổng dòng", "Đã phân tích" (sub-line "N dòng lỗi" in
   `--text-3`), "Tổng dung lượng", "Trung bình / request".
   - **Request theo giờ**: single-series column chart, 24 columns, fill `--accent`, 2px gap between columns, top corners 4px
     radius, flat at the baseline, baseline 1px `--border-strong`, x labels every 3 hours ("00","03",…) in `--text-3` 11px,
     no gridlines, no legend (title names it). Height 160px. Hover tooltip (an absolutely positioned div inside the chart, not
     `title=`) "14:00 · 16.368 request"; hit target = full column height. Include "unknown" bucket as the last column if present.
   - **Mã trạng thái**: horizontal bars, one row per class 2xx/3xx/4xx/5xx (+ other if >0): label left (text, not colored),
     bar fill by status role (2xx `--good`, 3xx `--neutral-mark`, 4xx `--warning`, 5xx `--critical`), right side
     "82,1% · 327.248" in `--text-2`. Bar right end rounded 4px, left flat.
   - **Top đường dẫn**, **Top IP**, **Top mã HTTP**: compact tables (rank, key mono, count right-aligned tabular-nums) with an
     inline 6px bar under/behind count proportional to the max, fill `--accent` at 35% opacity.
   - A "Xem dạng bảng" toggle under the per-hour chart shows the 24 values as a table (accessibility table view).
4. **Xử lý ảnh (`#images`)**: drop zone (multiple, `accept="image/*"`) listing chosen files as chips (name + size, removable).
   Controls grid: "Rộng" (number), "Cao" (number, placeholder "tự động"), "Cắt x,y,w,h" (text, placeholder "0,0,800,600"),
   "Độ sáng" (range -100..100 step 1 with live value), "Ảnh xám" checkbox. Primary button "Xử lý N ảnh".
   Summary "8 ảnh · 8 thành công · 0 lỗi · 168 ms". Results grid (auto-fill, min 200px): card with the output preview
   (`object-fit: contain`, 16:9 box, `--surface-sunken` bg), name, "1920×1080 → 640×360 · 32,6 KB", download link
   (`<name>_out.png`). Failed images: card with `--danger-text` error message.
5. **Công việc (`#tasks`)**: input (placeholder "Học ownership trong Rust") + primary "Thêm"; Enter adds. Filter pills
   "Tất cả N / Đang làm N / Xong N". Rows (bordered list, not cards): checkbox (toggles done via PUT), title (done → line-through
   `--text-3`), double-click title to edit inline (Enter save, Esc cancel, blank = keep old), trash icon button
   (`aria-label="Xóa"`) → DELETE. Empty: "Thêm công việc đầu tiên của bạn ở trên." Uses existing `/tasks` endpoints.

Accessibility: every input has a `<label>`; icon-only buttons have `aria-label`; charts have a text alternative
(the table view / aria-label summary); everything keyboard reachable.
