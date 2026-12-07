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
mod indexer;
mod security;
mod spool;
mod tasks;
mod ui;

use axum::{
    extract::DefaultBodyLimit, middleware, response::IntoResponse, routing::get, Extension, Json,
    Router,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::{str::FromStr, sync::Arc};

/// Maximum request body accepted by the `/api/*` routes (256 MiB).
const API_BODY_LIMIT: usize = 256 * 1024 * 1024;

/// Shared handler state: the connection pool.
#[derive(Clone)]
struct AppState {
    pool: SqlitePool,
    index: Arc<indexer::IndexService>,
}

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok" }))
}

/// Build the router with all routes wired to shared state.
#[cfg(test)]
fn app(state: AppState) -> Router {
    app_with_security(state, Arc::new(security::Security::default()))
}

fn app_with_security(state: AppState, security: Arc<security::Security>) -> Router {
    Router::new()
        .route("/health", get(health))
        .merge(tasks::routes())
        .merge(ui::routes())
        .nest(
            "/api",
            api::routes().layer(DefaultBodyLimit::max(API_BODY_LIMIT)),
        )
        .with_state(state)
        .layer(Extension(security.clone()))
        .layer(middleware::from_fn_with_state(security, security::guard))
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
    let security = Arc::new(security::Security::from_env()?);
    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite://tasks.db".to_string());

    let pool = make_pool(&database_url).await?;
    tasks::init_db(&pool).await?;

    let port = match port_from_env(std::env::var("PORT").ok()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let listener = match bind(port).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!("webserver listening on http://127.0.0.1:{port} (db: {database_url})");

    axum::serve(
        listener,
        app_with_security(
            AppState {
                pool,
                index: Arc::new(indexer::IndexService::default()),
            },
            security,
        ),
    )
    .await?;
    Ok(())
}

/// Port from the `PORT` env var; 3000 when unset or empty.
fn port_from_env(value: Option<String>) -> anyhow::Result<u16> {
    let Some(raw) = value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    else {
        return Ok(3000);
    };
    match raw.parse::<u16>() {
        Ok(p) if p > 0 => Ok(p),
        _ => anyhow::bail!(
            "PORT không hợp lệ: \"{raw}\". Dùng một số từ 1 đến 65535, ví dụ PORT=3001."
        ),
    }
}

/// Bind on 127.0.0.1, turning "address in use" into an actionable message.
async fn bind(port: u16) -> anyhow::Result<tokio::net::TcpListener> {
    match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
        Ok(l) => Ok(l),
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => anyhow::bail!(
            "Cổng {port} đang được một chương trình khác dùng (có thể là một webserver khác vẫn đang chạy).\n\
             Tắt chương trình đó, hoặc chạy trên cổng khác:\n\
             \x20 PowerShell: $env:PORT=\"{next}\"; cargo run --release -p webserver\n\
             \x20 Git Bash:   PORT={next} cargo run --release -p webserver",
            next = port.checked_add(1).unwrap_or(3001)
        ),
        Err(e) => anyhow::bail!("Không mở được cổng {port}: {e}"),
    }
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
            index: Arc::new(indexer::IndexService::default()),
        })
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn port_defaults_to_3000() {
        assert_eq!(port_from_env(None).unwrap(), 3000);
        assert_eq!(port_from_env(Some("  ".into())).unwrap(), 3000);
    }

    #[test]
    fn port_parses_valid_values() {
        assert_eq!(port_from_env(Some("3001".into())).unwrap(), 3001);
        assert_eq!(port_from_env(Some(" 8080 ".into())).unwrap(), 8080);
    }

    #[test]
    fn port_rejects_invalid_values() {
        for bad in ["0", "65536", "abc", "-1"] {
            let err = port_from_env(Some(bad.into())).unwrap_err().to_string();
            assert!(err.contains("PORT không hợp lệ"), "{bad}: {err}");
        }
    }

    #[tokio::test]
    async fn busy_port_gives_actionable_message() {
        // Hold a random free port, then try to bind it again.
        let holder = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = holder.local_addr().unwrap().port();
        let err = bind(port).await.unwrap_err().to_string();
        assert!(err.contains(&format!("Cổng {port} đang được")), "{err}");
        assert!(err.contains(&format!("PORT={}", port + 1)), "{err}");
    }

    #[tokio::test]
    async fn server_binds_only_to_loopback() {
        let listener = bind(0).await.unwrap();
        assert!(listener.local_addr().unwrap().ip().is_loopback());
    }
}
