use super::*;
use crate::auth::tests::{defaults, mongo_fixture, settings, MockServer};
use crate::Application;
use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Form, Json, Router,
};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Instant,
};

// A test binary cannot dispatch to the production endpoint. Bind this hook
// independently on every replica before exercising access.
impl OAuth {
    pub(crate) fn mock_endpoint(&mut self, base: &url::Url) {
        assert_eq!(base.scheme(), "http");
        assert_eq!(base.host_str(), Some("127.0.0.1"));
        assert!(base.port().is_some());
        self.endpoint = Some(base.join("/oauth/token").unwrap());
    }
}

#[derive(Clone, Default)]
struct Provider {
    requests: Arc<AtomicUsize>,
}

async fn issue(
    State(provider): State<Provider>,
    headers: axum::http::HeaderMap,
    Form(mut fields): Form<HashMap<String, String>>,
) -> Response {
    let seq = provider.requests.fetch_add(1, Ordering::SeqCst) + 1;
    assert_eq!(fields.len(), 4);
    assert_eq!(
        fields.remove("grant_type").as_deref(),
        Some("client_credentials")
    );
    assert_eq!(
        fields.remove("scope").as_deref(),
        Some("deposit:write deposit:actions")
    );
    assert!(fields.remove("client_secret").as_deref() == Some("synthetic-confidential"));
    if headers.get("user-agent").and_then(|s| s.to_str().ok())
        != Some("Lean4Human-Zenodo/1.0 (+https://lean4human.org)")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut reply = json!({"scope":SCOPE,"token_type":"Bearer","user":{"id":"42"},
        "access_token":format!("mock-grant-{seq}"),"expires_in":300});
    match fields["client_id"].as_str() {
        "invalid_scope" => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"error":"invalid_scope"})),
            )
                .into_response()
        }
        "server_error" => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error":"invalid_client"})),
            )
                .into_response()
        }
        "corrected" | "owner_changed" if seq == 1 => {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error":"invalid_client"})),
            )
                .into_response();
        }
        "corrected" => (),
        "owner_changed" => reply["user"]["id"] = json!(43),
        "ok" => (),
        "number" => {
            reply["user"]["id"] = json!(42);
            reply["scope"] = json!("deposit:actions deposit:write");
        }
        "expired" => reply["expires_in"] = json!(0),
        "overflow" => reply["expires_in"] = json!(u64::MAX),
        "missing" => reply["scope"] = json!("deposit:write"),
        "extra" => reply["scope"] = json!("deposit:write deposit:actions other"),
        "duplicate" => reply["scope"] = json!("deposit:actions deposit:actions"),
        "wrong" => reply["user"]["id"] = json!(43),
        "noncanonical" => reply["user"]["id"] = json!("042"),
        "malformed" => reply["access_token"] = json!("bad\nheader"),
        "error" => reply["error"] = json!("access_denied"),
        "other" => reply["token_type"] = json!("other"),
        "denied" => return StatusCode::UNAUTHORIZED.into_response(),
        "forbidden" => return StatusCode::FORBIDDEN.into_response(),
        "limited" => {
            return (StatusCode::TOO_MANY_REQUESTS, "private upstream details").into_response()
        }
        "unavailable" => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        "interrupted" => return "{".into_response(),
        "oversize" => reply["unknown"] = json!("x".repeat(65536)),
        _ => panic!("unexpected mock client"),
    }
    Json(reply).into_response()
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn only_the_observed_forbidden_migration_can_reclaim_its_exact_generation() {
    use crate::zenodo::release;
    use mongodb::bson::DateTime;
    let (mut env, db) = mongo_fixture().await;
    env.insert("PUBLIC_BASE_URL".into(), "https://lean4human.org".into());
    let (mock, provider) = start_mock().await;
    let repo = 1490760938u64;
    let sha = "b8bac7e21dec068696f31f7951c97708cf346664";
    let run = 52005823765u64;
    let inbox = db.collection::<Document>("zenodoReleases");
    let grants = db.collection::<Document>(GRANTS);
    for case in [
        "site",
        "time",
        "seen",
        "batch",
        "uploader",
        "generation",
        "interrupted",
        "ok",
    ] {
        let mut local = env.clone();
        if case == "site" {
            local.insert("PUBLIC_BASE_URL".into(), "https://other.example".into());
        }
        configured(
            &mut local,
            if case == "interrupted" {
                "interrupted"
            } else {
                "ok"
            },
        );
        let app = replica(&local, &mock).await;
        let key = app.zenodo.as_ref().unwrap().cache_key();
        let origin = app.browser.as_ref().unwrap().public_origin();
        let mut pending =
            doc! {"_id":&key,"phase":"pending","generation":auth::secret(),"exchangeStarted":true};
        if case == "uploader" {
            pending.insert("uploader", "42");
        }
        grants.insert_one(pending).await.unwrap();
        let mut failed = doc! {"_id":format!("{repo}:{sha}"),"origin":origin,"problem":"topic","repo":repo.to_string(),
        "commit":sha,"run":run.to_string(),"attempt":1i64,"queued":false,"state":"failed",
        "grantSeenAt":DateTime::from_millis(1798327420922),"requeuedAt":DateTime::from_millis(1798327433911),
        "grantObservation":"a".repeat(64)};
        match case {
            "time" => {
                failed.insert("requeuedAt", DateTime::from_millis(1798327441000));
            }
            "seen" => {
                failed.remove("grantObservation");
            }
            "batch" => {
                failed.insert("batch", "accepted");
            }
            _ => {}
        }
        inbox.insert_one(&failed).await.unwrap();
        let before = provider.requests.load(Ordering::SeqCst);
        assert!(owner(&app, None).await.is_none());
        release::received(&app, "topic", repo, sha, run, 1)
            .await
            .unwrap();
        let row = inbox.find_one(doc! {"queued":true}).await.unwrap().unwrap();
        if case == "generation" {
            grants
                .update_one(
                    doc! {"_id":&key},
                    doc! {"$set":{"generation":auth::secret()}},
                )
                .await
                .unwrap();
        }
        let (b, c) = tokio::join!(replica(&local, &mock), replica(&local, &mock));
        let (x, y, z) = tokio::join!(
            owner(&app, Some(&row)),
            owner(&b, Some(&row)),
            owner(&c, Some(&row))
        );
        assert_eq!(x.or(y).or(z).is_some(), case == "ok", "{case}");
        if case != "ok" {
            assert!(owner(&b, Some(&row)).await.is_none());
        }
        assert_eq!(
            provider.requests.load(Ordering::SeqCst) - before,
            usize::from(matches!(case, "ok" | "interrupted")),
            "{case}"
        );
        grants.delete_one(doc! {"_id":key}).await.unwrap();
        inbox
            .delete_one(doc! {"_id":format!("{repo}:{sha}")})
            .await
            .unwrap();
    }
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn zenodo_grant_three_replicas_recover_a_definitive_client_rejection_once() {
    let (mut env, db) = mongo_fixture().await;
    configured(&mut env, "corrected");
    let (mock, provider) = start_mock().await;
    let (a, b, c) = tokio::join!(
        replica(&env, &mock),
        replica(&env, &mock),
        replica(&env, &mock)
    );
    assert!(owner(&a, None).await.is_none());
    assert_eq!(provider.requests.load(Ordering::SeqCst), 1);
    let start = Instant::now();
    let results = tokio::join!(owner(&a, None), owner(&b, None), owner(&c, None));
    let elapsed = start.elapsed();
    assert_eq!(provider.requests.load(Ordering::SeqCst), 2);
    assert_eq!(results.0.or(results.1).or(results.2).as_deref(), Some("42"));
    let mut times = vec![];
    for peer in [&a, &b, &c].into_iter().cycle().take(30) {
        let t = Instant::now();
        assert!(access(peer, "42").await.as_deref() == Some("mock-grant-2"));
        times.push(t.elapsed().as_micros());
    }
    times.sort_unstable();
    assert_eq!(provider.requests.load(Ordering::SeqCst), 2);
    let row = a
        .store
        .durable_collection(GRANTS)
        .find_one(doc! {})
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.get_str("phase").unwrap(), "ready");
    assert!(!row.to_string().contains("mock-grant"));
    assert!(!row.to_string().contains("synthetic-confidential"));
    println!(
        "mock OAuth peers=3 recovery_us={} hits=30 p95_us={} exchanges=2",
        elapsed.as_micros(),
        times[28]
    );
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn zenodo_grant_recovery_preserves_the_pinned_uploader() {
    let (mut env, db) = mongo_fixture().await;
    configured(&mut env, "owner_changed");
    let (mock, provider) = start_mock().await;
    let app = replica(&env, &mock).await;
    assert!(access(&app, "42").await.is_none());
    assert!(access(&app, "43").await.is_none());
    assert_eq!(provider.requests.load(Ordering::SeqCst), 1);
    assert!(owner(&app, None).await.is_none());
    assert!(access(&app, "42").await.is_none());
    assert_eq!(provider.requests.load(Ordering::SeqCst), 2);
    let row = app
        .store
        .durable_collection(GRANTS)
        .find_one(doc! {})
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.get_str("uploader").unwrap(), "42");
    assert!(!row.contains_key("grant"));
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn zenodo_grant_reacquires_only_for_the_same_owner_after_bearer_rejection() {
    let (mut env, db) = mongo_fixture().await;
    configured(&mut env, "ok");
    let (mock, provider) = start_mock().await;
    let app = replica(&env, &mock).await;
    let stale = access(&app, "42").await.unwrap();
    assert!(invalidate(&app, &stale, 401).await);
    let mut foreign = env.clone();
    foreign.insert("PUBLIC_BASE_URL".into(), "https://other.example".into());
    assert!(owner(&replica(&foreign, &mock).await, None).await.is_none());
    assert!(access(&app, "43").await.is_none());
    let fresh = access(&app, "42").await.expect("reacquire after HTTP 401");
    assert_ne!(fresh, stale);
    assert!(!invalidate(&app, &stale, 401).await);
    assert!(current(&app, "42", &fresh).await);
    assert_eq!(provider.requests.load(Ordering::SeqCst), 2);
    db.drop().await.unwrap();
}

async fn start_mock() -> (MockServer, Provider) {
    let provider = Provider::default();
    let server = MockServer::start(
        Router::new()
            .route("/oauth/token", post(issue))
            .with_state(provider.clone()),
    )
    .await;
    (server, provider)
}

fn configured(env: &mut Settings, client: &str) {
    env.insert("ZENODO_BASE_URL".into(), "https://zenodo.org".into());
    env.insert("ZENODO_CLIENT_ID".into(), client.into());
    env.insert(
        "ZENODO_CLIENT_SECRET".into(),
        "synthetic-confidential".into(),
    );
}

async fn replica(env: &Settings, mock: &MockServer) -> App {
    let mut app = Application::new(defaults(), env).await.unwrap();
    Arc::get_mut(&mut app)
        .unwrap()
        .zenodo
        .as_mut()
        .unwrap()
        .mock_endpoint(&mock.url);
    app
}

#[tokio::test]
async fn zenodo_diagnostics_separate_http_failures_without_sensitive_fields() {
    summer::log::install_bootstrap_logger();
    let mut env = settings();
    let browser = Browser::new(&env).unwrap().unwrap();
    let (mock, provider) = start_mock().await;
    for (client, status, outcome) in [
        ("forbidden", 403, "forbidden"),
        ("limited", 429, "rate_limited"),
        ("unavailable", 503, "upstream_5xx"),
        ("interrupted", 200, "http_success"),
        ("ok", 200, "http_success"),
    ] {
        configured(&mut env, client);
        let mut oauth = OAuth::configured(&env, Some(&browser)).unwrap().unwrap();
        oauth.mock_endpoint(&mock.url);
        let (grant, logs) = crate::logging::tests::capture(exchange(&oauth, None)).await;
        assert_eq!(grant.is_some(), client == "ok");
        let events: Vec<_> = logs
            .iter()
            .map(|v| &v["fields"])
            .filter(|f| f["event"] == "zenodo_http")
            .collect();
        assert_eq!(events.len(), 1, "{client}");
        let event = events[0];
        assert_eq!(event["stage"], "oauth");
        assert_eq!(event["status"], status);
        assert_eq!(event["outcome"], outcome);
        assert!(event["duration_ms"].is_number());
        assert_eq!(event.as_object().unwrap().len(), 5);
        assert_eq!(
            logs.iter()
                .any(|v| v["fields"]["event"] == "zenodo_oauth_invalid_response"),
            client == "interrupted"
        );
        for private in [
            "private upstream details",
            "synthetic-confidential",
            "mock-grant-",
            "/oauth/token",
        ] {
            assert!(!json!(logs).to_string().contains(private));
        }
    }
    assert_eq!(provider.requests.load(Ordering::SeqCst), 5);
    let stalled = MockServer::start(Router::new().route(
        "/oauth/token",
        post(|| async { std::future::pending::<StatusCode>().await }),
    ))
    .await;
    let mut oauth = OAuth::configured(&env, Some(&browser)).unwrap().unwrap();
    oauth.mock_endpoint(&stalled.url);
    oauth.http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(100))
        .build()
        .unwrap();
    let (grant, logs) = crate::logging::tests::capture(exchange(&oauth, None)).await;
    assert!(grant.is_none());
    let event = logs
        .iter()
        .map(|v| &v["fields"])
        .find(|v| v["event"] == "zenodo_http")
        .unwrap();
    assert_eq!(event["outcome"], "timeout");
    assert!(event.get("status").is_none());
}

