use crate::auth::tests::{browser, defaults, mongo_fixture, settings};
use crate::test_http::{call, expect};
use crate::{auth, App, Application};
use axum::http::{HeaderMap, Method};
use serde_json::{json, Value};

const PATH: &str = "/api/v1/account/paper-preferences";
const SUBJECT: &str = "x-chrono-expected-subject";
const ID: &str = "0000-0002-1825-0097";

fn account(app: &App, subject: &str) -> HeaderMap {
    let mut headers = browser(app, subject, None);
    headers.insert(SUBJECT, subject.parse().unwrap());
    headers
}

fn blank() -> Value {
    json!({"revision":0,"mode":"doi","authorName":"","orcidSource":"none","orcid":null})
}

#[tokio::test]
async fn browser_and_subject_are_required_before_writing() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let mut h = browser(&app, "a+b", None);
    for method in [Method::GET, Method::PUT] {
        expect(&app, method.clone(), PATH, &HeaderMap::new(), blank(), 401).await;
        for name in [
            "authorization",
            auth::IDENTITY_HEADER,
            auth::DELEGATION_HEADER,
        ] {
            let mut proxy = h.clone();
            proxy.insert(name, "token".parse().unwrap());
            if method == Method::GET {
                // This fixture has no NyxID verifier. Never fall back to the browser.
                assert_eq!(
                    expect(&app, Method::GET, PATH, &proxy, blank(), 503).await["error"],
                    "identity_not_configured"
                );
            } else {
                expect(&app, Method::PUT, PATH, &proxy, blank(), 401).await;
            }
        }
    }
    assert_eq!(
        expect(&app, Method::PUT, PATH, &h, blank(), 409).await["error"],
        "account_changed"
    );
    h.insert(SUBJECT, "other".parse().unwrap());
    for method in [Method::GET, Method::PUT] {
        assert_eq!(
            expect(&app, method, PATH, &h, blank(), 409).await["error"],
            "account_changed"
        );
    }
    h.insert(SUBJECT, "a%2Bb".parse().unwrap());
    h.remove("origin");
    expect(&app, Method::PUT, PATH, &h, blank(), 403).await;
    h.insert("origin", "https://foreign.test".parse().unwrap());
    expect(&app, Method::PUT, PATH, &h, blank(), 403).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn defaults_and_concurrent_first_writes_are_private() {
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env).await.unwrap();
    let peer = Application::new(defaults(), &env).await.unwrap();
    let h = account(&app, "alice");
    let (status, headers, value) = call(
        &app,
        Method::GET,
        PATH,
        browser(&app, "alice", None),
        Value::Null,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(value, blank());
    assert_eq!(headers["cache-control"], "no-store");
    let mut current = value;
    for revision in 0..2 {
        let mut left = current.clone();
        let mut right = current.clone();
        left["authorName"] = json!(format!("Alice {revision}"));
        right["authorName"] = json!(format!("Alicia {revision}"));
        let (a, b) = tokio::join!(
            call(&app, Method::PUT, PATH, h.clone(), left.clone()),
            call(&peer, Method::PUT, PATH, h.clone(), right.clone())
        );
        let (mut winner, receipt, conflict) = match (a.0.as_u16(), b.0.as_u16()) {
            (200, 409) => (left, a.2, b.2),
            (409, 200) => (right, b.2, a.2),
            codes => panic!("expected one successful CAS and one conflict, got {codes:?}"),
        };
        assert_eq!(conflict["error"], "paper_preferences_revision_conflict");
        assert_eq!(
            expect(&app, Method::PUT, PATH, &h, winner.clone(), 409).await,
            conflict
        );
        winner["revision"] = json!(revision + 1);
        assert_eq!(receipt, winner);
        current = expect(&peer, Method::GET, PATH, &h, Value::Null, 200).await;
        assert_eq!(current, winner);
    }
    assert_eq!(
        expect(
            &app,
            Method::GET,
            PATH,
            &account(&app, "bob"),
            Value::Null,
            200
        )
        .await,
        blank()
    );
    db.drop().await.unwrap();
}

