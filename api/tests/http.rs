use crate::{router, App};
use axum::{
    body::{to_bytes, Body},
    http::{HeaderMap, Method, Request, StatusCode},
};
use serde_json::Value;
use tower::ServiceExt;

pub(crate) async fn call(
    app: &App,
    method: Method,
    path: &str,
    headers: HeaderMap,
    body: Value,
) -> (StatusCode, HeaderMap, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    req.headers_mut().extend(headers);
    let (parts, body) = router(app.clone())
        .await
        .unwrap()
        .oneshot(req)
        .await
        .unwrap()
        .into_parts();
    let bytes = to_bytes(body, 8 << 20).await.unwrap();
    (
        parts.status,
        parts.headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
pub(crate) async fn expect(
    app: &App,
    m: Method,
    path: &str,
    h: &HeaderMap,
    body: Value,
    status: u16,
) -> Value {
    let (s, _, value) = call(app, m, path, h.clone(), body).await;
    assert_eq!(s.as_u16(), status, "{path} {value}");
    value
}

#[path = "public_stats.rs"]
pub(crate) mod public_stats;
