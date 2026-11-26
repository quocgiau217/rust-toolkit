//! webserver — Axum REST API over SQLite (`sqlx`) for a `tasks` resource.
//!
//! Full CRUD plus a health check. The `tasks` table is created on startup.
//! We deliberately use the **runtime** query API (`sqlx::query`/`query_as`),
//! not the compile-time `query!` macros, so the build needs no live database.
//!
//! Endpoints (see docs/SPEC.md):
//!   GET    /health      -> {"status":"ok"}
//!   GET    /tasks       -> [Task]
//!   GET    /tasks/:id   -> Task | 404
//!   POST   /tasks       -> 201 + Task      (body {"title": "..."})
//!   PUT    /tasks/:id   -> Task | 404      (body {"title"?, "done"?})
//!   DELETE /tasks/:id   -> 204 | 404

use axum::{
    extract::{
        rejection::{JsonRejection, PathRejection},
        Path, State,
    },
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use std::str::FromStr;

/// A task as stored and returned over the API.
///
/// The SQLite `done` column is an INTEGER (0/1); it is mapped to a JSON bool.
#[derive(Debug, Clone, Serialize)]
struct Task {
    id: i64,
    title: String,
    done: bool,
    created_at: String,
}

impl Task {
    /// Build a `Task` from raw column values, mapping the integer `done` to bool.
    fn from_row(id: i64, title: String, done: i64, created_at: String) -> Self {
        Task {
            id,
            title,
            done: done != 0,
            created_at,
        }
    }
}

/// Body for `POST /tasks`.
#[derive(Debug, Deserialize)]
struct CreateTask {
    title: String,
}

/// Body for `PUT /tasks/:id`. Both fields optional (partial update).
#[derive(Debug, Deserialize)]
struct UpdateTask {
    title: Option<String>,
    done: Option<bool>,
}

/// Application error that renders as a JSON response with the right status.
#[derive(Debug, thiserror::Error)]
enum AppError {
    #[error("task not found")]
    NotFound,
    #[error("{0}")]
    BadRequest(String),
    #[error("database error")]
    Db(#[from] sqlx::Error),
}

// Extractor rejections (non-numeric id, malformed/missing JSON body, wrong
// content-type) become JSON 400s instead of axum's default plain-text bodies.
impl From<PathRejection> for AppError {
    fn from(rejection: PathRejection) -> Self {
        AppError::BadRequest(rejection.body_text())
    }
}

impl From<JsonRejection> for AppError {
    fn from(rejection: JsonRejection) -> Self {
        AppError::BadRequest(rejection.body_text())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = match &self {
            AppError::NotFound => StatusCode::NOT_FOUND,
            AppError::BadRequest(_) => StatusCode::BAD_REQUEST,
            AppError::Db(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let body = Json(serde_json::json!({ "error": self.to_string() }));
        (status, body).into_response()
    }
}

/// Shared handler state: the connection pool.
#[derive(Clone)]
struct AppState {
    pool: SqlitePool,
}

// ---------------------------------------------------------------------------
// Data-access helpers (kept free of HTTP concerns so they are easy to unit-test)
// ---------------------------------------------------------------------------

/// Column list reused across SELECT queries, in `Task::from_row` order.
const TASK_COLS: &str = "id, title, done, created_at";

/// Create the `tasks` table if it does not already exist.
async fn init_db(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS tasks (\
            id INTEGER PRIMARY KEY AUTOINCREMENT, \
            title TEXT NOT NULL, \
            done INTEGER NOT NULL DEFAULT 0, \
            created_at TEXT NOT NULL)",
    )
    .execute(pool)
    .await?;
    Ok(())
}

async fn db_list_tasks(pool: &SqlitePool) -> Result<Vec<Task>, sqlx::Error> {
    let rows = sqlx::query_as::<_, (i64, String, i64, String)>(&format!(
        "SELECT {TASK_COLS} FROM tasks ORDER BY id"
    ))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, done, created_at)| Task::from_row(id, title, done, created_at))
        .collect())
}

