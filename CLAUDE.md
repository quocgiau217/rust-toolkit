# rust-toolkit

Cargo workspace of five independent Rust tools sharing a `common` lib crate.
See `docs/SPEC.md` (what/why), `docs/PLAN.md` (tasks), `filemap.md` (navigation).

## Build / test / run / lint
- Build all:   `cargo build`
- Test all:    `cargo test`
- Run a tool:  `cargo run -p <crate> -- <args>`   (crates: minigrep, squeeze, webserver, loganalyzer, imgcli)
- Lint:        `cargo clippy --all-targets -- -D warnings`
- Format:      `cargo fmt`

## Toolchain (this machine)
- Host: `x86_64-pc-windows-gnu`. Invoke cargo via full path if not on PATH:
  `"$USERPROFILE/.cargo/bin/cargo"`.
- Building ANY crate needs a mingw-w64 toolchain on PATH (`as.exe`, `dlltool.exe`, `ld.exe`): `clap`/`walkdir` pull `windows-sys`, which on this target builds import libs via GNU binutils. `webserver` additionally needs `gcc.exe` (same mingw) for bundled SQLite.
- mingw is installed at `%LOCALAPPDATA%\Programs\mingw64` and its `bin` is on the user PATH, so a freshly opened terminal can build. Shells started before that change need it prepended: `export PATH="/c/Users/giau.nguyen/AppData/Local/Programs/mingw64/bin:$PATH"`.

## Conventions
- Edition 2021. Each bin crate: clap (derive) for args, `anyhow` for errors in `main`, `thiserror` for library error types.
- Shared dep versions live in root `[workspace.dependencies]`; crates reference `{ workspace = true }`.
- Keep `common` tiny and generic — no tool-specific logic there.
- Prefer streaming/iterators over loading whole files; `loganalyzer` and `minigrep` must not read entire files into memory.
- Every tool: working `--help`, at least one unit test, and a short usage block in `README.md`.
- When you add or move files, update `filemap.md` in the same change.
