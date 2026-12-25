use crate::auth::tests::{browser, defaults, settings};
use crate::test_http::expect;
use crate::*;
use axum::http::Method;

const CALLBACK_URL: &str = "/api/auth/zenodo/callback";

#[tokio::test]
async fn zenodo_browser_only_callback_rejects_head_before_consumption() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let h = browser(&app, "ada", None);
    expect(&app, Method::HEAD, CALLBACK_URL, &h, Value::Null, 405).await;
    let spec = expect(&app, Method::GET, "/api/openapi.json", &h, Value::Null, 200).await;
    let proxy = expect(
        &app,
        Method::GET,
        "/api/nyxid/openapi.json",
        &h,
        Value::Null,
        200,
    )
    .await;
    for (path, method) in [("/api/auth/zenodo/start", "post"), (CALLBACK_URL, "get")] {
        assert_eq!(
            spec["paths"][path][method]["security"],
            json!([{"BrowserSession":[]}])
        );
        assert!(proxy["paths"].get(path).is_none());
    }
}

use crate::auth::tests::{mongo_fixture, MockServer};
use crate::test_http::call;
use crate::zenodo::{BATCHES, SCOPE};
use axum::{body::Body, http::Request, Form};
use mongodb::bson::{doc, DateTime};
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;
use url::Url;

async fn setup() -> (Settings, MockServer, Arc<AtomicUsize>) {
    let (mut env, _) = mongo_fixture().await;
    env.insert("ZENODO_CLIENT_ID".into(), "fixture-client".into());
    env.insert("ZENODO_CLIENT_SECRET".into(), "fixture-private".into());
    let count = Arc::new(AtomicUsize::new(0));
    let mock = MockServer::start(
        Router::new()
            .route("/oauth/token", post(mock_token))
            .with_state(count.clone()),
    )
    .await;
    (env, mock, count)
}

async fn mock_token(
    State(count): State<Arc<AtomicUsize>>,
    Form(fields): Form<HashMap<String, String>>,
) -> Response {
    count.fetch_add(1, Ordering::SeqCst);
    assert_eq!(fields.len(), 5);
    assert_eq!(fields["client_id"], "fixture-client");
    assert_eq!(fields["client_secret"], "fixture-private");
    assert_eq!(fields["grant_type"], "authorization_code");
    assert_eq!(
        fields["redirect_uri"],
        "https://portal.example/api/auth/zenodo/callback"
    );
    let mut token = json!({"user":{"id":"42"},"token_type":"Bearer","access_token":"mock-access","expires_in":900,"scope":SCOPE});
    match fields["code"].as_str() {
        "good" => (),
        "number" => {
            token["user"]["id"] = json!(42);
            token["scope"] = json!("deposit:actions deposit:write");
        }
        "expired" => token["expires_in"] = json!(0),
        "extra" => token["scope"] = json!("deposit:actions deposit:write other"),
        "missing" => token["scope"] = json!("deposit:write"),
        "wrong" => token["user"]["id"] = json!(43),
        "malformed" => token["user"]["id"] = json!("042"),
        "unavailable" => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        _ => panic!("unexpected token exchange"),
    }
    Json(token).into_response()
}
async fn replica(env: &Settings, mock: &MockServer) -> App {
    let mut app = Application::new(defaults(), env).await.unwrap();
    let provider = Arc::get_mut(&mut app).unwrap().zenodo.as_mut().unwrap();
    assert_eq!(provider.token.as_str(), "https://zenodo.org/oauth/token");
    provider.token = mock.url.join("/oauth/token").unwrap();
    app
}

async fn submit(app: &App, h: &HeaderMap, batch: &str) -> Response {
    let mut req = Request::post("/api/auth/zenodo/start?locale=zh")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(format!("subject=ada&batch={batch}")))
        .unwrap();
    req.headers_mut().extend(h.clone());
    router(app.clone())
        .await
        .unwrap()
        .oneshot(req)
        .await
        .unwrap()
}