async fn db_get_task(pool: &SqlitePool, id: i64) -> Result<Option<Task>, sqlx::Error> {
    let row = sqlx::query_as::<_, (i64, String, i64, String)>(&format!(
        "SELECT {TASK_COLS} FROM tasks WHERE id = ?"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, title, done, created_at)| Task::from_row(id, title, done, created_at)))
}

/// Insert a task. `created_at` is set to an RFC3339 UTC timestamp; `done` = false.
async fn db_create_task(pool: &SqlitePool, title: &str) -> Result<Task, sqlx::Error> {
    // strftime(...'now') yields e.g. "2026-11-26T12:34:56Z" (valid RFC3339 UTC).
    // RETURNING gives us the row (incl. the autoincrement id) in one round-trip.
    let (id, title, done, created_at) = sqlx::query_as::<_, (i64, String, i64, String)>(&format!(
        "INSERT INTO tasks (title, done, created_at) \
         VALUES (?, 0, strftime('%Y-%m-%dT%H:%M:%SZ','now')) \
         RETURNING {TASK_COLS}"
    ))
    .bind(title)
    .fetch_one(pool)
    .await?;
    Ok(Task::from_row(id, title, done, created_at))
}

/// Apply a partial update. Returns `None` if no such task exists.
async fn db_update_task(
    pool: &SqlitePool,
    id: i64,
    patch: &UpdateTask,
) -> Result<Option<Task>, sqlx::Error> {
    // COALESCE keeps the existing value when a field is omitted. Binding the
    // bool as i64 (0/1) keeps the column integer-typed.
    let done_opt: Option<i64> = patch.done.map(|b| b as i64);
    let row = sqlx::query_as::<_, (i64, String, i64, String)>(&format!(
        "UPDATE tasks SET \
            title = COALESCE(?, title), \
            done  = COALESCE(?, done) \
         WHERE id = ? \
         RETURNING {TASK_COLS}"
    ))
    .bind(patch.title.as_deref())
    .bind(done_opt)
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(id, title, done, created_at)| Task::from_row(id, title, done, created_at)))
}

/// Delete a task. Returns `true` if a row was removed.
async fn db_delete_task(pool: &SqlitePool, id: i64) -> Result<bool, sqlx::Error> {
    let res = sqlx::query("DELETE FROM tasks WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

// ---------------------------------------------------------------------------
// HTTP handlers
// ---------------------------------------------------------------------------

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok" }))
}

async fn list_tasks(State(state): State<AppState>) -> Result<Json<Vec<Task>>, AppError> {
    Ok(Json(db_list_tasks(&state.pool).await?))
}

async fn get_task(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> Result<Json<Task>, AppError> {
    let Path(id) = id?;
    db_get_task(&state.pool, id)
        .await?
        .map(Json)
        .ok_or(AppError::NotFound)
}

async fn create_task(
    State(state): State<AppState>,
    body: Result<Json<CreateTask>, JsonRejection>,
) -> Result<(StatusCode, Json<Task>), AppError> {
    let Json(body) = body?;
    let title = body.title.trim();
    if title.is_empty() {
        return Err(AppError::BadRequest("title must not be empty".into()));
    }
    let task = db_create_task(&state.pool, title).await?;
    Ok((StatusCode::CREATED, Json(task)))
}

async fn update_task(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
    body: Result<Json<UpdateTask>, JsonRejection>,
) -> Result<Json<Task>, AppError> {
    let Path(id) = id?;
    let Json(mut body) = body?;
    // Store the trimmed title (matching POST), rejecting blank ones.
    if let Some(title) = body.title.take() {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err(AppError::BadRequest("title must not be empty".into()));
        }
        body.title = Some(trimmed.to_string());
    }
    db_update_task(&state.pool, id, &body)
        .await?
        .map(Json)
        .ok_or(AppError::NotFound)
}

async fn delete_task(
    State(state): State<AppState>,
    id: Result<Path<i64>, PathRejection>,
) -> Result<StatusCode, AppError> {
    let Path(id) = id?;
    if db_delete_task(&state.pool, id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::NotFound)
    }
}

