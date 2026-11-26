//! webserver — Axum server: `/tasks` REST API over SQLite plus the web dashboard.
//!
//! Endpoints (see docs/SPEC.md and docs/SPEC-dashboard.md):
//!   GET    /health                    -> {"status":"ok"}
//!   /tasks, /tasks/:id                -> CRUD (see `tasks`)
//!   GET    /, /style.css, /app.js     -> embedded dashboard UI (see `ui`)
//!   POST   /api/*                     -> tool endpoints (see `api`)
//!
//! Module layout:
//!   `tasks` — /tasks handlers + DB helpers, `error` — `AppError`,
//!   `api` — /api handlers, `ui` — embedded static files.

mod api;
mod error;
mod tasks;
mod ui;

use axum::{extract::DefaultBodyLimit, response::IntoResponse, routing::get, Json, Router};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::str::FromStr;

/// Maximum request body accepted by the `/api/*` routes (256 MiB).
const API_BODY_LIMIT: usize = 256 * 1024 * 1024;

/// Shared handler state: the connection pool.
#[derive(Clone)]
struct AppState {
    pool: SqlitePool,
}

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok" }))
}

/// Build the router with all routes wired to shared state.
fn app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .merge(tasks::routes())
        .merge(ui::routes())
        .nest(
            "/api",
            api::routes().layer(DefaultBodyLimit::max(API_BODY_LIMIT)),
        )
        .with_state(state)
}

/// Open (creating if needed) the SQLite pool for the given database URL.
async fn make_pool(database_url: &str) -> anyhow::Result<SqlitePool> {
    let opts = SqliteConnectOptions::from_str(database_url)?.create_if_missing(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(opts)
        .await?;
    Ok(pool)
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite://tasks.db".to_string());

    let pool = make_pool(&database_url).await?;
    tasks::init_db(&pool).await?;

    let addr = "127.0.0.1:3000";
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("webserver listening on http://{addr} (db: {database_url})");

    axum::serve(listener, app(AppState { pool })).await?;
    Ok(())
}

/// Helpers shared by the module test suites.
#[cfg(test)]
mod test_support {
    use super::*;

    /// Build a hermetic single-connection in-memory pool for tests.
    pub async fn mem_pool() -> SqlitePool {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:").unwrap();
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        tasks::init_db(&pool).await.unwrap();
        pool
    }

    /// The full router over a fresh in-memory pool.
    pub async fn test_app() -> Router {
        app(AppState {
            pool: mem_pool().await,
        })
    }
}
