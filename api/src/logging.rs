use crate::auth::{DELEGATION_HEADER, IDENTITY_HEADER};
use axum::{
    extract::{MatchedPath, Request},
    middleware::Next,
    response::Response,
};
use std::time::Instant;
use summer::tracing::{event, Level};
use uuid::Uuid;

pub(super) async fn request(request: Request, next: Next) -> Response {
    let started = Instant::now();
    let request_id = Uuid::new_v4().to_string();
    // Extension methods and unmatched paths can contain arbitrary user input.
    let method = request.method().clone();
    let method = match method.as_str() {
        known @ ("GET" | "HEAD" | "POST" | "PUT" | "DELETE" | "PATCH" | "OPTIONS" | "CONNECT"
        | "TRACE") => known,
        _ => "OTHER",
    };
    let matched = request.extensions().get::<MatchedPath>().cloned();
    let route = matched.as_ref().map_or("unmatched", MatchedPath::as_str);
    let credential_headers = matches!(
        (method, route),
        ("GET", "/api/v1/me")
            | (
                "POST",
                "/api/v1/papers" | "/api/v1/papers/review-task" | "/api/v1/papers/reviews"
            )
    )
    .then(|| {
        (
            request.headers().contains_key(IDENTITY_HEADER),
            request.headers().contains_key(DELEGATION_HEADER),
        )
    });
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        "x-request-id",
        request_id.parse().expect("UUID is an ASCII header value"),
    );
    let status = response.status();
    let duration_ms = started.elapsed().as_millis() as u64;
    macro_rules! completion {
        ($level:expr $(, $field:ident)*) => {
            event!($level, event = "http_request", %request_id, method, route, status = status.as_u16(), duration_ms $(, $field)*)
        };
    }
    if let (401 | 403, Some((identity_header_present, delegation_header_present))) =
        (status.as_u16(), credential_headers)
    {
        completion!(
            Level::WARN,
            identity_header_present,
            delegation_header_present
        );
    } else if status.is_server_error() {
        completion!(Level::ERROR);
    } else if status.is_client_error() {
        completion!(Level::WARN);
    } else if status.is_success() && route == "/api/healthz" {
        completion!(Level::DEBUG);
    } else {
        completion!(Level::INFO);
    }
    response
}
