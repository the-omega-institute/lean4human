use crate::auth::tests::{browser, defaults, mongo_fixture, settings};
use crate::test_http::{call, expect};
use crate::{auth, App, Application};
use axum::http::{HeaderMap, Method};
use serde_json::{json, Value};

const PATH: &str = "/api/v1/account/research-consent";
const SUBJECT: &str = "x-chrono-expected-subject";
const PREVIOUS_VERSION: &str = "2026-12-30.1";
// SHA-256 of api/src/research-agreement.json on the main site's dev commit 762e2dc0.
const PREVIOUS_DIGEST: &str = "dZ2Tv9LkasLww4Q86siRSKMyEoR_cAyjB5XtDKWaY48";

fn account(app: &App, subject: &str) -> HeaderMap {
    let mut headers = browser(app, subject, None);
    headers.insert(SUBJECT, subject.parse().unwrap());
    headers
}

fn input(revision: i64, scopes: Value) -> Value {
    let terms = include_str!("../src/research-agreement.json");
    let agreement: Value = serde_json::from_str(terms).unwrap();
    json!({"revision":revision,"scopes":scopes,"termsVersion":agreement["version"],"termsDigest":auth::sha256(terms)})
}

#[tokio::test]
async fn browser_only_and_no_cross_site_or_cross_account_consent() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let good = input(0, json!(["research"]));
    let mut h = account(&app, "alice");
    expect(
        &app,
        Method::PUT,
        PATH,
        &HeaderMap::new(),
        good.clone(),
        401,
    )
    .await;
    for missing in ["origin", SUBJECT] {
        let mut wrong = h.clone();
        wrong.remove(missing);
        expect(
            &app,
            Method::PUT,
            PATH,
            &wrong,
            good.clone(),
            if missing == SUBJECT { 409 } else { 403 },
        )
        .await;
    }
    for method in [Method::GET, Method::PUT] {
        let mut wrong = h.clone();
        wrong.insert(SUBJECT, "mallory".parse().unwrap());
        expect(&app, method.clone(), PATH, &wrong, good.clone(), 409).await;
        let mut foreign = h.clone();
        foreign.insert("origin", "https://foreign.test".parse().unwrap());
        expect(&app, method, PATH, &foreign, good.clone(), 403).await;
    }
    h.insert(auth::IDENTITY_HEADER, "token".parse().unwrap());
    expect(&app, Method::PUT, PATH, &h, good, 401).await;
    let proxy = expect(
        &app,
        Method::GET,
        "/api/nyxid/openapi.json",
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(
        proxy["paths"][PATH]["get"]["operationId"],
        "readResearchConsent"
    );
    assert!(proxy["paths"][PATH].get("put").is_none());
}

