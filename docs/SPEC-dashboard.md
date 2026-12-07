# SPEC — Phase 2: web dashboard

## Current visual design — warm workspace (2026-12-01)

This visual refresh supersedes the older visual tokens and UI v2 appearance below; HTTP contracts and tool behavior stay unchanged.
- Warm off-white workspace (`#f7f7f2`), forest-charcoal sidebar (`#202c25`), restrained per-tool accents (terracotta for search), flat page titles and quieter cards.
- Desktop: tool controls on the left, results and contextual guidance on the right. Below 1060px these stack; below 760px navigation becomes a horizontally scrollable top strip. Tasks use a single-column layout.
- Existing input IDs and API contracts are preserved. Empty states explain each tool; search examples fill the regex field without executing it. Upload hints describe actual backend limits and supported formats.
- Theme button cycles system / light / dark, persists the preference in localStorage when available, and tracks OS changes in system mode. No external fonts, CDNs or frontend build dependencies.
- Keyboard navigation, visible focus, reduced-motion support, labelled controls and chart table alternatives remain. A skip link jumps to the workspace.
- Development preview: `scripts/preview-ui.cjs` serves saved UI files and proxies to a separately running local backend. `scripts/test-ui.cjs` exercises real API workflows and responsive/theme behavior using Playwright and Chrome against a disposable backend.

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
- Server still binds `127.0.0.1` only. Optional `TOOLKIT_TOKEN` (32+ printable ASCII characters) enables a bearer-token gate; `TOOLKIT_ROOT` confines search paths. Requests are rate-limited (120/minute) and CPU work is bounded to four concurrent tasks. This is a local/internal guardrail, not a complete multi-user identity system; add accounts, CSRF protections and TLS before wider deployment. Non-squeeze API bodies are capped at 256 MiB. Squeeze streams uploads to a temp file, processes file → file and streams the result back (4 GiB cap; temp files are removed when dropped).
- Log analysis streams each request body into a temporary file (up to 256 MiB), then parses it line-by-line with a 64 KiB reader buffer. It does not retain the complete uploaded log in memory.
- Image processing/archive: at most 100 files, 32 MiB per file and 128 MiB total uploaded bytes. PNG/JPEG/WebP output, JPEG quality, presets and before/after slider are available. ZIP output uses safe unique names; invalid images are skipped, and an all-invalid batch returns 400.
- Browser history stores up to 15 compact jobs per tool in IndexedDB (compression artifacts, processed image data and reports); source uploads are not retained by default. Search filters/configuration are kept locally and reports export to JSON/CSV.
- Project search can build a background incremental index (2-second polling, common source/document extensions, 4 MiB/file, 256 MiB/100,000-file caps per project, at most two roots); it skips `.git`, `target`, `node_modules`, `vendor` and `dist`, and supports text, subsequence fuzzy search and Rust declaration/JSON key search. File edits are detected by modification time and size.
- Image diagnostics report average luminance and Laplacian sharpness heuristics (warnings only, not a medical/AI restoration claim). Denoise is a mild blur, white balance uses gray-world channel correction, and JPEG EXIF orientation is normalized before pixel transforms. Re-encoding strips metadata by default; JPEG EXIF can be explicitly retained with orientation reset to 1. PNG/WebP output always strips metadata.
- Long dashboard operations show upload progress and can be cancelled. Cancellation is cooperative after upload; file/line loops stop at their next cancellation check.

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
pub struct SearchOptions { pub ignore_case: bool, pub invert: bool, pub include_hidden: bool, pub max_matches: usize,
                           pub include_globs: Vec<String>, pub exclude_globs: Vec<String>,
                           pub context_before: usize, pub context_after: usize }
pub struct LineMatch { pub path: PathBuf, pub line_no: usize, pub text: String, pub spans: Vec<(usize, usize)>,
                       pub before: Vec<ContextLine>, pub after: Vec<ContextLine> }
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
// Report also carries top_ips_max_error / top_paths_max_error (0 = exact; see loganalyzer::topk).
```
`imgcli`:
```rust
pub enum ResizeSpec { Exact(u32,u32), Width(u32), Height(u32) }
pub struct Ops { pub resize: Option<ResizeSpec>, pub crop: Option<(u32,u32,u32,u32)>, pub grayscale: bool,
                 pub brightness: Option<i32>, pub contrast: Option<i32>, pub rotate: Option<u16>,
                 pub flip_horizontal: bool, pub flip_vertical: bool, pub sharpen: bool }
