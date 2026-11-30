# PLAN — rust-toolkit

Ordered tasks. Task 1 (scaffold) runs alone; tasks 2–6 run in parallel after it.
Tier legend: light/medium/careful/heavy/fable (see savvy-flow). Verify = how the orchestrator checks it.

## Task 1 — Scaffold (tier: medium) — deps: none
Create the workspace and a compiling skeleton for every crate.
- Root `Cargo.toml` with `[workspace]` members: `crates/common`, `crates/minigrep`, `crates/squeeze`, `crates/webserver`, `crates/loganalyzer`, `crates/imgcli`, and a shared `[workspace.dependencies]` table (versions from SPEC).
- `crates/common`: real minimal helpers — `human_bytes(u64) -> String`, `discover_files(paths, recursive, include_hidden) -> impl Iterator/Vec<PathBuf>` over `walkdir`, and `pub type Result<T> = anyhow::Result<T>`. Include a unit test for `human_bytes`.
- Each bin crate: `main.rs` that parses `--help` via clap and prints a "not yet implemented" message for real subcommands, depending on `common` where useful. Must compile and `--help` must work.
- `README.md` run instructions (fill real usage as tools land), keep `filemap.md` current.
- Verify: `cargo build` whole workspace OK; `cargo test -p common` passes; `cargo run -p <each> -- --help` works.

## Task 2 — minigrep (tier: medium) — deps: 1
Recursive regex search. clap flags: `-i/--ignore-case`, `-N/--no-line-number` (line numbers on by default), `--no-color`, `-c/--count`, `-l/--files-with-matches`, `-v/--invert-match`, `--hidden`; positional `<pattern> [paths...]` (default `.`). Walk via `common::discover_files`, skip binary files (NUL-byte sniff of first chunk), read line-by-line, colored highlight of the matched span with `owo-colors` (auto-off when not a TTY or `--no-color`). Print `path:line:` prefix. Unit test the core match/line-format logic.
- Verify: searching the repo for a known token highlights it; `-c`, `-l`, `-i`, `-v` behave; `--help` works.

## Task 3 — squeeze / Huffman (tier: careful) — deps: 1
Self-written Huffman codec, pure Rust (only clap + anyhow). Subcommands `compress <in> [-o out]` and `decompress <in> [-o out]`. File format: magic `HUF1`, original length u64 LE, canonical code lengths or 256×u32 frequency table, then bit-packed codes (document the exact layout in code). **Edge cases that MUST work:** empty input, single distinct byte, input where one symbol dominates, arbitrary binary input. Decompress must reproduce input byte-for-byte. Unit/integration tests: round-trip on empty, single-byte, repeated, and random data; assert decompressed == original.
- Verify: compress then decompress a real file (e.g. one of the source files) → identical bytes (`cmp`/hash); ratio printed.

## Task 4 — webserver (tier: medium) — deps: 1
Axum 0.8 + `sqlx` SQLite (runtime queries, **not** the compile-time macros, so no live DB needed at build). Pool via `SqlitePoolOptions`, `create_if_missing`. On startup run `CREATE TABLE IF NOT EXISTS tasks (...)` per SPEC data model. Endpoints per SPEC with correct status codes and JSON bodies (`serde`). DB path from `DATABASE_URL`/arg, default `sqlite://tasks.db`. Graceful JSON error responses (no panics on bad input / missing id). Bind `127.0.0.1:3000`.
- Verify: start server, `curl` POST→GET→PUT→DELETE lifecycle returns expected codes/bodies; missing id → 404. (Needs the C compiler; if unavailable, orchestrator notes it.)

## Task 5 — loganalyzer (tier: medium) — deps: 1
Single-pass streaming (`BufReader`, line iterator — never load whole file). Regex parser for Apache/Nginx common+combined access logs → IP, timestamp, method, path, status, bytes. Counters: total/parsed/unparsed, status class histogram, top-N IPs/paths/status (configurable `--top`, default 10), total+avg bytes, requests per hour bucket. Input: file args or stdin. Output: aligned table (default) or `--json`. Keep memory bounded (counters only). Unit test the line parser on sample log lines.
- Verify: run on a generated sample access log; counts and top-N are correct; `--json` parses; large file stays streaming.