async fn seed(app: &App, editions: &[String]) -> String {
    let owner = auth::account_key("https://issuer.test", "ada");
    let origin = "https://portal.example";
    let batch = auth::sha256(&json!([owner, origin, "42", editions]).to_string());
    app.store.durable_collection(BATCHES).insert_one(doc!{
        "_id":&batch,"account":owner,"origin":origin,"uploader":"42","editions":editions.to_vec(),"phase":"submitted"
    }).await.unwrap();
    batch
}

async fn start(app: &App, h: &HeaderMap, batch: &str) -> String {
    let r = submit(app, h, batch).await;
    assert_eq!(r.status(), 303);
    let url = Url::parse(r.headers()["location"].to_str().unwrap()).unwrap();
    assert_eq!(url.origin().ascii_serialization(), "https://zenodo.org");
    assert_eq!(url.path(), "/oauth/authorize");
    let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(q.len(), 5);
    assert_eq!(q["scope"], SCOPE);
    assert_eq!(q["response_type"], "code");
    assert_eq!(
        q["redirect_uri"],
        "https://portal.example/api/auth/zenodo/callback"
    );
    assert_eq!(q["client_id"], "fixture-client");
    assert!(!q["state"].contains(batch));
    assert_eq!(
        app.browser
            .as_ref()
            .unwrap()
            .open::<String>("zenodo-state", &q["state"])
            .as_deref(),
        Some(batch)
    );
    q["state"].clone()
}