#[tokio::test]
async fn nyxid_exposes_only_the_private_preferences_read() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let spec = expect(
        &app,
        Method::GET,
        "/api/openapi.json",
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    let proxy = expect(
        &app,
        Method::GET,
        "/api/nyxid/openapi.json",
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    let operation = &proxy["paths"][PATH]["get"];
    assert_eq!(operation["operationId"], "getPaperPreferences");
    assert_eq!(operation["security"], json!([{"NyxIDProxy":[]}]));
    assert!(proxy["paths"][PATH].get("put").is_none());
    assert_eq!(
        spec["paths"][PATH]["get"]["security"],
        json!([{"NyxIDProxy":[]},{"BrowserSession":[]}])
    );
    assert_eq!(
        spec["paths"][PATH]["put"]["security"],
        json!([{"BrowserSession":[]}])
    );
    for method in ["get", "put"] {
        let op = &spec["paths"][PATH][method];
        assert_eq!(
            op["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/PaperPreferences"
        );
        assert!(op["responses"]["409"].is_object());
        let subject = op["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "X-Chrono-Expected-Subject")
            .unwrap();
        assert_eq!(subject["required"], method == "put");
    }
    let schema = &spec["components"]["schemas"]["PaperPreferences"];
    assert_eq!(schema["required"].as_array().unwrap().len(), 5);
    assert_eq!(
        schema["properties"]["revision"]["maximum"],
        9007199254740991_i64
    );
    assert_eq!(schema["properties"]["authorName"]["maxLength"], 100);
}

#[tokio::test]
async fn malformed_inputs_are_rejected_before_storage() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let h = account(&app, "alice");
    for (key, value) in [
        ("revision", json!(-1)),
        ("revision", json!(9007199254740991_i64)),
        ("revision", json!(9007199254740992_i64)),
        ("authorName", json!("张".repeat(101))),
        ("authorName", json!("\tAda")),
        ("authorName", json!("Ada\n")),
        ("authorName", json!("A\u{202e}da")),
        ("authorName", json!("A\u{2066}da")),
        ("orcid", json!(ID)),
        ("orcidSource", json!("manual")),
    ] {
        let mut input = blank();
        input[key] = value;
        expect(&app, Method::PUT, PATH, &h, input, 400).await;
    }
    for (key, value) in [
        ("mode", json!("archive")),
        ("orcidSource", json!("verified")),
        ("archiveAuthorization", json!(true)),
        ("revision", json!(0.25)),
        ("authorName", Value::Null),
        ("orcid", json!(42)),
    ] {
        let mut input = blank();
        input[key] = value;
        expect(&app, Method::PUT, PATH, &h, input, 422).await;
    }
    for field in blank().as_object().unwrap().keys() {
        let mut input = blank();
        input.as_object_mut().unwrap().remove(field);
        expect(&app, Method::PUT, PATH, &h, input, 422).await;
    }
    let mut input = blank();
    input["orcidSource"] = json!("linked");
    input["orcid"] = json!(ID);
    expect(&app, Method::PUT, PATH, &h, input.clone(), 400).await;
    input["orcidSource"] = json!("manual");
    for bad in [
        "",
        "0000-0002-1825-0098",
        "0000-000218250097",
        "http://orcid.org/0000-0002-1825-0097",
    ] {
        input["orcid"] = json!(bad);
        expect(&app, Method::PUT, PATH, &h, input.clone(), 400).await;
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn manual_byline_is_reusable_and_does_not_touch_binding_or_credits() {
    use mongodb::bson::{doc, Document};
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env).await.unwrap();
    let rows = db.collection::<Document>("paperPreferences");
    let bindings = db.collection::<Document>("orcidBindings");
    let h = account(&app, "alice");
    let mut linked = blank();
    linked["orcidSource"] = json!("linked");
    assert_eq!(
        expect(&app, Method::PUT, PATH, &h, linked.clone(), 400).await["error"],
        "orcid_not_linked"
    );
    assert_eq!(rows.count_documents(doc! {}).await.unwrap(), 0);
    for (who, raw) in [
        ("alice", ID),
        ("bob", "0000000218250097"),
        ("eve", "https://orcid.org/0000-0002-1825-0097"),
    ] {
        let headers = account(&app, who);
        let mut input = json!({"revision":0,"mode":"paper","authorName": "","orcidSource":"manual","orcid":raw});
        let reply = expect(&app, Method::PUT, PATH, &headers, input.clone(), 200).await;
        input["revision"] = json!(1);
        input["orcid"] = json!(ID);
        assert_eq!(reply, input);
        assert_eq!(
            expect(&app, Method::GET, PATH, &headers, Value::Null, 200).await,
            reply
        );
    }
    assert_eq!(bindings.count_documents(doc! {}).await.unwrap(), 0);
    let mut manual = json!({"revision":1,"mode":"doi","authorName":"  张三  ","orcidSource":"manual","orcid":"0000-0002-1694-233x"});
    let second = account(&app, "bob");
    let updated = expect(&app, Method::PUT, PATH, &second, manual.clone(), 200).await;
    manual["revision"] = json!(2);
    manual["authorName"] = json!("张三");
    manual["orcid"] = json!("0000-0002-1694-233X");
    assert_eq!(updated, manual);
    let mut bad = manual.clone();
    bad["orcid"] = json!("invalid");
    expect(&app, Method::PUT, PATH, &second, bad, 400).await;
    assert_eq!(
        expect(&app, Method::GET, PATH, &second, Value::Null, 200).await,
        manual
    );
    let key = auth::account_key("https://issuer.test", "alice");
    let binding = doc! {"_id":&key, "orcid":"0000-0001-5109-3700","linkedAt":mongodb::bson::DateTime::now(), "reward":17};
    bindings.insert_one(binding.clone()).await.unwrap();
    linked["revision"] = json!(1);
    linked["authorName"] = json!(format!("  {}　", "李".repeat(100)));
    let reply = expect(&app, Method::PUT, PATH, &h, linked.clone(), 200).await;
    linked["authorName"] = json!("李".repeat(100));
    linked["revision"] = json!(2);
    linked["orcid"] = json!("0000-0001-5109-3700");
    assert_eq!(reply, linked);
    let stored = rows.find_one(doc! {"_id":&key}).await.unwrap().unwrap();
    assert_eq!(stored.get("orcid"), Some(&mongodb::bson::Bson::Null));
    let restarted = Application::new(defaults(), &env).await.unwrap();
    assert_eq!(
        expect(&restarted, Method::GET, PATH, &h, Value::Null, 200).await,
        linked
    );
    assert_eq!(
        bindings.find_one(doc! {}).await.unwrap(),
        Some(binding.clone())
    );
    bindings.delete_one(doc! {"_id":&key}).await.unwrap();
    linked["orcid"] = Value::Null;
    assert_eq!(
        expect(&app, Method::GET, PATH, &h, Value::Null, 200).await,
        linked
    );
    expect(&app, Method::PUT, PATH, &h, linked, 400).await;
    let mut clear = blank();
    clear["revision"] = json!(2);
    clear["mode"] = json!("lean");
    clear["authorName"] = json!("  ");
    let cleared = expect(&restarted, Method::PUT, PATH, &h, clear, 200).await;
    assert_eq!(
        cleared,
        json!({"revision":3,"mode":"lean","authorName":"","orcidSource":"none","orcid":null})
    );
    assert_eq!(
        expect(&app, Method::GET, PATH, &h, Value::Null, 200).await,
        cleared
    );
    assert_eq!(bindings.count_documents(doc! {}).await.unwrap(), 0);
    assert_eq!(rows.count_documents(doc! {}).await.unwrap(), 3);
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn an_existing_record_must_never_be_replaced_as_a_first_write() {
    use mongodb::bson::{doc, Document};
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env).await.unwrap();
    let h = account(&app, "alice");
    let rows = db.collection::<Document>("paperPreferences");
    let key = auth::account_key("https://issuer.test", "alice");
    let damaged = doc! {"_id": key, "revision":0_i64, "mode":"lean", "authorName":"A", "orcidSource":"none", "orcid":null};
    rows.insert_one(damaged.clone()).await.unwrap();
    expect(&app, Method::GET, PATH, &h, Value::Null, 503).await;
    expect(&app, Method::PUT, PATH, &h, blank(), 409).await;
    assert_eq!(rows.find_one(doc! {}).await.unwrap(), Some(damaged));
    db.drop().await.unwrap();
}
