# filemap — rust-toolkit

Navigation index. One line per directory / significant file. Update when you add or move files.

- `Cargo.toml` — workspace manifest; members + `[workspace.dependencies]`.
- `CLAUDE.md` — agent quickstart: build/test/run/lint, conventions.
- `README.md` — human usage for each tool.
- `docs/SPEC.md` — goals, stack, architecture, data model, DoD.
- `docs/PLAN.md` — task breakdown + status checklist.
- `docs/SPEC-dashboard.md` — phase 2: library APIs, HTTP API contract, UI design spec.
- `scripts/demo.ps1` — runs all five tools on generated sample data (`demo-data/`, gitignored); its webserver uses a free port and is stopped on exit (`-KeepServer`). Saved as UTF-8 with BOM (PowerShell 5.1).
- `scripts/benchmark.ps1` — reproducible release Huffman throughput check on seeded random data; verifies every round-trip and cleans its unique temp folder.
- `scripts/preview-ui.cjs` — loopback-only live preview of saved UI assets, proxying API calls to a separately running local backend (Node.js 18+).
- `scripts/test-ui.cjs` — Playwright/Chrome smoke tests for all five panels, live API flows, theme persistence and responsive overflow; use a disposable backend.
- `filemap.md` — this file.

- `crates/common/` — shared lib crate (byte formatting, file discovery, Result alias).
  - `crates/common/src/lib.rs` — public helpers; unit tests inline.
- `crates/minigrep/` — recursive regex search CLI.
  - `crates/minigrep/src/lib.rs` — search logic: `build_regex`, `find_spans`, streaming search, include/exclude globs, context lines (+ unit tests).
  - `crates/minigrep/src/main.rs` — clap args + streaming print driver, colored formatting.
- `crates/squeeze/` — Huffman compress/decompress CLI.
  - `crates/squeeze/src/lib.rs` — library root: `pub mod huffman` + re-exported `compress`/`decompress`.
  - `crates/squeeze/src/main.rs` — clap subcommands (compress/decompress).
  - `crates/squeeze/src/huffman.rs` — Huffman codec with 12-bit decode lookup, cancellable streaming APIs, slice wrappers, bit I/O, file format (+ malformed/large round-trip tests).
  - `crates/squeeze/tests/cli.rs` — integration tests that run the real binary (round-trips, bad input).
- `crates/webserver/` — Axum + SQLite REST API and the web dashboard (http://127.0.0.1:3000/).
  - `crates/webserver/src/main.rs` — startup, DB pool, `/health`, loopback router assembly and optional security guard (`/api` 256 MiB body limit).
  - `crates/webserver/src/tasks.rs` — /tasks CRUD handlers + DB helpers (+ unit/router tests).
  - `crates/webserver/src/error.rs` — `AppError` (`{"error"}` JSON) and extractor-rejection mappings.
  - `crates/webserver/src/security.rs` — optional bearer token, path-root confinement, origin checks, rate/concurrency limits (+ tests).
  - `crates/webserver/src/indexer.rs` — background incremental project index, bounded text storage, fuzzy search and Rust/JSON symbol extraction (+ tests).
  - `crates/webserver/src/api.rs` — /api/grep, /api/squeeze/*, streaming /api/logs/analyze, /api/images/process and ZIP archive endpoint (+ router tests).
  - `crates/webserver/src/spool.rs` — temp-file spooling for streaming endpoints: `TempPath`, `spool_body` (413 cap), self-deleting `file_body` stream, `CompareWriter` (+ tests).
  - `crates/webserver/src/ui.rs` — serves the embedded `ui/` files (`include_str!`) (+ tests).
- `crates/loganalyzer/` — streaming log stats CLI.
  - `crates/loganalyzer/src/lib.rs` — `Analyzer` (feed/report), serde `Report` types, `render_text` (+ unit test).
  - `crates/loganalyzer/src/main.rs` — clap args + file/stdin driver, text or JSON output.
  - `crates/loganalyzer/src/topk.rs` — `BoundedCounter`: memory-bounded per-key counts with a reported max error (+ tests).
  - `crates/loganalyzer/src/parser.rs` — access-log line parser (regex).
- `crates/imgcli/` — batch image processing CLI.
  - `crates/imgcli/src/lib.rs` — `Ops`/`ResizeSpec`, flag parsers, `apply` transform pipeline with mild unsharp mask (+ unit tests).
  - `crates/imgcli/src/main.rs` — clap args, job planning (output paths keep subfolders, skip own outputs, clash check), rayon batch driver (+ unit tests).
