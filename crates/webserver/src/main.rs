//! webserver — Axum REST API over SQLite (scaffold).
//!
//! Heavy deps (axum + tokio + sqlx) are intentionally NOT wired up yet: the
//! bundled SQLite build needs a C compiler that is unavailable during scaffold.
//!
//! TODO(task4): add axum + tokio + sqlx and implement the `/tasks` CRUD API.

use clap::Parser;

/// Placeholder CLI for the tasks REST API (not yet implemented).
#[derive(Parser, Debug)]
#[command(name = "webserver", version, about)]
struct Args {
    /// Address to bind once the server is implemented.
    #[arg(long = "bind", default_value = "127.0.0.1:3000")]
    bind: String,
}

fn main() -> anyhow::Result<()> {
    let _args = Args::parse();
    eprintln!("not yet implemented");
    Ok(())
}
