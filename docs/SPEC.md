# SPEC — rust-toolkit

> Phase 2 (web dashboard served by `webserver`) is specified in `docs/SPEC-dashboard.md`.

A learning-oriented **Cargo workspace** bundling five performance-focused Rust tools.
Each tool is an independent binary crate; they share one small `common` library crate.

## Goals
- One workspace, five working CLI/REST tools that showcase Rust's strengths (speed, safety, streaming, parallelism).
- Idiomatic, well-commented code a Rust learner can read and extend.
- Everything builds with `cargo build` and has at least a smoke test / `--help`.

## Non-goals
- Not production-hardened; no auth, no packaging/distribution, no cross-platform installers.
- Not feature-complete clones of ripgrep/gzip/etc. — focused subsets.

## Stack
- Rust stable, edition **2021**. Host toolchain on this machine: `x86_64-pc-windows-gnu`.
- A C compiler (mingw `gcc`) is required **only** for `webserver` (bundled SQLite). The other four crates are pure Rust.
- Shared dependency versions (pin in each `Cargo.toml`):
  - `clap = { version = "4.5", features = ["derive"] }`
  - `anyhow = "1"`, `thiserror = "2"`
  - `regex = "1.11"`, `walkdir = "2.5"`, `owo-colors = "4"`
  - `rayon = "1.10"`
  - `image = "0.25"`
  - `axum = "0.8"`, `tokio = { version = "1", features = ["full"] }`
  - `sqlx = { version = "0.8", features = ["runtime-tokio", "sqlite"] }`
  - `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"`

## Architecture (crates and responsibilities)
- `common` (lib) — shared helpers only: human-readable byte sizes, a thin file-discovery helper over `walkdir`, and a shared `Result`/error alias. No tool-specific logic. Keep tiny.
- `minigrep` (bin) — recursive regex text search across files, colored match highlighting, line numbers. Skips binary files.
- `squeeze` (bin) — **Huffman** compress/decompress with a self-describing file format. Must round-trip any input byte-for-byte, including empty and single-symbol files.
- `webserver` (bin) — Axum REST API over SQLite (`sqlx`) for a `tasks` resource (full CRUD + health). Creates the table on startup.
- `loganalyzer` (bin) — single-pass streaming parser for large web-access logs (Apache/Nginx common+combined); fast counters and top-N stats; table or JSON output.
- `imgcli` (bin) — batch image processing (resize/crop/grayscale/brightness) over files or a directory, parallelized with `rayon`.

## Data model (webserver)
`tasks` table:
- `id` INTEGER PRIMARY KEY AUTOINCREMENT
- `title` TEXT NOT NULL
- `done` INTEGER NOT NULL DEFAULT 0  (0/1 boolean)
- `created_at` TEXT NOT NULL (RFC3339 timestamp)

REST endpoints:
- `GET /health` → `{"status":"ok"}`
- `GET /tasks` → list all
- `GET /tasks/:id` → one (404 if missing)
- `POST /tasks` `{title}` → 201 created task
- `PUT /tasks/:id` `{title?, done?}` → updated task (404 if missing)
- `DELETE /tasks/:id` → 204 (404 if missing)

## Key user flows
- `cargo run -p minigrep -- "TODO" src/` → prints `path:line: …match…` with the match highlighted.
- `cargo run -p squeeze -- compress big.txt -o big.huf` then `decompress big.huf -o out.txt`; `out.txt` is identical to `big.txt`.
- `cargo run -p webserver` → serves on `127.0.0.1:3000`; CRUD via curl.
- `cargo run -p loganalyzer -- access.log --top 10` → summary table; `--json` for machine output.
- `cargo run -p imgcli -- resize --width 800 ./photos -o ./out` → writes resized copies in parallel.

## Definition of done (MVP)
- `cargo build` succeeds for the whole workspace (webserver may be skipped only if no C compiler is available; the other four must build).
- Each tool runs its primary flow above and `--help` works.
- `cargo test` passes (unit tests for Huffman round-trip, log parsing, and byte formatting at minimum).
- `README.md` shows how to run each tool; `filemap.md` is current.