#[tokio::test]
async fn no_implied_extra_scopes_or_stale_terms() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let h = account(&app, "alice");
    for (key, value, code) in [
        ("revision", json!(-1), 400),
        ("scopes", json!(["inventory"]), 400),
        ("scopes", json!(["research", "research"]), 400),
        ("scopes", json!(["research", "joint"]), 400),
        ("scopes", json!(["research", "zenodo"]), 400),
        ("scopes", json!(["research", "other"]), 422),
        ("termsVersion", json!("draft"), 409),
        ("termsVersion", json!(PREVIOUS_VERSION), 409),
        ("termsDigest", json!(PREVIOUS_DIGEST), 409),
        ("termsDigest", json!("other"), 409),
        ("account", json!("mallory"), 422),
    ] {
        let mut bad = input(0, json!(["research"]));
        bad[key] = value;
        expect(&app, Method::PUT, PATH, &h, bad, code).await;
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn previous_agreement_is_history_only_until_a_new_decision() {
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env).await.unwrap();
    let h = account(&app, "alice");
    let key = auth::account_key("https://issuer.test", "alice");
    let scopes = json!([
        "research",
        "proof",
        "inventory",
        "paper",
        "joint",
        "identity",
        "transfer",
        "github",
        "zenodo"
    ]);
    let old = json!({
        "revision": 1, "termsVersion": PREVIOUS_VERSION, "termsDigest": PREVIOUS_DIGEST,
        "scopes": scopes, "changedAt": 1798464000000_i64
    });
    app.store
        .durable_collection(super::COLLECTION)
        .insert_one(mongodb::bson::doc! {
            "_id": super::key(&app, &key).unwrap(),
            "revision": 1_i64,
            "history": [mongodb::bson::serialize_to_document(&old).unwrap()]
        })
        .await
        .unwrap();
    let current = expect(&app, Method::GET, PATH, &h, Value::Null, 200).await;
    assert_eq!(current["termsVersion"], "2026-12-30.2");
    assert_eq!(current["revision"], 1);
    assert_eq!(current["history"], json!([old]));
    assert_eq!(current["scopes"], json!([]));
    assert!(!super::archive_authorized(&app, &key, 1).await.unwrap());
    let mut row = mongodb::bson::Document::new();
    assert!(super::inventory_basis(&app, &key, Some(1), &mut row)
        .await
        .is_err());
    let mut stale = old.clone();
    stale.as_object_mut().unwrap().remove("changedAt");
    expect(&app, Method::PUT, PATH, &h, stale, 409).await;
    assert_eq!(
        expect(&app, Method::GET, PATH, &h, Value::Null, 200).await,
        current
    );
    let choice = input(1, json!(["research"]));
    let saved = expect(&app, Method::PUT, PATH, &h, choice, 200).await;
    assert_eq!(saved["revision"], 2);
    assert_eq!(saved["history"][0], old);
    assert_eq!(saved["scopes"], json!(["research"]));
    assert!(!super::archive_authorized(&app, &key, 2).await.unwrap());
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn two_devices_replay_withdraw_race_and_restart() {
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env).await.unwrap();
    let peer = Application::new(defaults(), &env).await.unwrap();
    let h = account(&app, "alice");
    let key = auth::account_key("https://issuer.test", "alice");
    let mut cross_site = h.clone();
    cross_site.remove("origin");
    cross_site.insert("sec-fetch-site", "cross-site".parse().unwrap());
    expect(&app, Method::GET, PATH, &cross_site, Value::Null, 403).await;
    let (_, headers, empty) = call(&app, Method::GET, PATH, h.clone(), Value::Null).await;
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(empty["revision"], 0);
    assert_eq!(empty["scopes"], json!([]));
    let grant = input(0, json!(["research", "inventory"]));
    let first = expect(&app, Method::PUT, PATH, &h, grant.clone(), 200).await;
    assert_eq!(first["revision"], 1);
    assert_eq!(
        expect(&peer, Method::PUT, PATH, &h, grant.clone(), 200).await,
        first
    );
    assert_eq!(
        expect(&peer, Method::GET, PATH, &h, Value::Null, 200).await,
        first
    );
    assert_eq!(
        expect(
            &peer,
            Method::GET,
            PATH,
            &account(&peer, "bob"),
            Value::Null,
            200
        )
        .await,
        empty
    );
    assert!(!super::archive_authorized(&peer, &key, 1).await.unwrap());
    for _ in 0..2 {
        let mut row = mongodb::bson::Document::new();
        super::inventory_basis(&peer, &key, Some(1), &mut row)
            .await
            .unwrap();
        assert_eq!(row.get_i64("researchConsentRevision").unwrap(), 1);
    }
    let withdraw = input(1, json!([]));
    let (a, b) = tokio::join!(
        expect(&app, Method::PUT, PATH, &h, withdraw.clone(), 200),
        expect(&peer, Method::PUT, PATH, &h, withdraw.clone(), 200)
    );
    assert_eq!(a, b);
    assert_eq!(a["history"].as_array().unwrap().len(), 2);
    assert_eq!(a["scopes"], json!([]));
    assert_eq!(super::current_revision(&peer, &key).await.unwrap(), 2);
    expect(&peer, Method::PUT, PATH, &h, grant, 409).await;
    let restarted = Application::new(defaults(), &env).await.unwrap();
    assert_eq!(
        expect(&restarted, Method::GET, PATH, &h, Value::Null, 200).await,
        a
    );
    let mut row = mongodb::bson::Document::new();
    assert!(super::inventory_basis(&peer, &key, Some(1), &mut row)
        .await
        .is_err());
    super::inventory_basis(&peer, &key, None, &mut row)
        .await
        .unwrap();
    assert_eq!(row.get_str("licenseBasis").unwrap(), "single");
    let allowed = input(
        2,
        json!(["research", "paper", "joint", "identity", "transfer", "github", "zenodo"]),
    );
    expect(&peer, Method::PUT, PATH, &h, allowed, 200).await;
    assert!(!super::archive_authorized(&peer, &key, 1).await.unwrap());
    assert!(super::archive_authorized(&peer, &key, 3).await.unwrap());
    let row_id = super::key(&app, &key).unwrap();
    let storage = app.store.durable_collection(super::COLLECTION);
    storage
        .update_one(
            mongodb::bson::doc! {"_id":&row_id},
            mongodb::bson::doc! {"$set":{"history.2.termsVersion":"expired"}},
        )
        .await
        .unwrap();
    let expired = expect(&peer, Method::GET, PATH, &h, Value::Null, 200).await;
    assert_eq!(expired["scopes"], json!([]));
    assert_eq!(expired["history"][2]["termsVersion"], "expired");
    assert!(!super::archive_authorized(&peer, &key, 3).await.unwrap());
    assert!(super::archive_admit(&peer, &key, 3, &"a".repeat(64))
        .await
        .is_err());
    storage
        .update_one(
            mongodb::bson::doc! {"_id":&row_id},
            mongodb::bson::doc! {"$set":{"history.2.scopes":["unknown"]}},
        )
        .await
        .unwrap();
    expect(&peer, Method::GET, PATH, &h, Value::Null, 503).await;
    assert!(super::archive_authorized(&peer, &key, 3).await.is_err());
    let mut single = mongodb::bson::Document::new();
    super::inventory_basis(&peer, &key, None, &mut single)
        .await
        .unwrap();
    assert_eq!(single.get_str("licenseBasis").unwrap(), "single");
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn archive_admission_is_serialized_with_withdrawal() {
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env).await.unwrap();
    let peer = Application::new(defaults(), &env).await.unwrap();
    let h = account(&app, "alice");
    let key = auth::account_key("https://issuer.test", "alice");
    let id = super::key(&app, &key).unwrap();
    let scopes = json!(["research", "paper", "joint", "identity", "transfer", "github", "zenodo"]);
    let first = "a".repeat(64);
    let second = "b".repeat(64);
    expect(&app, Method::PUT, PATH, &h, input(0, scopes.clone()), 200).await;
    super::archive_admit(&app, &key, 1, &first).await.unwrap();
    super::archive_admit(&peer, &key, 1, &first).await.unwrap();
    assert!(super::archive_admit(&peer, &key, 1, "invalid")
        .await
        .is_err());
    let bob = auth::account_key("https://issuer.test", "bob");
    assert!(super::archive_admit(&peer, &bob, 1, &second).await.is_err());
    // Replica 1 read an active authorization. Replica 2 withdraws before dispatch.
    assert!(super::archive_authorized(&app, &key, 1).await.unwrap());
    let withdrawn = expect(&peer, Method::PUT, PATH, &h, input(1, json!([])), 200).await;
    assert_eq!(withdrawn["revision"], 2);
    assert!(withdrawn.get("lastArchiveAdmission").is_none());
    assert!(super::record_admission(&app, &id, 1, Some(&second))
        .await
        .is_err());
    assert!(super::archive_admit(&app, &key, 2, &second).await.is_err());
    let storage = app.store.durable_collection(super::COLLECTION);
    let row = storage
        .find_one(mongodb::bson::doc! {"_id":&id})
        .await
        .unwrap()
        .unwrap();
    let marker = row.get_document("lastArchiveAdmission").unwrap();
    assert_eq!(marker.get_str("edition").unwrap(), first);
    assert_eq!(marker.get_i64("revision").unwrap(), 1);
    assert!(marker.get_datetime("at").is_ok());
    expect(&peer, Method::PUT, PATH, &h, input(2, scopes), 200).await;
    let restarted = Application::new(defaults(), &env).await.unwrap();
    assert!(super::archive_admit(&restarted, &key, 1, &second)
        .await
        .is_err());
    super::archive_admit(&restarted, &key, 3, &second)
        .await
        .unwrap();
    expect(
        &peer,
        Method::PUT,
        PATH,
        &h,
        input(3, json!(["research"])),
        200,
    )
    .await;
    for revision in [3, 4] {
        assert!(super::archive_admit(&restarted, &key, revision, &first)
            .await
            .is_err());
    }
    db.drop().await.unwrap();
}