async fn callback(app: &App, h: &HeaderMap, state: &str, query: &str) -> String {
    let url = format!("{CALLBACK_URL}?state={state}&{query}");
    let (status, headers, _) = call(app, Method::GET, &url, h.clone(), Value::Null).await;
    assert_eq!(status, 302);
    assert_eq!(headers["referrer-policy"], "no-referrer");
    assert_eq!(headers["cache-control"], "no-store");
    headers["location"].to_str().unwrap().to_owned()
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn zenodo_once_for_one_or_two_editions_across_replicas() {
    let (env, mock, count) = setup().await;
    let a = replica(&env, &mock).await;
    let b = replica(&env, &mock).await;
    let h = browser(&a, "ada", Some("session".into()));
    let mut alternate = h.clone();
    alternate.remove("origin");
    for (i, editions) in [vec!["a".repeat(64)], vec!["b".repeat(64), "c".repeat(64)]]
        .iter()
        .enumerate()
    {
        let id = seed(&a, editions).await;
        let state = start(&a, &h, &id).await;
        assert_eq!(submit(&b, &h, &id).await.status(), 409);
        for wrong in [
            browser(&a, "other", Some("session".into())),
            browser(&a, "ada", Some("other".into())),
        ] {
            assert_eq!(
                callback(&a, &wrong, &state, "code=good").await,
                "/en/account?zenodo=failed"
            );
        }
        let query = if i == 0 { "code=good" } else { "code=number" };
        let (first, second) = tokio::join!(
            callback(&a, &h, &state, query),
            callback(&b, &alternate, &state, query)
        );
        let mut locations = [first.as_str(), second.as_str()];
        locations.sort();
        assert_eq!(
            locations,
            ["/en/account?zenodo=failed", "/zh/account?zenodo=authorized"]
        );
        assert_eq!(count.load(Ordering::SeqCst), i + 1);
        let row = b
            .store
            .durable_collection(BATCHES)
            .find_one(doc! {"_id":&id})
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.get_str("phase").unwrap(), "authorized");
        assert!(!row.contains_key("oauth") && !row.contains_key("claim"));
        assert_eq!(row.get_array("editions").unwrap().len(), editions.len());
        assert!(!row.to_string().contains("mock-access"));
        let purpose = format!("zenodo/{}/{}", auth::sha256("fixture-client"), id);
        let sealed = row.get_str("grant").unwrap();
        let vault = b.browser.as_ref().unwrap();
        assert_eq!(
            vault.open::<String>(&purpose, sealed).as_deref(),
            Some("mock-access")
        );
        assert_eq!(vault.open::<String>("other", sealed), None);
        assert_eq!(submit(&b, &h, &id).await.status(), 409);
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn zenodo_rejects_invalid_submissions_and_grants() {
    let (env, mock, count) = setup().await;
    let app = replica(&env, &mock).await;
    let h = browser(&app, "ada", Some("session".into()));
    for editions in [vec![], vec!["bad".to_owned()], vec!["c".repeat(64); 2]] {
        let id = seed(&app, &editions).await;
        assert_eq!(submit(&app, &h, &id).await.status(), 409);
    }
    for (i, query) in [
        "error=access_denied",
        "code=good&error=access_denied",
        "code=wrong",
        "code=malformed",
        "code=missing",
        "code=extra",
        "code=expired",
        "code=unavailable",
        "expire",
        "change",
    ]
    .iter()
    .enumerate()
    {
        let id = seed(&app, &[format!("{i:064x}")]).await;
        let coll = app.store.durable_collection(BATCHES);
        let state = start(&app, &h, &id).await;
        match *query {
            "expire" => {
                coll.update_one(
                    doc! {"_id":&id},
                    doc! {"$set":{"oauth.expiresAt":DateTime::from_millis(1)}},
                )
                .await
                .unwrap();
            }
            "change" => {
                coll.update_one(doc! {"_id":&id}, doc! {"$push":{"editions":"d".repeat(64)}})
                    .await
                    .unwrap();
            }
            _ => (),
        }
        let query = if i >= 8 { "code=good" } else { query };
        let location = callback(&app, &h, &state, query).await;
        assert!(!location.contains("authorized"));
        let row = coll.find_one(doc! {"_id":&id}).await.unwrap().unwrap();
        assert!(!row.contains_key("grant"));
    }
    assert_eq!(count.load(Ordering::SeqCst), 6);
}

#[tokio::test]
async fn zenodo_rejects_foreign_and_delegated_forms_and_keeps_incomplete_clients_off() {
    let mut env = settings();
    env.insert("ZENODO_CLIENT_ID".into(), "mock-client".into());
    let app = Application::new(defaults(), &env).await.unwrap();
    let mut h = browser(&app, "ada", None);
    let batch = auth::secret();
    let unavailable = submit(&app, &h, &batch).await;
    assert_eq!(
        unavailable.headers()["location"],
        "/zh/account?zenodo=unavailable"
    );
    assert_eq!(
        submit(&app, &browser(&app, "other", None), &batch)
            .await
            .status(),
        409
    );
    for header in [
        "authorization",
        auth::IDENTITY_HEADER,
        auth::DELEGATION_HEADER,
    ] {
        let mut delegated = h.clone();
        delegated.insert(header, "fixture".parse().unwrap());
        assert_eq!(submit(&app, &delegated, &batch).await.status(), 401);
    }
    h.insert("origin", "https://other.example".parse().unwrap());
    assert_eq!(submit(&app, &h, &batch).await.status(), 403);
    h.remove("origin");
    assert_eq!(submit(&app, &h, &batch).await.status(), 403);
}

#[test]
fn zenodo_freezes_the_exact_ordered_batch_for_the_uploader_and_site() {
    let mut job = super::Submission {
        id: String::new(),
        account: "fixture".into(),
        origin: "https://portal.example".into(),
        uploader: "42".into(),
        editions: vec!["d".repeat(64), "e".repeat(64)],
    };
    job.id =
        auth::sha256(&json!([job.account, job.origin, job.uploader, job.editions]).to_string());
    assert!(job.valid());
    job.editions.reverse();
    assert!(!job.valid());
    job.editions.reverse();
    job.uploader = "43".into();
    assert!(!job.valid());
    job.uploader = "42".into();
    job.origin = "https://other.example".into();
    assert!(!job.valid());
}
