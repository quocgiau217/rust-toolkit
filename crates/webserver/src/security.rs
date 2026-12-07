//! Local-server guardrails. These do not turn this app into a multi-tenant service.
use axum::{
    extract::{Request, State},
    http::StatusCode,
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

pub struct Security {
    token: Option<String>,
    pub root: Option<PathBuf>,
    rate: Mutex<(Instant, u32)>,
    workers: Semaphore,
}

impl Default for Security {
    fn default() -> Self {
        Self {
            token: None,
            root: None,
            rate: Mutex::new((Instant::now(), 0)),
            workers: Semaphore::new(4),
        }
    }
}

impl Security {
    pub fn from_env() -> anyhow::Result<Self> {
        let token = std::env::var("TOOLKIT_TOKEN")
            .ok()
            .filter(|s| !s.is_empty());
        if token
            .as_ref()
            .is_some_and(|s| s.len() < 32 || !s.bytes().all(|b| b.is_ascii_graphic()))
        {
            anyhow::bail!("TOOLKIT_TOKEN cần ít nhất 32 ký tự ASCII không chứa khoảng trắng.");
        }
        let root = std::env::var_os("TOOLKIT_ROOT")
            .map(PathBuf::from)
            .unwrap_or(std::env::current_dir()?);
        let root = root.canonicalize()?;
        if !root.is_dir() {
            anyhow::bail!("TOOLKIT_ROOT phải là thư mục đang tồn tại.");
        }
        Ok(Self {
            token,
            root: Some(root),
            ..Self::default()
        })
    }

    pub fn resolve_path(&self, input: &Path) -> Result<PathBuf, String> {
        let candidate = match &self.root {
            Some(root) if input.is_relative() => root.join(input),
            _ => input.to_path_buf(),
        };
        let path = candidate
            .canonicalize()
            .map_err(|_| format!("path not found: {}", input.display()))?;
        if self
            .root
            .as_ref()
            .is_some_and(|root| !path.starts_with(root))
        {
            return Err("Đường dẫn nằm ngoài thư mục được phép tìm kiếm (TOOLKIT_ROOT).".into());
        }
        Ok(path)
    }
}

fn rejected(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({"error": message}))).into_response()
}

pub async fn guard(State(config): State<Arc<Security>>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if !(path.starts_with("/api/") || path == "/tasks" || path.starts_with("/tasks/")) {
        return next.run(request).await;
    }
    // No CORS: reject cross-origin browser requests before reading their bodies.
    if let Some(origin) = request.headers().get("origin") {
        let allowed = request
            .headers()
            .get("host")
            .and_then(|s| s.to_str().ok())
            .is_some_and(|host| origin.to_str().ok() == Some(format!("http://{host}").as_str()));
        if !allowed {
            return rejected(StatusCode::FORBIDDEN, "Yêu cầu từ trang khác bị từ chối.");
        }
    }
    if request
        .headers()
        .get("sec-fetch-site")
        .is_some_and(|s| s == "cross-site")
    {
        return rejected(StatusCode::FORBIDDEN, "Yêu cầu từ trang khác bị từ chối.");
    }
    // Bounded global budget also covers failed authorization attempts.
    let allowed = {
        let mut rate = config.rate.lock().unwrap_or_else(|e| e.into_inner());
        if rate.0.elapsed() >= Duration::from_secs(60) {
            *rate = (Instant::now(), 0);
        }
        rate.1 += 1;
        rate.1 <= 120
    };
    if !allowed {
        return rejected(
            StatusCode::TOO_MANY_REQUESTS,
            "Quá nhiều yêu cầu. Vui lòng thử lại sau một phút.",
        );
    }
    if let Some(expected) = &config.token {
        let supplied = request
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or("");
        // Compare every byte, without returning at the first difference.
        let mut difference = expected.len() ^ supplied.len();
        for (index, byte) in expected.bytes().enumerate() {
            difference |= usize::from(byte ^ supplied.as_bytes().get(index).copied().unwrap_or(0));
        }
        if difference != 0 {
            return rejected(
                StatusCode::UNAUTHORIZED,
                "Cần khóa truy cập hợp lệ. Bấm Khóa truy cập để nhập khóa của máy chủ.",
            );
        }
    }
    let Ok(_permit) = config.workers.try_acquire() else {
        return rejected(
            StatusCode::TOO_MANY_REQUESTS,
            "Máy chủ đang xử lý 4 tác vụ. Vui lòng đợi rồi thử lại.",
        );
    };
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, middleware, routing::get, Router};
    use tower::ServiceExt;

    #[tokio::test]
    async fn guard_checks_token_origin_and_rate() {
        let config = Arc::new(Security {
            token: Some("test-token".into()),
            ..Security::default()
        });
        let app = Router::new()
            .route("/tasks", get(|| async { "ok" }))
            .layer(middleware::from_fn_with_state(config.clone(), guard));
        let req = || {
            Request::builder()
                .uri("/tasks")
                .body(Body::empty())
                .unwrap()
        };
        assert_eq!(
            app.clone().oneshot(req()).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let authenticated = || {
            Request::builder()
                .uri("/tasks")
                .header("authorization", "Bearer test-token")
                .body(Body::empty())
                .unwrap()
        };
        assert_eq!(
            app.clone().oneshot(authenticated()).await.unwrap().status(),
            StatusCode::OK
        );
        let cross_origin = Request::builder()
            .uri("/tasks")
            .header("host", "127.0.0.1:3000")
            .header("origin", "https://untrusted.example")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            app.clone().oneshot(cross_origin).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        config.rate.lock().unwrap().1 = 120;
        assert_eq!(
            app.oneshot(authenticated()).await.unwrap().status(),
            StatusCode::TOO_MANY_REQUESTS
        );
    }

    #[test]
    fn paths_are_canonical_and_confined() {
        let root = std::env::current_dir().unwrap().canonicalize().unwrap();
        let config = Security {
            root: Some(root.clone()),
            ..Security::default()
        };
        assert_eq!(config.resolve_path(Path::new(".")).unwrap(), root);
        assert!(config.resolve_path(Path::new("..")).is_err());
        assert!(config.resolve_path(&std::env::temp_dir()).is_err());
    }
}
