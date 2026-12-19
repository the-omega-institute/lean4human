use super::*;
use crate::auth::tests::{browser, defaults, mongo_fixture, settings, MockServer};
use crate::test_http::{call, expect};
use axum::{
    body::Body,
    http::{Method, Request},
};
use mongodb::bson::Document;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;

const STATUS: &str = "/api/v1/account/orcid";
const START: &str = "/api/auth/orcid/start?locale=zh";
const ID: &str = "0000-0002-1825-0097";
const REDIRECT: &str = "https://portal.example/api/auth/orcid/callback";

async fn submit(app: &App, headers: &HeaderMap, body: &str) -> Response {
    let mut req = Request::post(START)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from(body.to_owned()))
        .unwrap();
    req.headers_mut().extend(headers.clone());
    router(app.clone())
        .await
        .unwrap()
        .oneshot(req)
        .await
        .unwrap()
}

#[tokio::test]
async fn browser_only_and_expected_subject() {
    let mut env = settings();
    env.insert("ORCID_CLIENT_ID".into(), "client-only".into());
    let app = Application::new(defaults(), &env).await.unwrap();
    let mut h = browser(&app, "a+b", None);
    let form = "subject=a%2Bb";
    for name in [
        "authorization",
        auth::IDENTITY_HEADER,
        auth::DELEGATION_HEADER,
    ] {
        let mut proxy = h.clone();
        proxy.insert(name, "token".parse().unwrap());
        expect(&app, Method::GET, STATUS, &proxy, Value::Null, 401).await;
        assert_eq!(submit(&app, &proxy, form).await.status(), 401);
    }
    let empty = HeaderMap::new();
    expect(&app, Method::GET, STATUS, &empty, Value::Null, 401).await;
    assert_eq!(submit(&app, &empty, form).await.status(), 401);
    expect(&app, Method::HEAD, CALLBACK, &empty, Value::Null, 405).await;
    h.insert("x-chrono-expected-subject", "a+b".parse().unwrap());
    expect(&app, Method::GET, STATUS, &h, Value::Null, 409).await;
    h.insert("x-chrono-expected-subject", "a%2Bb".parse().unwrap());
    assert_eq!(submit(&app, &h, "subject=stale").await.status(), 409);
    let disabled = submit(&app, &h, form).await;
    assert_eq!(
        disabled.headers()["location"],
        "/zh/account?orcid=unavailable"
    );
    h.remove("origin");
    assert_eq!(submit(&app, &h, form).await.status(), 403);
    h.insert("origin", "https://foreign.test".parse().unwrap());
    assert_eq!(submit(&app, &h, form).await.status(), 403);

    let spec = expect(
        &app,
        Method::GET,
        "/api/openapi.json",
        &empty,
        Value::Null,
        200,
    )
    .await;
    let proxy = expect(
        &app,
        Method::GET,
        "/api/nyxid/openapi.json",
        &empty,
        Value::Null,
        200,
    )
    .await;
    for (path, method) in [
        (STATUS, "get"),
        ("/api/auth/orcid/start", "post"),
        (CALLBACK, "get"),
    ] {
        assert_eq!(
            spec["paths"][path][method]["security"],
            json!([{"BrowserSession":[]}])
        );
        assert!(proxy["paths"].get(path).is_none());
    }
}

async fn fixture() -> (Settings, MockServer, Arc<AtomicUsize>) {
    let (mut env, _) = mongo_fixture().await;
    env.insert("ORCID_CLIENT_ID".into(), "APP-TEST".into());
    env.insert("ORCID_CLIENT_SECRET".into(), "server-secret".into());
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = MockServer::start(
        Router::new()
            .route("/oauth/token", post(token))
            .with_state(calls.clone()),
    )
    .await;
    (env, provider, calls)
}

async fn token(
    State(calls): State<Arc<AtomicUsize>>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    calls.fetch_add(1, Ordering::SeqCst);
    assert_eq!(headers["accept"], "application/json");
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(form["client_id"], "APP-TEST");
    assert_eq!(form["client_secret"], "server-secret");
    assert_eq!(form["redirect_uri"], REDIRECT);
    assert_eq!(form.len(), 5);
    let mut reply = json!({
        "token_type":"bearer", "access_token":"private-access", "refresh_token":"private-refresh",
        "expires_in":3600, "scope":"/authenticate", "orcid":ID
    });
    match form["code"].as_str() {
        "good" => (),
        "upstream" => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        "invalid" => return (StatusCode::BAD_REQUEST, Json(reply)).into_response(),
        "malformed" => return "not json".into_response(),
        "badid" => reply["orcid"] = json!("0000-0002-1825-0098"),
        "error" => reply["error"] = json!("invalid_grant"),
        "scope" => reply["scope"] = json!("/activities/update"),
        "empty" => reply["access_token"] = json!(""),
        "expired" => reply["expires_in"] = json!(0),
        "wrongtype" => reply["token_type"] = json!("basic"),
        "oversize" => reply["name"] = json!("a".repeat(70_000)),
        _ => panic!("unexpected authorization code"),
    }
    Json(reply).into_response()
}

async fn replica(env: &Settings, mock: &MockServer) -> App {
    let mut app = Application::new(defaults(), env).await.unwrap();
    let oauth = Arc::get_mut(&mut app)
        .unwrap()
        .orcid
        .oauth
        .as_mut()
        .unwrap();
    assert_eq!(oauth.token.as_str(), "https://orcid.org/oauth/token");
    oauth.token = mock.url.join("/oauth/token").unwrap();
    app
}