pub fn parse_resize(s: &str) -> anyhow::Result<(u32,u32)>;
pub fn parse_crop(s: &str) -> anyhow::Result<(u32,u32,u32,u32)>;
pub fn resolve_resize(resize: Option<&str>, width: Option<u32>, height: Option<u32>) -> anyhow::Result<Option<ResizeSpec>>;
pub fn apply(img: image::DynamicImage, ops: &Ops) -> image::DynamicImage;   // resize -> crop -> color -> rotate/flip -> mild unsharp mask
```

## HTTP API (task 8)
All errors are `{"error": "<message>"}` with a 4xx/5xx status (reuse `AppError`). All JSON is UTF-8.
`/api/images/process` messages (400s and per-file `error`) are Vietnamese, using the dashboard's field labels; the
API maps the typed `imgcli::OptionError` rather than passing the CLI's English text through.

| Method + path | Request | Response |
|---|---|---|
| `GET /` , `/style.css`, `/app.js` | — | embedded UI files, correct `content-type`, `cache-control: no-cache` |
| `POST /api/grep` | JSON `{pattern, path=".", ignore_case=false, invert=false, hidden=false, max_matches=500, include_globs=[], exclude_globs=[], context_before=0, context_after=0}` | `{files_scanned, files_matched, total_matches, truncated, elapsed_ms, errors:[str], matches:[{path, line, segments:[{t:str, m:bool}], before:[{line,text}], after:[{line,text}]}]}` |
| `POST /api/index/build` | JSON `{root, extensions=[]}` | Initial background index status; defaults to common code/document extensions |
| `GET /api/index/status?root=<path>` | — | Root, state, indexed file/byte/symbol counts, generation and last scan duration |
| `POST /api/index/search` | JSON `{root, query, mode="text|fuzzy|symbols", limit=100}` | Index status plus ranked `{path,line,text,score,kind,symbol}` hits; starts indexing automatically on first use |
| `POST /api/squeeze/compress?name=<file>` | raw file bytes | raw `.huf` bytes; headers `x-original-size`, `x-output-size`, `x-elapsed-ms`, `x-verified: true/false` (decompress(compress(x)) == x), `content-disposition: attachment; filename="<name>.huf"` |
| `POST /api/squeeze/decompress?name=<file>` | raw `.huf` bytes | raw original bytes; same headers (no x-verified); filename = name minus `.huf` (else `+ .out`); bad magic or damaged stream → 400 with a Vietnamese message |
| `POST /api/logs/analyze?top=10&format=auto&from=YYYY-MM-DD&to=YYYY-MM-DD` | raw log bytes | `{report: <loganalyzer Report>, elapsed_ms, input_bytes, filtered_lines, from, to}` |
| `POST /api/logs/compare` | multipart `baseline`, `current`, optional `format`, `top` | Request/byte/error-rate deltas, top path changes and anomaly alerts |
| `POST /api/images/process` | `multipart/form-data`: `files` (repeated), optional resize/crop/color/rotate/flip/sharpen/denoise/white_balance/auto_orient/keep_metadata fields, `output_format=png|jpeg|webp`, `quality=1..100` | `{elapsed_ms, ok, failed, format, results:[{name, ok, error?, in_w, in_h, out_w, out_h, out_bytes, format, quality, data_url}]}` |
| `POST /api/images/archive` | Same multipart fields and limits as image processing | Processed files in a ZIP attachment using the selected output format; failures skipped; at least one successful image required |

Rules:
- grep `segments` split each line into plain/hit runs so the browser never handles byte offsets. Lines longer than
  400 chars are cut at a char boundary and end with `…`. A missing path or invalid regex → 400. `path` is resolved
  against the server's working directory; paths in the response are shown as the tool prints them.
- elapsed_ms measures only the tool work (not upload). One bad image never fails the whole request.
- Search glob patterns use comma-separated inputs in the dashboard; a pattern without `/` matches the basename, and a path pattern matches the displayed relative path. Context is clamped to 0–5 lines per side.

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

## UI v2 "vivid" (approved 2026-11-26) — supersedes the visual tokens above
Approved mockup: each tool has an identity color, a tinted hero header, icon-chip stat tiles, motion. All behavior,
copy, API usage, states, and accessibility rules above stay; only the look changes (plus the two fixes at the end).

**Base tokens**

| token | light | dark |
|---|---|---|
| `--page` | `#f6f7f9` | `#0e1015` |
| `--surface` (cards, sidebar) | `#ffffff` | `#161922` |
| `--surface-sunken` (inputs, tracks, chips) | `#f1f3f6` | `#1d212c` |
| `--text` / `--text-2` / `--text-3` | `#0f172a` / `#475569` / `#8a94a6` | `#eef1f6` / `#b4bccb` / `#7d879a` |
| `--border` / `--border-strong` | `rgba(15,23,42,.08)` / `rgba(15,23,42,.16)` | `rgba(255,255,255,.08)` / `rgba(255,255,255,.16)` |
| `--shadow-card` | `0 1px 2px rgba(16,24,40,.04), 0 4px 16px rgba(16,24,40,.06)` | `none` (border carries the edge) |
| `--shadow-lift` (hover) | `0 2px 4px rgba(16,24,40,.06), 0 10px 28px rgba(16,24,40,.10)` | `0 0 0 1px var(--border-strong)` |