## Task 6 — imgcli (tier: medium) — deps: 1
`image = 0.25` + `rayon`. Flag pipeline applied in order: `--resize WxH` (or `--width`/`--height`, keep aspect if one given), `--crop x,y,w,h`, `--grayscale`, `--brightness N` (i32 delta). Input: file(s) or a directory (non-recursive by default, `--recursive` opt); `-o/--out <dir>` for outputs (preserve filenames; default alongside with suffix). Process batch in parallel with `rayon`. Report per-file ok/err and total time. Supported formats: png/jpg/jpeg/bmp/gif/webp (whatever `image` reads).
- Verify: run on a couple of generated test images → outputs exist with expected dimensions/mode; errors on a bad file don't abort the batch.

## Status
- [x] 1 scaffold
- [x] 2 minigrep
- [x] 3 squeeze
- [x] 4 webserver
- [x] 5 loganalyzer
- [x] 6 imgcli

MVP done 2026-11-26: workspace builds, 54 tests pass, clippy `-D warnings` clean, each tool smoke-tested.

## Phase 2 — web dashboard (see docs/SPEC-dashboard.md)

## Task 7 — Tool crates to lib + bin (tier: medium) — deps: 6
Move logic of minigrep, squeeze, loganalyzer, imgcli into `src/lib.rs` with the exact APIs in SPEC-dashboard "Library APIs"; `main.rs` becomes a thin CLI. CLI behavior identical. Verify: all existing tests pass (moved as needed), clippy clean, CLI smoke unchanged.

## Task 8 — webserver HTTP API + embedded UI (tier: careful) — deps: 7
Endpoints per SPEC-dashboard "HTTP API"; split webserver into modules (tasks, api, ui). Verify: router tests via `oneshot` per endpoint incl. error cases; curl smoke; existing /tasks tests still pass.

## Task 9 — Dashboard frontend (tier: careful) — deps: none (API contract only)
`crates/webserver/ui/{index.html,style.css,app.js}` per SPEC-dashboard "UI design". Verify: `node --check app.js`; orchestrator does the visual review after task 8.

## Status (phase 2)
- [x] 7 libs
- [x] 8 api
- [x] 9 ui

Phase 2 done 2026-11-26: 75 tests pass, clippy clean; all five panels exercised end-to-end in a real browser (light/dark, 375px).

Phase 2 follow-ups: all done. Squeeze buttons and keyboard chart columns were fixed in UI v2.

## Phase 3 — clean-up of follow-ups (done 2026-11-30)
- [x] imgcli: `--out` keeps the subfolder layout of input dirs (`photos/2024/a.png` → `out/2024/a.png`); two inputs that still map to one output are reported, not overwritten; directory walks skip the tool's own `*_out.*` results and anything inside `--out`.
- [x] `/api/images/process`: option and per-file errors in Vietnamese via typed `imgcli::OptionError` (CLI keeps its English text).
- [x] squeeze: `compress_stream` / `decompress_stream` (two passes, constant memory, ~5 MiB peak on a 36 MB file); the CLI streams, refuses `-o` equal to the input, and deletes a half-written output on error. The single-symbol decoder now consumes one bit per byte so a corrupt header can't make it write forever.
- [x] `scripts/demo.ps1`: runs its webserver on a free port, no longer kills other `webserver` processes, and stops its server on exit (`-KeepServer` to keep it).

- [x] loganalyzer: IP/path counters are `topk::BoundedCounter` (batched Space-Saving): exact up to `--max-keys` (default 100k) distinct keys, never more than 2× that held; beyond it counts are upper bounds with the max error reported (`top_*_max_error`, text "approximate" note, dashboard "Ước lượng" note). 3M-line log with 2.25M distinct paths: 36 MiB peak vs 387 MiB unbounded.
- [x] webserver `/api/squeeze/*`: upload spooled to a temp file, codec streams file → file, result streamed back from a self-deleting file (`spool.rs`). 328 MiB upload (over the old 256 MiB cap): ~10 MiB server RSS, round-trip identical, no temp files left. Decompress errors in Vietnamese.

## Follow-ups (not done)
- squeeze decode walks the tree bit by bit (~25 MB/s); a table-driven decoder would be several times faster.
- `/api/logs/analyze` still reads the body into memory (256 MiB cap); it could feed the analyzer straight from the request stream.
