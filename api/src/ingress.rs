use crate::{runtime_policy, ApiError};
use axum::{
    extract::{MatchedPath, Request, State},
    http::{header::RETRY_AFTER, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::Semaphore, time::Instant};

/// The three counters belong to one API replica. Their keys are matched routes
/// installed by Axum. Forwarded client headers never select a counter.
pub(super) struct Limits {
    public_problems: Arc<crate::problems::PublicProblems>,
    in_flight: Semaphore,
    epoch: Instant,
    catalog: Mutex<(u64, u32)>,
    votes: Mutex<(u64, u32)>,
    auth: Mutex<(u64, u32)>,
}

impl Limits {
    // verus-boundary a1096c6f902b8dfbd39d4595f026a98ab7c90a20f935219775829dd15349d038 Allocates the process-local semaphore, clock and route counters when the Axum router is created.
    pub(super) fn new(public_problems: Arc<crate::problems::PublicProblems>) -> Self {
        Self {
            public_problems,
            in_flight: Semaphore::new(32),
            epoch: Instant::now(),
            catalog: Default::default(),
            votes: Default::default(),
            auth: Default::default(),
        }
    }
}

impl Limits {
    // verus-boundary 7903c010055bbdafaa648024b593189a7d5bd0985868f4dcfee247956b6166dc Selects a server-registered Axum route counter, samples its clock under the lock and applies origin_window_count.
    fn charge(&self, bucket: &Mutex<(u64, u32)>) -> bool {
        let mut window = bucket.lock().expect("origin counter lock");
        let now = self.epoch.elapsed().as_secs();
        if let Some(count) = runtime_policy::origin_window_count(window.0 == now, window.1, 64) {
            *window = (now, count);
            true
        } else {
            false
        }
    }
}

// verus-boundary bde94a76b27d46343aa9af38d31ad0b9e5155cba8dfd147cce55f4edb78b1507 Applies origin admission to Axum routes, acquires a Tokio semaphore permit, and runs the handler under the selected read deadline.
pub(super) async fn admit(State(limits): State<Arc<Limits>>, req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(MatchedPath::as_str)
        .unwrap_or_default();
    let auth = route.starts_with("/api/auth/nyxid/");
    let list = matches!(route, "/api/v1/problems" | "/api/v1/paper-works");
    let detail = matches!(
        route,
        "/api/v1/problems/{problemId}" | "/api/v1/paper-works/{id}"
    );
    let lane = runtime_policy::origin_lane(
        route == "/api/healthz",
        detail || (list && crate::problems::catalog_search(req.uri().query())),
        route == "/api/v1/problems/{problemId}/vote",
        auth,
    );
    use runtime_policy::OriginLane;
    let within_rate = match lane {
        OriginLane::Health => return next.run(req).await,
        OriginLane::Catalog => limits.charge(&limits.catalog),
        OriginLane::Votes => limits.charge(&limits.votes),
        OriginLane::Auth => limits.charge(&limits.auth),
        OriginLane::Other => true,
    };
    if !within_rate {
        let mut response =
            ApiError(StatusCode::TOO_MANY_REQUESTS, "origin_rate_limited").into_response();
        response
            .headers_mut()
            .insert(RETRY_AFTER, "1".parse().unwrap());
        return response;
    }
    let Ok(_slot) = limits.in_flight.try_acquire() else {
        return ApiError(StatusCode::SERVICE_UNAVAILABLE, "origin_busy").into_response();
    };
    let deadline = runtime_policy::origin_deadline_seconds(
        matches!(*req.method(), Method::GET | Method::HEAD),
        route == "/api/v1/admin/backups/catalog",
        auth,
        list || detail
            || matches!(lane, OriginLane::Votes)
            || route == "/api/v1/problems/{problemId}/proofs",
        limits.public_problems.evidence_prepared.initialized(),
    );
    // A WebSocket upgrade returns its handshake response here. The upgraded
    // socket has its own semaphore and heartbeat for the rest of its lifetime.
    tokio::time::timeout(Duration::from_secs(deadline), next.run(req))
        .await
        .unwrap_or_else(|_| ApiError(StatusCode::GATEWAY_TIMEOUT, "origin_timeout").into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request as HttpRequest, routing::get, Router};
    use tower::ServiceExt;

    async fn call(router: &Router, path: &str) -> Response {
        let request = HttpRequest::get(path).body(Body::empty()).unwrap();
        router.clone().oneshot(request).await.unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn origin_rejects_full_capacity_and_recovers_across_route_groups_and_seconds() {
        let limits = Arc::new(Limits::new(Default::default()));
        let router = Router::new()
            .route("/api/healthz", get(|| async {}))
            .route("/api/v1/problems", get(|| async {}))
            .route("/api/v1/problems/{problemId}", get(|| async {}))
            .route("/api/v1/problems/{problemId}/vote", get(|| async {}))
            .route("/api/auth/nyxid/session", get(|| async {}))
            .layer(axum::middleware::from_fn_with_state(limits.clone(), admit));
        let all = limits.in_flight.acquire_many(32).await.unwrap();
        assert_eq!(call(&router, "/api/healthz").await.status(), StatusCode::OK);
        assert_eq!(
            call(&router, "/api/v1/problems").await.status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        drop(all);
        tokio::time::advance(Duration::from_secs(1)).await;
        for _ in 0..64 {
            assert_eq!(
                call(&router, "/api/v1/problems?q=math").await.status(),
                StatusCode::OK
            );
        }
        assert_eq!(
            call(&router, "/api/v1/problems?locale=en").await.status(),
            StatusCode::OK
        );
        assert_eq!(
            call(&router, "/api/v1/problems?%71=math").await.status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        let limited = call(&router, "/api/v1/problems/example").await;
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(limited.headers()[RETRY_AFTER], "1");
        assert_eq!(
            call(&router, "/api/v1/problems/example/vote")
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            call(&router, "/api/auth/nyxid/session").await.status(),
            StatusCode::OK
        );
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(
            call(&router, "/api/v1/problems/example").await.status(),
            StatusCode::OK
        );
    }

    #[tokio::test(start_paused = true)]
    async fn origin_deadline_releases_slot_and_preserves_long_operation_budget() {
        async fn delayed() {
            tokio::time::sleep(Duration::from_secs(21)).await;
        }
        let limits = Arc::new(Limits::new(Default::default()));
        let router = Router::new()
            .route("/api/v1/problems", get(delayed).post(delayed))
            .route("/api/v1/admin/backups/catalog", get(delayed))
            .layer(axum::middleware::from_fn_with_state(limits.clone(), admit));
        assert_eq!(
            call(&router, "/api/v1/problems").await.status(),
            StatusCode::OK
        );
        limits.public_problems.evidence_prepared.set(()).unwrap();
        assert_eq!(
            call(&router, "/api/v1/problems").await.status(),
            StatusCode::GATEWAY_TIMEOUT
        );
        assert_eq!(limits.in_flight.available_permits(), 32);
        assert_eq!(
            call(&router, "/api/v1/admin/backups/catalog")
                .await
                .status(),
            StatusCode::OK
        );
        let write = HttpRequest::post("/api/v1/problems")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            router.oneshot(write).await.unwrap().status(),
            StatusCode::OK
        );
    }
}