Status colors (`--good #0ca30c`, `--warning #fab219`, `--critical #d03b3b`, `--neutral-mark #8a94a6`) are unchanged and
never replaced by a tool color. Radius: cards 16px, controls 10px, pills/progress 999px. Weights 400/500/600 (600 only for
hero titles and stat values). Font stack unchanged.

**Tool identity colors.** Each panel root sets `--c`, `--c-ink`, `--c-soft`, `--c-softer`, `--c-ring`; every accent inside the
panel (primary button, focus ring, drop zone, chart bars, marks, progress) uses these, never a hard-coded hex.

| tool | `--c` (button fill, both modes; white text ≥4.88:1) | `--c-ink` light (text/icons) | `--c-ink` dark (text/icons/bars) | `--c-soft` / `--c-softer` / `--c-ring` |
|---|---|---|---|---|
| grep | `#2563c9` | `#2563c9` | `#7fb0f5` | rgba(37,99,201, .12 / .06 / .45) |
| squeeze | `#6247d8` | `#6247d8` | `#a99ff5` | rgba(98,71,216, .12 / .06 / .45) |
| logs | `#0d7f5b` | `#0d7f5b` | `#4fd1a5` | rgba(13,127,91, .12 / .06 / .45) |
| images | `#c2491a` | `#c2491a` | `#f39a76` | rgba(194,73,26, .12 / .06 / .45) |
| tasks | `#467f10` | `#467f10` | `#9bd65a` | rgba(70,127,16, .12 / .06 / .45) |

In dark mode raise the soft alphas by .06 (e.g. .18 / .10). Chart bars: `--c-ink` (so they clear 3:1 on the dark surface);
the peak column uses `color-mix(in srgb, var(--c) 70%, black)` in light and `#ffffff`-mixed `--c-ink` (`color-mix(in srgb, var(--c-ink) 70%, white)`) in dark.

**Brand (sidebar top):** 32px tile, radius 10px, `linear-gradient(135deg,#f07a3a,#c2491a)`, white inline-SVG bolt icon;
next to it "rust-toolkit" (14px/600) and "5 công cụ hiệu năng cao" (11px `--text-3`).

**Sidebar:** `--surface` with right border. Nav item = 28px icon tile (radius 8px, bg `--c-soft`, icon `--c-ink`) + label.
Hover: bg `--surface-sunken`. Active: bg `--c-softer`, label `--text` 500, icon tile bg `--c`, icon white. Each nav item
carries its tool's color variables. Mobile (<760px): top bar keeps the icon tiles, labels 12px under or beside the tile.

**Hero header (top of each panel):** card radius 16px, padding 18px 20px, background
`linear-gradient(120deg, var(--c-soft) 0%, var(--c-softer) 45%, transparent 100%)` over `--surface`, 1px `--border`.
Left: 46px tile (radius 12px, bg `--c`, white 22px icon). Then title (22px/600) and a one-line description (13px `--text-2`):
grep "Quét hàng nghìn file bằng regex trong tích tắc", squeeze "Thuật toán Huffman tự viết, giải nén khớp từng byte",
logs "Đọc stream hàng trăm nghìn dòng, thống kê tức thì", images "Resize, cắt, chỉnh màu hàng loạt, chạy song song",
tasks "Danh sách việc cần làm, lưu trong SQLite". The previous right-aligned meta line moves into the hero's right side.

