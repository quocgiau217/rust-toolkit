# filemap — rust-toolkit

Navigation index. One line per directory / significant file. Update when you add or move files.

- `Cargo.toml` — workspace manifest; members + `[workspace.dependencies]`.
- `CLAUDE.md` — agent quickstart: build/test/run/lint, conventions.
- `README.md` — human usage for each tool.
- `docs/SPEC.md` — goals, stack, architecture, data model, DoD.
- `docs/PLAN.md` — task breakdown + status checklist.
- `docs/SPEC-dashboard.md` — phase 2: library APIs, HTTP API contract, UI design spec.
- `scripts/demo.ps1` — runs all five tools on generated sample data (`demo-data/`, gitignored). Saved as UTF-8 with BOM (PowerShell 5.1).
- `filemap.md` — this file.

- `crates/common/` — shared lib crate (byte formatting, file discovery, Result alias).
  - `crates/common/src/lib.rs` — public helpers; unit tests inline.
- `crates/minigrep/` — recursive regex search CLI.
  - `crates/minigrep/src/lib.rs` — search logic: `build_regex`, `find_spans`, streaming `search_file`, bounded `search` (+ unit tests).
  - `crates/minigrep/src/main.rs` — clap args + streaming print driver, colored formatting.
- `crates/squeeze/` — Huffman compress/decompress CLI.
  - `crates/squeeze/src/lib.rs` — library root: `pub mod huffman` + re-exported `compress`/`decompress`.
  - `crates/squeeze/src/main.rs` — clap subcommands (compress/decompress).
  - `crates/squeeze/src/huffman.rs` — codec: tree build, encode/decode, bit I/O, file format (+ unit tests).
  - `crates/squeeze/tests/cli.rs` — integration tests that run the real binary (round-trips, bad input).
- `crates/webserver/` — Axum + SQLite REST API.
  - `crates/webserver/src/main.rs` — router, DB pool, handlers for /tasks.
- `crates/loganalyzer/` — streaming log stats CLI.
  - `crates/loganalyzer/src/lib.rs` — `Analyzer` (feed/report), serde `Report` types, `render_text` (+ unit test).
  - `crates/loganalyzer/src/main.rs` — clap args + file/stdin driver, text or JSON output.
  - `crates/loganalyzer/src/parser.rs` — access-log line parser (regex).
- `crates/imgcli/` — batch image processing CLI.
  - `crates/imgcli/src/lib.rs` — `Ops`/`ResizeSpec`, flag parsers, `apply` transform pipeline (+ unit tests).
  - `crates/imgcli/src/main.rs` — clap args, file discovery, output paths, rayon batch driver.
