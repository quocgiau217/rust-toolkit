//! The dashboard UI: three static files embedded at compile time so the
//! binary is self-contained (no external CDN, works offline).

use axum::{
    http::header::{CACHE_CONTROL, CONTENT_TYPE},
    response::IntoResponse,
    routing::get,
    Router,
};

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLE_CSS: &str = include_str!("../ui/style.css");
const APP_JS: &str = include_str!("../ui/app.js");

/// Serve an embedded file with its content-type and `cache-control: no-cache`.
fn asset(content_type: &'static str, body: &'static str) -> impl IntoResponse {
    (
        [(CONTENT_TYPE, content_type), (CACHE_CONTROL, "no-cache")],
        body,
    )
}

async fn index() -> impl IntoResponse {
    asset("text/html; charset=utf-8", INDEX_HTML)
}

async fn style() -> impl IntoResponse {
    asset("text/css; charset=utf-8", STYLE_CSS)
}

async fn script() -> impl IntoResponse {
    asset("text/javascript; charset=utf-8", APP_JS)
}

/// `GET /`, `/style.css`, `/app.js`. Generic over state so it merges anywhere.
pub fn routes<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new()
        .route("/", get(index))
        .route("/style.css", get(style))
        .route("/app.js", get(script))
}

#[cfg(test)]
mod tests {
    use crate::test_support::test_app;
    use axum::body::{to_bytes, Body};
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    async fn get(path: &str) -> (StatusCode, String, String, Vec<u8>) {
        let resp = test_app()
            .await
            .oneshot(Request::get(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let header = |name: &str| {
            resp.headers()
                .get(name)
                .map(|v| v.to_str().unwrap().to_string())
                .unwrap_or_default()
        };
        let (ct, cc) = (header("content-type"), header("cache-control"));
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        (status, ct, cc, body.to_vec())
    }

    #[tokio::test]
    async fn index_is_html_with_charset() {
        let (status, ct, cc, body) = get("/").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ct, "text/html; charset=utf-8");
        assert_eq!(cc, "no-cache");
        assert_eq!(body, super::INDEX_HTML.as_bytes());
    }

    #[tokio::test]
    async fn css_and_js_have_their_types() {
        let (status, ct, cc, _) = get("/style.css").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ct, "text/css; charset=utf-8");
        assert_eq!(cc, "no-cache");

        let (status, ct, cc, _) = get("/app.js").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ct, "text/javascript; charset=utf-8");
        assert_eq!(cc, "no-cache");
    }
}