**Cards:** `--surface`, 1px `--border`, `--shadow-card`, radius 16px. Clickable/result cards lift on hover
(`--shadow-lift`, translateY(-1px)). **Primary buttons:** bg `--c`, white text 500, radius 10px, height 38px, hover
`filter: brightness(1.07)`, active `scale(.98)`, focus ring `0 0 0 3px var(--c-ring)`. Secondary: `--surface-sunken`, `--text`.
**Inputs:** `--surface-sunken` bg, transparent border; focus: border `--c`, ring `0 0 0 3px var(--c-soft)`.
**Stat tiles:** card style, label row = 22px icon chip (`--c-soft` bg, `--c-ink` icon) + 12px label; value 26px/600;
optional sub-line 12px `--text-3`. **Drop zone:** 1.5px dashed `--c-ring`, bg `--c-softer`, radius 16px, 30px cloud-upload
icon in `--c-ink`; drag-over: solid border `--c`, bg `--c-soft`, icon scale 1.08.

**Per panel**
- grep: stat tiles "Kết quả", "File khớp" (sub "trên N file" = files_scanned), "Thời gian". File headers: bg `--c-softer`,
  path in `--c-ink` mono. `<mark>`: bg `--c-soft` (dark: .28 alpha), text inherits, radius 3px.
- squeeze: result card shows a big "−39,6%" (space saved = 1 − out/in; for decompress show "×1,66" expansion instead) at
  26px/600, the "36,5 MB → 22,0 MB · 664 ms" line, a 10px pill progress bar (track `--surface-sunken`, fill `--c`),
  the verified badge as a pill (bg rgba(12,163,12,.14), text `#0a7a0a` light / `#5fd35f` dark, check icon), and the download
  as a primary button "Tải <file>".
- logs: tiles "Tổng dòng" (list icon), "Đã phân tích" as % with sub "N dòng lỗi" (circle-check), "Tổng dung lượng"
  (database), "Thời gian" (clock, sub "TB x / request"). Per-hour chart in a card: header "Request theo giờ" + right
  "cao nhất HH:00" in `--text-3`; bars `--c-ink` with the peak in the peak color; 4px top radius; keep tooltip and table toggle.
  Status bars unchanged (status colors). Top tables: inline bars `--c-ink` at 35% opacity.
- images: selected files as chips (bg `--surface-sunken`); result cards in a grid with a 16:10 preview (radius 12px),
  hover lift; summary as a pill "8 ảnh · song song" (bg `--c-soft`, text `--c-ink`) + "8 thành công · 0 lỗi · 168 ms".
- tasks: a progress card "Tiến độ" + "X/Y xong" + 8px pill bar in `--c` above the list. Custom checkbox: 20px tile radius 6px,
  unchecked 1.5px `--border-strong`, checked bg `--c` with white check (keep a real `<input type=checkbox>`, visually styled).
  Row hover bg `--surface-sunken`; trash button visible on row hover/focus-within (always visible on touch: `@media (hover:none)`).

**Motion** (all disabled under `@media (prefers-reduced-motion: reduce)`):
- tab switch: incoming panel `opacity 0→1, translateY(6px→0)`, 180ms ease-out.
- result reveal: direct children of the result area fade/slide in with 30ms stagger, 220ms.
- stat values count up from 0 over 500ms (easeOutCubic) when a new result renders; final text exactly the formatted value.
- chart bars grow from height 0, 400ms ease-out, 12ms stagger; status bars grow width the same way.
- busy: the result area shows 3 skeleton blocks (radius 12px, `--surface-sunken` with a moving highlight shimmer 1.2s);
  the button shows a 14px spinner + "Đang xử lý…".

**Two fixes bundled with v2**
1. Squeeze buttons are never disabled. Clicking with no file chosen shows "Chọn một file trước." inline (danger text) and
   briefly pulses the drop zone border (600ms).
2. Per-hour chart columns are keyboard-focusable (`tabindex=0`, `role="img"`, `aria-label="14:00, 16.368 request"`), and
   focus shows the same tooltip as hover.