/// Build the router with all routes wired to shared state.
fn app(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/tasks", get(list_tasks).post(create_task))
        .route(
            "/tasks/{id}",
            get(get_task).put(update_task).delete(delete_task),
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
    init_db(&pool).await?;

    let addr = "127.0.0.1:3000";
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("webserver listening on http://{addr} (db: {database_url})");

    axum::serve(listener, app(AppState { pool })).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// The integer-to-bool mapping SQLite needs for the `done` column.
    #[test]
    fn done_integer_maps_to_bool() {
        assert!(!Task::from_row(1, "a".into(), 0, "t".into()).done);
        assert!(Task::from_row(1, "a".into(), 1, "t".into()).done);
        // Any nonzero integer is truthy.
        assert!(Task::from_row(1, "a".into(), 5, "t".into()).done);
    }

    /// Build a hermetic single-connection in-memory pool for tests.
    async fn mem_pool() -> SqlitePool {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:").unwrap();
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        init_db(&pool).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn create_then_fetch_roundtrips() {
        let pool = mem_pool().await;

        let created = db_create_task(&pool, "write tests").await.unwrap();
        assert_eq!(created.title, "write tests");
        assert!(!created.done);
        assert!(!created.created_at.is_empty());

        let fetched = db_get_task(&pool, created.id).await.unwrap().unwrap();
        assert_eq!(fetched.id, created.id);
        assert_eq!(fetched.title, "write tests");
        assert!(!fetched.done);

        let all = db_list_tasks(&pool).await.unwrap();
        assert_eq!(all.len(), 1);
    }

    #[tokio::test]
    async fn update_and_delete_behave() {
        let pool = mem_pool().await;
        let t = db_create_task(&pool, "task").await.unwrap();

        // Toggle done, leave title alone.
        let patch = UpdateTask {
            title: None,
            done: Some(true),
        };
        let updated = db_update_task(&pool, t.id, &patch).await.unwrap().unwrap();
        assert!(updated.done);
        assert_eq!(updated.title, "task");

        // Missing id updates/deletes return None/false.
        assert!(db_update_task(&pool, 9999, &patch).await.unwrap().is_none());
        assert!(!db_delete_task(&pool, 9999).await.unwrap());

        // Real delete removes it.
        assert!(db_delete_task(&pool, t.id).await.unwrap());
        assert!(db_get_task(&pool, t.id).await.unwrap().is_none());
    }

    // --- Router-level tests: drive the real `app()` with tower's `oneshot`. ---

    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    /// Send one request through the full router; return status + parsed JSON body.
    async fn send(req: Request<Body>) -> (StatusCode, serde_json::Value) {
        let app = app(AppState {
            pool: mem_pool().await,
        });
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| panic!("body is not JSON: {:?}", String::from_utf8_lossy(&bytes)));
        (status, json)
    }

    #[tokio::test]
    async fn non_numeric_id_is_json_400() {
        let req = Request::get("/tasks/abc").body(Body::empty()).unwrap();
        let (status, json) = send(req).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(json["error"].is_string(), "got {json}");
    }

    #[tokio::test]
    async fn malformed_or_missing_json_is_json_400() {
        let post = |ct: Option<&str>, body: &'static str| {
            let mut b = Request::post("/tasks");
            if let Some(ct) = ct {
                b = b.header("content-type", ct);
            }
            b.body(Body::from(body)).unwrap()
        };
        for req in [
            post(Some("application/json"), "{bad json"), // syntax error
            post(None, r#"{"title":"x"}"#),              // no content-type
            post(Some("application/json"), r#"{"nope":1}"#), // missing title
        ] {
            let (status, json) = send(req).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert!(json["error"].is_string(), "got {json}");
        }
    }

    #[tokio::test]
    async fn put_stores_trimmed_title() {
        let pool = mem_pool().await;
        let t = db_create_task(&pool, "orig").await.unwrap();
        let app = app(AppState { pool });
        let req = Request::put(format!("/tasks/{}", t.id))
            .header("content-type", "application/json")
            .body(Body::from(r#"{"title":"  padded  "}"#))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["title"], "padded");
    }
}