#[tokio::test]
async fn zenodo_grant_requires_platform_configuration_and_exact_response() {
    let mut env = settings();
    let browser = Browser::new(&env).unwrap().unwrap();
    assert!(OAuth::configured(&env, Some(&browser)).unwrap().is_none());
    env.insert("ZENODO_CLIENT_ID".into(), "ok".into());
    assert!(OAuth::configured(&env, Some(&browser)).unwrap().is_none());
    configured(&mut env, "ok");
    assert!(OAuth::configured(&env, None).unwrap().is_none());
    let (mock, provider) = start_mock().await;
    for client in [
        "ok",
        "number",
        "expired",
        "overflow",
        "missing",
        "extra",
        "duplicate",
        "wrong",
        "noncanonical",
        "malformed",
        "error",
        "other",
        "denied",
        "forbidden",
        "unavailable",
        "interrupted",
        "oversize",
    ] {
        configured(&mut env, client);
        let mut oauth = OAuth::configured(&env, Some(&browser)).unwrap().unwrap();
        assert!(oauth.endpoint.is_none());
        oauth.mock_endpoint(&mock.url);
        let before = provider.requests.load(Ordering::SeqCst);
        assert_eq!(
            exchange(&oauth, Some("42")).await.is_some(),
            matches!(client, "ok" | "number"),
            "{client}"
        );
        assert_eq!(provider.requests.load(Ordering::SeqCst), before + 1);
        let discovered = exchange(&oauth, None).await.map(|reply| match reply {
            Exchange::Granted(id, ..) => id,
            Exchange::InvalidClient => panic!("unexpected OAuth error"),
        });
        assert_eq!(
            discovered.as_deref(),
            match client {
                "ok" | "number" => Some("42"),
                "wrong" => Some("43"),
                _ => None,
            }
        );
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn zenodo_grant_is_shared_renewed_once_and_invalidated_across_replicas() {
    let (mut env, _) = mongo_fixture().await;
    configured(&mut env, "number");
    let (mock, provider) = start_mock().await;
    let a = replica(&env, &mock).await;
    let b = replica(&env, &mock).await;
    for bad in ["", "0", "+42", "042", "18446744073709551616"] {
        assert!(access(&a, bad).await.is_none());
    }
    assert!(!current(&a, "42", "none").await);
    assert_eq!(provider.requests.load(Ordering::SeqCst), 0);
    let start = Instant::now();
    let (left, right) = tokio::join!(access(&a, "42"), access(&b, "42"));
    let first = left.or(right).unwrap();
    let initial = start.elapsed();
    assert!(first == "mock-grant-1");
    assert!(current(&b, "42", &first).await);
    assert_eq!(owner(&b, None).await.as_deref(), Some("42"));
    let started = Instant::now();
    assert!(access(&b, "42").await.as_deref() == Some(first.as_str()));
    let hit = started.elapsed();
    assert!(access(&a, "43").await.is_none());
    assert!(!current(&a, "43", &first).await);
    assert!(!current(&a, "42", "wrong").await);
    let mut other = env.clone();
    other.insert("PUBLIC_BASE_URL".into(), "https://other.example".into());
    let foreign = replica(&other, &mock).await;
    assert!(access(&foreign, "42").await.is_none());
    assert!(!current(&foreign, "42", &first).await);
    let key = a.zenodo.as_ref().unwrap().cache_key();
    let grants = a.store.durable_collection(GRANTS);
    let row = grants.find_one(doc! {"_id":&key}).await.unwrap().unwrap();
    assert_eq!(row.get_str("phase").unwrap(), "ready");
    assert!(!row.to_string().contains(&first));
    assert!(!row.to_string().contains("synthetic-confidential"));
    let context = purpose(&key, "42", row.get_str("generation").unwrap()).unwrap();
    let vault = a.browser.as_ref().unwrap();
    let expired = vault.seal(&context, &first, 1);
    grants
        .update_one(doc! {"_id":&key}, doc! {"$set":{"grant":expired}})
        .await
        .unwrap();
    assert!(!current(&a, "42", &first).await);
    assert!(access(&b, "42").await.is_none());
    assert_eq!(provider.requests.load(Ordering::SeqCst), 1);
    let due = vault.seal(&format!("{context}/renew"), 1u64, u64::MAX);
    grants
        .update_one(doc! {"_id":&key}, doc! {"$set":{"renew":due}})
        .await
        .unwrap();
    let started = Instant::now();
    let (left, right) = tokio::join!(access(&a, "42"), access(&b, "42"));
    let second = left.or(right).unwrap();
    let renewal = started.elapsed();
    assert!(second == "mock-grant-2");
    invalidate(&b, &first, 403).await;
    assert!(current(&a, "42", &second).await);
    assert!(!current(&a, "42", &first).await);
    invalidate(&a, &second, 403).await;
    assert!(!current(&b, "42", &second).await);
    assert!(access(&b, "42").await.is_none());
    let row = grants.find_one(doc! {"_id":&key}).await.unwrap().unwrap();
    assert!(owner(&b, None).await.is_none());
    assert_eq!(row.get_str("phase").unwrap(), "paused");
    assert!(!row.contains_key("grant") && !row.contains_key("renew"));
    assert_eq!(provider.requests.load(Ordering::SeqCst), 2);
    println!(
        "mock_grant first_us={} cached_us={} renewal_us={} exchanges=2",
        initial.as_micros(),
        hit.as_micros(),
        renewal.as_micros()
    );
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn zenodo_owner_discovery_is_pinned_across_replicas() {
    let (mut env, db) = mongo_fixture().await;
    configured(&mut env, "ok");
    let (mock, provider) = start_mock().await;
    let a = replica(&env, &mock).await;
    let b = replica(&env, &mock).await;
    let (x, y) = tokio::join!(owner(&a, None), owner(&b, None));
    assert_eq!(x.or(y).as_deref(), Some("42"));
    assert_eq!(owner(&b, None).await.as_deref(), Some("42"));
    assert!(access(&a, "43").await.is_none());
    assert!(access(&b, "42").await.is_some());
    assert_eq!(provider.requests.load(Ordering::SeqCst), 1);
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn zenodo_grant_unknown_exchange_or_identity_conflict_cannot_be_replayed() {
    let (mut env, _) = mongo_fixture().await;
    let (mock, provider) = start_mock().await;
    for client in ["wrong", "unavailable", "interrupted", "denied", "forbidden"] {
        configured(&mut env, client);
        let a = replica(&env, &mock).await;
        let before = provider.requests.load(Ordering::SeqCst);
        assert!(access(&a, "42").await.is_none());
        let b = replica(&env, &mock).await;
        assert!(owner(&b, Some(&doc! {"state":"failed"})).await.is_none());
        assert!(!current(&b, "42", "none").await);
        assert!(access(&b, "42").await.is_none());
        assert!(access(&b, "43").await.is_none());
        assert_eq!(provider.requests.load(Ordering::SeqCst), before + 1);
        let row = b
            .store
            .durable_collection(GRANTS)
            .find_one(doc! {"_id":b.zenodo.as_ref().unwrap().cache_key()})
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.get_str("phase").unwrap(), "pending");
        assert!(!row.contains_key("grant"));
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn signed_redelivery_does_not_reopen_a_current_unconfirmed_exchange() {
    let (mut env, db) = mongo_fixture().await;
    let (mock, provider) = start_mock().await;
    for client in [
        "interrupted",
        "unavailable",
        "invalid_scope",
        "server_error",
    ] {
        configured(&mut env, client);
        let app = replica(&env, &mock).await;
        let before = provider.requests.load(Ordering::SeqCst);
        assert!(owner(&app, None).await.is_none());
        assert!(owner(&app, Some(&doc! {"state":"failed"})).await.is_none());
        assert_eq!(provider.requests.load(Ordering::SeqCst), before + 1);
    }
    db.drop().await.unwrap();
}

#[tokio::test]
async fn deployment_origin_alone_selects_the_service_and_isolates_grants() {
    let mut env = settings();
    configured(&mut env, "same");
    let browser = Browser::new(&env).unwrap().unwrap();
    let configure = |env: &Settings| OAuth::configured(env, Some(&browser));
    let a = configure(&env).unwrap().unwrap();
    env.insert(
        "ZENODO_BASE_URL".into(),
        "https://sandbox.zenodo.org/".into(),
    );
    let b = configure(&env).unwrap().unwrap();
    assert_eq!(b.origin, "https://sandbox.zenodo.org");
    assert_ne!(a.cache_key(), b.cache_key());
    env.remove("ZENODO_BASE_URL");
    assert!(configure(&env).unwrap().is_none());
    for bad in [
        "http://zenodo.org",
        "https://other@zenodo.org",
        "https://x.test/a",
        "https://x.test?x",
        "https://x.test/#x",
    ] {
        env.insert("ZENODO_BASE_URL".into(), bad.into());
        assert!(configure(&env).is_err());
    }
}
