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
    let mut reply = json!({"scope":SCOPE,"token_type":"Bearer","user":{"id":"42"},
        "access_token":format!("mock-grant-{seq}"),"expires_in":300});
    match fields["client_id"].as_str() {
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
        "unavailable" => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        "interrupted" => return "{".into_response(),
        "oversize" => reply["unknown"] = json!("x".repeat(65536)),
        _ => panic!("unexpected mock client"),
    }
    Json(reply).into_response()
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
        let discovered = exchange(&oauth, None).await.map(|r| r.0);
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
    assert_eq!(owner(&b).await.as_deref(), Some("42"));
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
    invalidate(&b, &first).await;
    assert!(current(&a, "42", &second).await);
    assert!(!current(&a, "42", &first).await);
    invalidate(&a, &second).await;
    assert!(!current(&b, "42", &second).await);
    assert!(access(&b, "42").await.is_none());
    let row = grants.find_one(doc! {"_id":&key}).await.unwrap().unwrap();
    assert!(owner(&b).await.is_none());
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
    let (x, y) = tokio::join!(owner(&a), owner(&b));
    assert_eq!(x.or(y).as_deref(), Some("42"));
    assert_eq!(owner(&b).await.as_deref(), Some("42"));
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
