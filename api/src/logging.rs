use crate::auth::{DELEGATION_HEADER, IDENTITY_HEADER};
use crate::problems::CatalogPageFailure;
use axum::{
    extract::{MatchedPath, Request},
    middleware::Next,
    response::Response,
};
use std::time::Instant;
use summer::tracing::{event, Level};
use uuid::Uuid;

/// A completed operation. Callers supply stable names so the same query works across replicas.
pub(crate) fn operation_timing(operation: &'static str, outcome: &'static str, started: Instant) {
    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    event!(
        Level::INFO,
        event = "operation_timing",
        operation,
        outcome,
        duration_ms
    );
}

pub(crate) async fn timed_result<T, E>(
    operation: &'static str,
    work: impl std::future::IntoFuture<Output = Result<T, E>>,
) -> Result<T, E> {
    let started = Instant::now();
    let result = work.await;
    operation_timing(
        operation,
        if result.is_ok() { "ok" } else { "error" },
        started,
    );
    result
}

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
        ($level:expr $(, $($fields:tt)+)?) => {
            event!($level, event = "http_request", %request_id, method, route, status = status.as_u16(), duration_ms $(, $($fields)+)?)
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
        if let Some(failure) = response.extensions_mut().remove::<CatalogPageFailure>() {
            completion!(
                Level::ERROR,
                catalog_stage = failure.stage,
                mongo_error_code = failure.mongo_error_code
            );
        } else {
            completion!(Level::ERROR);
        }
    } else if status.is_client_error() {
        completion!(Level::WARN);
    } else if status.is_success() && route == "/api/healthz" {
        completion!(Level::DEBUG);
    } else {
        completion!(Level::INFO);
    }
    response
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{
        future::Future,
        io::{self, Write},
        sync::{Arc, Mutex},
    };
    use summer::tracing::instrument::WithSubscriber;

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub(crate) async fn capture<T>(work: impl Future<Output = T>) -> (T, Vec<serde_json::Value>) {
        let bytes = Buffer::default();
        let writer = bytes.clone();
        let subscriber = tracing_subscriber::fmt()
            .json()
            .with_writer(move || writer.clone())
            .finish();
        let result = work.with_subscriber(subscriber).await;
        let bytes = bytes.0.lock().unwrap();
        let records = std::str::from_utf8(&bytes)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        (result, records)
    }
}