async fn begin(app: &App, h: &HeaderMap) -> String {
    let response = submit(app, h, "subject=ada").await;
    assert_eq!(response.status(), 303);
    let url = Url::parse(response.headers()["location"].to_str().unwrap()).unwrap();
    assert_eq!(url.origin().ascii_serialization(), "https://orcid.org");
    assert_eq!(url.path(), "/oauth/authorize");
    let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(q["client_id"], "APP-TEST");
    assert_eq!(q["redirect_uri"], REDIRECT);
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["scope"], "/authenticate");
    assert!(auth::valid_state(&q["state"]));
    assert_eq!(q.len(), 5);
    q["state"].clone()
}

async fn finish(app: &App, h: &HeaderMap, state: &str, query: &str) -> String {
    let path = format!("{CALLBACK}?state={state}&{query}");
    let (status, headers, _) = call(app, Method::GET, &path, h.clone(), Value::Null).await;
    assert_eq!(status, 302);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(headers["referrer-policy"], "no-referrer");
    headers["location"].to_str().unwrap().to_owned()
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn one_exchange_across_replicas_and_recoverable_status() {
    let (mut env, mock, calls) = fixture().await;
    let a = replica(&env, &mock).await;
    let b = replica(&env, &mock).await;
    let ada = browser(&a, "ada", Some("grant".into()));
    let other = browser(&a, "other", Some("grant".into()));
    let relogin = browser(&a, "ada", Some("different".into()));
    let state = begin(&a, &ada).await;
    let mut foreign = ada.clone();
    foreign.insert("origin", "https://foreign.test".parse().unwrap());
    for wrong in [&foreign, &other, &relogin, &HeaderMap::new()] {
        assert_eq!(
            finish(&b, wrong, &state, "code=good").await,
            "/en/account?orcid=failed"
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let mut resumed = browser(&b, "ada", Some("grant".into()));
    resumed.remove("origin");
    let (one, two) = tokio::join!(
        finish(&a, &ada, &state, "code=good"),
        finish(&b, &resumed, &state, "code=good")
    );
    let mut results = [one.as_str(), two.as_str()];
    results.sort();
    assert_eq!(
        results,
        ["/en/account?orcid=failed", "/zh/account?orcid=linked"]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let (status, headers, data) = call(&b, Method::GET, STATUS, ada.clone(), Value::Null).await;
    assert_eq!(status, 200);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(data, json!({"enabled":true,"orcid":ID,"reward":100}));
    assert_eq!(
        expect(&a, Method::GET, STATUS, &other, Value::Null, 200).await,
        json!({"enabled":true,"orcid":null,"reward":100})
    );
    let response = submit(&a, &other, "subject=other").await;
    let url = Url::parse(response.headers()["location"].to_str().unwrap()).unwrap();
    let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(
        finish(&a, &other, &q["state"], "code=good").await,
        "/zh/account?orcid=conflict"
    );
    env.remove("ORCID_CLIENT_SECRET");
    let disabled = Application::new(defaults(), &env).await.unwrap();
    assert_eq!(
        expect(&disabled, Method::GET, STATUS, &relogin, Value::Null, 200).await,
        json!({"enabled":false,"orcid":ID,"reward":100})
    );
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn invalid_callbacks_do_not_bind_or_replay() {
    let (env, mock, calls) = fixture().await;
    let a = replica(&env, &mock).await;
    let ada = browser(&a, "ada", None);
    let state = begin(&a, &ada).await;
    let flows = a.store.db.collection::<Document>("orcidOAuthStates");
    let filter = doc! {"_id":auth::sha256(&state)};
    let row = flows.find_one(filter.clone()).await.unwrap().unwrap();
    assert_eq!(
        row.get_str("account").unwrap(),
        auth::account_key("https://issuer.test", "ada")
    );
    assert!(!row.to_string().contains(&state));
    flows
        .update_one(filter, doc! {"$set":{"expiresAt": DateTime::now()}})
        .await
        .unwrap();
    assert_eq!(
        finish(&a, &ada, &state, "code=good").await,
        "/en/account?orcid=failed"
    );
    for (query, expected) in [
        ("error=access_denied", "cancelled"),
        ("error=other", "failed"),
        ("error=access_denied&code=good", "failed"),
        ("orcid=0000-0002-1825-0097", "failed"),
        ("code=", "failed"),
    ] {
        let state = begin(&a, &ada).await;
        assert_eq!(
            finish(&a, &ada, &state, query).await,
            format!("/zh/account?orcid={expected}")
        );
        assert_eq!(
            finish(&a, &ada, &state, "code=good").await,
            "/en/account?orcid=failed"
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    for code in [
        "invalid",
        "upstream",
        "malformed",
        "badid",
        "error",
        "scope",
        "empty",
        "expired",
        "wrongtype",
        "oversize",
    ] {
        let state = begin(&a, &ada).await;
        let expected = if code == "upstream" {
            "unavailable"
        } else {
            "failed"
        };
        assert_eq!(
            finish(&a, &ada, &state, &format!("code={code}")).await,
            format!("/zh/account?orcid={expected}")
        );
        assert_eq!(
            finish(&a, &ada, &state, "code=good").await,
            "/en/account?orcid=failed"
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 10);
    assert_eq!(
        expect(&a, Method::GET, STATUS, &ada, Value::Null, 200).await,
        json!({"enabled":true,"orcid":null,"reward":100})
    );
}
