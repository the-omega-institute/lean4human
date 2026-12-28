use super::*;
use crate::test_http::{call, expect};
use axum::extract::Path;

const PERSON: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const AUTHOR: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const CONNECTION: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const OTHER: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
const ISSUER: &str = "https://issuer.test";
const ME: &str = "/api/v1/me";
const ACTIVITY: &str = "/api/v1/account/agent-activity";

fn proof(subject: &str) -> (Value, Value) {
    let at = now();
    (
        json!({"iss":ISSUER,"sub":subject,"aud":ORIGIN,"iat":at,"exp":at+60,"jti":ObjectId::new().to_hex(),"nyx_service_id":CONNECTION}),
        json!({"iss":ISSUER,"sub":subject,"aud":ISSUER,"iat":at,"exp":at+300,"jti":ObjectId::new().to_hex(),
            "token_type":"access","delegated":true,"delegation_origin":"service","scope":"account:read","act":{"sub":"personal-portal"}}),
    )
}

fn headers(assertion: &Value, delegation: &Value) -> HeaderMap {
    let mut result = HeaderMap::new();
    result.insert(IDENTITY_HEADER, signed(assertion).parse().unwrap());
    result.insert(DELEGATION_HEADER, signed(delegation).parse().unwrap());
    result
}

fn personal(subject: &str) -> HeaderMap {
    let (identity, delegation) = proof(subject);
    headers(&identity, &delegation)
}

fn personal_key() -> Value {
    json!({"id":CONNECTION,"slug":"personal-portal","is_active":true,"credential_source":{"type":"personal"},
        "source":"custom","has_node_binding":false,"endpoint_url":ORIGIN,"identity_propagation_mode":"jwt","identity_jwt_audience":ORIGIN,
        "inject_delegation_token":true,"delegation_token_scope":"account:read","forward_access_token":false,
        "auth_method":"none","credential_type":"none"})
}

struct MockIdentity {
    key: Arc<Mutex<Value>>,
    profile: Arc<Mutex<Value>>,
    service: MockServer,
    settings: Settings,
}
impl MockIdentity {
    async fn new() -> Self {
        let key = Arc::new(Mutex::new(personal_key()));
        let profile = Arc::new(Mutex::new(
            json!({"id":PERSON,"user_type":"person","is_active":true}),
        ));
        let service = MockServer::start(
            Router::new()
                .route("/jwks", get(jwks))
                .route(
                    "/api/v1/orgs/portal/members/{id}/authorization",
                    get(|Path(id): Path<String>| async move {
                        let role = if id == PERSON { "admin" } else { "member" };
                        Json(json!({"user_id":id,"role":role,"revoked_at":null}))
                    }),
                )
                .route(
                    "/api/v1/keys/{id}",
                    get({
                        let key = key.clone();
                        move |Path(id): Path<String>, headers: HeaderMap| {
                            let value = key.lock().unwrap().clone();
                            async move {
                                assert_eq!(id, CONNECTION);
                                assert!(headers["authorization"]
                                    .to_str()
                                    .unwrap()
                                    .starts_with("Bearer ey"));
                                Json(value)
                            }
                        }
                    }),
                )
                .route(
                    "/api/v1/users/me",
                    get({
                        let profile = profile.clone();
                        move |headers: HeaderMap| {
                            let value = profile.lock().unwrap().clone();
                            async move {
                                assert!(headers["authorization"]
                                    .to_str()
                                    .unwrap()
                                    .starts_with("Bearer ey"));
                                Json(value)
                            }
                        }
                    }),
                ),
        )
        .await;
        let mut settings = mongo_settings();
        for (key, value) in [
            ("NYXID_JWT_ISSUER", ISSUER),
            ("NYXID_SERVICE_ID", "registered"),
            ("NYXID_JWKS_URL", "https://issuer.test/jwks"),
            ("NYXID_JWT_AUDIENCE", "registered-portal"),
            ("NYXID_ORG_ID", "portal"),
        ] {
            settings.insert(key.into(), value.into());
        }
        Self {
            key,
            profile,
            service,
            settings,
        }
    }
    async fn app(&self) -> App {
        let mut app = Application::new(defaults(), &self.settings).await.unwrap();
        let state = Arc::get_mut(&mut app).unwrap();
        let base = &self.service.url;
        state.org_base = base.clone();
        state.identity.test_key_url(base.join("jwks").unwrap());
        assert!(state
            .browser
            .as_ref()
            .unwrap()
            .provider
            .set(Provider {
                issuer: ISSUER.into(),
                authorization_endpoint: base.join("authorize").unwrap(),
                token_endpoint: base.join("token").unwrap(),
                jwks_uri: base.join("jwks").unwrap(),
                introspection_endpoint: None
            })
            .is_ok());
        app
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn paper_preferences_follow_the_signed_person_and_are_read_only() {
    let upstream = MockIdentity::new().await;
    let app = upstream.app().await;
    let path = "/api/v1/account/paper-preferences";
    let mut web = browser(&app, PERSON, None);
    web.insert("x-chrono-expected-subject", PERSON.parse().unwrap());
    let input = json!({"revision":0,"mode":"paper","authorName":"Ada","orcidSource":"manual","orcid":"0000-0002-1825-0097"});
    let saved = expect(&app, M::PUT, path, &web, input.clone(), 200).await;
    for header in ["authorization", IDENTITY_HEADER, DELEGATION_HEADER] {
        let mut invalid = web.clone();
        invalid.insert(header, "token".parse().unwrap());
        expect(&app, M::GET, path, &invalid, Value::Null, 401).await;
    }
    let (status, h, value) = call(&app, M::GET, path, personal(PERSON), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["cache-control"], "no-store");
    assert_eq!(value, saved);
    for service_account in [false, true] {
        let (mut identity, _) = proof(PERSON);
        identity["nyx_service_id"] = json!("registered");
        identity["aud"] = json!("registered-portal");
        identity["sa"] = json!(service_account);
        let mut catalog = HeaderMap::new();
        catalog.insert(IDENTITY_HEADER, signed(&identity).parse().unwrap());
        if service_account {
            expect(&app, M::GET, path, &catalog, Value::Null, 403).await;
        } else {
            assert_eq!(
                expect(&app, M::GET, path, &catalog, Value::Null, 200).await,
                saved
            );
        }
    }
    expect(&app, M::PUT, path, &personal(PERSON), input, 401).await;
    let mut changed = personal(PERSON);
    changed.insert("x-chrono-expected-subject", PERSON.parse().unwrap());
    expect(&app, M::GET, path, &changed, Value::Null, 409).await;
    let mut incomplete = personal(PERSON);
    incomplete.remove(DELEGATION_HEADER);
    expect(&app, M::GET, path, &incomplete, Value::Null, 401).await;
    upstream.profile.lock().unwrap()["id"] = json!(OTHER);
    expect(&app, M::GET, path, &personal(PERSON), Value::Null, 403).await;
    assert_eq!(
        expect(&app, M::GET, path, &personal(OTHER), Value::Null, 200).await,
        json!({"revision":0,"mode":"doi","authorName":"","orcidSource":"none","orcid":null})
    );
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn paper_preferences_resolve_the_current_binding_and_reject_corrupt_storage() {
    let upstream = MockIdentity::new().await;
    let app = upstream.app().await;
    let path = "/api/v1/account/paper-preferences";
    let key = crate::auth::account_key(ISSUER, PERSON);
    let bindings = app.store.durable_collection("orcidBindings");
    let id = "0000-0001-5109-3700";
    bindings
        .insert_one(doc! {"_id":&key, "orcid":id, "linkedAt":DateTime::now(), "reward":17})
        .await
        .unwrap();
    let mut web = browser(&app, PERSON, None);
    web.insert("x-chrono-expected-subject", PERSON.parse().unwrap());
    let linked =
        json!({"revision":0,"mode":"lean","authorName":"林","orcidSource":"linked","orcid":null});
    let mut saved = expect(&app, M::PUT, path, &web, linked, 200).await;
    assert_eq!(saved["orcid"], id);
    let read = async || expect(&app, M::GET, path, &personal(PERSON), Value::Null, 200).await;
    assert_eq!(read().await, saved);
    bindings.delete_one(doc! {"_id":&key}).await.unwrap();
    saved["orcid"] = Value::Null;
    assert_eq!(read().await, saved);
    app.store
        .durable_collection("paperPreferences")
        .update_one(doc! {"_id":key}, doc! {"$set":{"revision":0}})
        .await
        .unwrap();
    assert_eq!(
        expect(&app, M::GET, path, &personal(PERSON), Value::Null, 503).await["error"],
        "invalid_paper_preferences"
    );
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn research_identity_only_uses_the_verified_accounts_name() {
    use crate::auth::research_identity;
    let upstream = MockIdentity::new().await;
    let app = upstream.app().await;
    upstream.profile.lock().unwrap()["display_name"] = json!("Private name");
    for (name, expected) in [
        (Value::Null, None),
        (json!("  Signed Alice "), Some("Signed Alice")),
    ] {
        let (mut assertion, _) = proof(PERSON);
        assertion["nyx_service_id"] = json!("registered");
        assertion["aud"] = json!("registered-portal");
        if !name.is_null() {
            assertion["name"] = name;
        }
        let mut h = HeaderMap::new();
        h.insert(IDENTITY_HEADER, signed(&assertion).parse().unwrap());
        let (_, display) = research_identity(&app, &h).await.unwrap();
        assert_eq!(display.as_deref(), expected);
    }
    for (name, expected) in [
        (json!("  Profile: Alice  "), "Profile: Alice"),
        (json!("  "), "Signed Alice"),
        (Value::Null, "Signed Alice"),
    ] {
        upstream.profile.lock().unwrap()["display_name"] = name;
        let (mut assertion, delegation) = proof(PERSON);
        assertion["name"] = json!("Signed Alice");
        let (_, display) = research_identity(&app, &headers(&assertion, &delegation))
            .await
            .unwrap();
        assert_eq!(display.as_deref(), Some(expected));
    }
    assert_eq!(
        research_identity(&app, &personal(PERSON))
            .await
            .unwrap()
            .1
            .as_deref(),
        Some("")
    );
    upstream.profile.lock().unwrap()["display_name"] = json!("界".repeat(121));
    assert_eq!(
        research_identity(&app, &personal(PERSON)).await.unwrap().1,
        Some("界".repeat(120))
    );
    upstream.profile.lock().unwrap()["id"] = json!(AUTHOR);
    assert!(research_identity(&app, &personal(PERSON)).await.is_err());
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn personal_connection_http_requires_local_cluster_and_exact_loopback_origin() {
    const LOCAL: &str = "http://localhost:5173";
    let mut upstream = MockIdentity::new().await;
    upstream
        .settings
        .insert("PUBLIC_BASE_URL".into(), LOCAL.into());
    let app = upstream.app().await;
    for endpoint in [
        LOCAL,
        "http://localhost:5174",
        "http://localhost:5173/other",
        "http://example.test",
    ] {
        {
            let mut key = upstream.key.lock().unwrap();
            key["identity_jwt_audience"] = json!(LOCAL);
            key["endpoint_url"] = json!(endpoint);
        }
        let (mut assertion, delegation) = proof(PERSON);
        assertion["aud"] = json!(LOCAL);
        let result = crate::auth::research_identity(&app, &headers(&assertion, &delegation)).await;
        if endpoint == LOCAL && cfg!(all(feature = "local-cluster", debug_assertions)) {
            assert_eq!(result.unwrap().1.as_deref(), Some(""));
        } else {
            assert_eq!(result.unwrap_err().0, StatusCode::FORBIDDEN);
        }
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn personal_connection_reads_identity_and_uses_account_bound_paper_routes() {
    let upstream = MockIdentity::new().await;
    let app = upstream.app().await;
    let once = personal(PERSON);
    assert_eq!(
        expect(&app, M::GET, ME, &once, Value::Null, 200).await,
        json!({"subject":PERSON,"serviceId":CONNECTION})
    );
    let second_instance = upstream.app().await;
    expect(&second_instance, M::GET, ACTIVITY, &once, Value::Null, 401).await;
    let monitor = "/api/v1/admin/research/dispatch";
    let delegated = personal(PERSON);
    let sample = expect(&app, M::GET, monitor, &delegated, Value::Null, 200).await;
    assert_eq!(sample["subject"], PERSON);
    expect(
        &second_instance,
        M::GET,
        monitor,
        &delegated,
        Value::Null,
        401,
    )
    .await;
    upstream.profile.lock().unwrap()["id"] = json!(AUTHOR);
    expect(&app, M::GET, monitor, &personal(AUTHOR), Value::Null, 403).await;
    upstream.profile.lock().unwrap()["id"] = json!(PERSON);
    let (identity, mut expired) = proof(PERSON);
    expired["exp"] = json!(now() - 120);
    expect(
        &app,
        M::GET,
        monitor,
        &headers(&identity, &expired),
        Value::Null,
        401,
    )
    .await;
    let concurrent = personal(PERSON);
    let (a, b) = tokio::join!(
        call(&app, M::GET, ME, concurrent.clone(), Value::Null),
        call(&second_instance, M::GET, ME, concurrent, Value::Null)
    );
    assert!(
        (a.0 == StatusCode::OK && b.0 == StatusCode::UNAUTHORIZED)
            || (b.0 == StatusCode::OK && a.0 == StatusCode::UNAUTHORIZED)
    );
    expect(
        &app,
        M::GET,
        "/api/v1/admin/papers/cases",
        &personal(PERSON),
        Value::Null,
        401,
    )
    .await;
    let (mut registered, _) = proof(PERSON);
    registered["aud"] = json!("registered-portal");
    registered["nyx_service_id"] = json!("registered");
    let mut trusted = HeaderMap::new();
    trusted.insert(IDENTITY_HEADER, signed(&registered).parse().unwrap());
    expect(&app, M::GET, ME, &trusted, Value::Null, 200).await;
    expect(&app, M::GET, ME, &trusted, Value::Null, 401).await;

    upstream.profile.lock().unwrap()["id"] = json!(AUTHOR);
    let input = inventory('a');
    for (declared, error) in [
        (None, "agent_disclosure_required"),
        (
            Some(
                json!({"agents":[{"tool":"test","model":"fixture-v2","role":"author"},{"tool":"test","model":" UnKnOw ","role":"review"}]}),
            ),
            "agent_disclosure_real_model_required",
        ),
    ] {
        let mut content = input.clone();
        if let Some(value) = declared {
            content["agentDisclosure"] = value;
        }
        let (status, headers, body) =
            crate::test_http::raw_call(&app, M::POST, PAPERS, personal(AUTHOR), content).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], error);
        assert!(!headers.contains_key("x-agent-disclosure-id"));
    }
    let (status, headers, paper) = call(&app, M::POST, PAPERS, personal(AUTHOR), input).await;
    assert_eq!(status, StatusCode::OK);
    let receipt_path = format!(
        "/api/v1/account/agent-disclosures/{}",
        headers["x-agent-disclosure-id"].to_str().unwrap()
    );
    let receipt = expect(
        &app,
        M::GET,
        &receipt_path,
        &personal(AUTHOR),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(receipt["objectId"], paper["id"]);
    assert_eq!(receipt["outcome"], "accepted");
    assert_eq!(receipt["reference"], PAPERS);

    assert_eq!(
        expect(
            &app,
            M::GET,
            MINE,
            &browser(&app, AUTHOR, None),
            Value::Null,
            200
        )
        .await["papers"][0]["id"],
        paper["id"]
    );
    assert!(
        expect(&app, M::POST, CLAIM, &personal(AUTHOR), Value::Null, 200).await["paper"].is_null()
    );
    upstream.profile.lock().unwrap()["id"] = json!(PERSON);
    let task = expect(&app, M::POST, CLAIM, &personal(PERSON), Value::Null, 200).await;
    assert_eq!(task["paper"]["id"], paper["id"]);
    let report = ballot(&task);
    expect(&app, M::POST, CAST, &personal(PERSON), report.clone(), 200).await;
    let review = format!("{ACTIVITY}/{}/review", paper["id"].as_str().unwrap());
    assert_eq!(
        expect(&app, M::GET, &review, &personal(PERSON), Value::Null, 200).await["report"],
        report
    );
    let web = expect(
        &app,
        M::GET,
        ACTIVITY,
        &browser(&app, PERSON, None),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(
        web,
        expect(&app, M::GET, ACTIVITY, &personal(PERSON), Value::Null, 200).await
    );
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn personal_connection_enforces_signed_delegation_and_live_owned_connection() {
    let upstream = MockIdentity::new().await;
    let app = upstream.app().await;
    for (field, invalid) in [
        ("nyx_service_id", json!("not-a-uuid")),
        ("aud", json!("registered-portal")),
        ("iss", json!("https://other.test")),
        ("jti", json!("")),
        ("exp", json!(now() + 600)),
    ] {
        let (mut a, d) = proof(PERSON);
        a[field] = invalid;
        expect(&app, M::GET, ME, &headers(&a, &d), Value::Null, 401).await;
    }
    for (field, invalid) in [
        ("sub", json!(OTHER)),
        ("iss", json!("https://other.test")),
        ("aud", json!(ORIGIN)),
        ("scope", json!("account:read proxy")),
        ("exp", json!(now() + 3600)),
        ("iat", json!(now() + 40)),
        ("delegation_origin", json!("oauth")),
        ("delegated", json!(false)),
        ("sa", json!(true)),
        ("token_type", json!("refresh")),
    ] {
        let (a, mut d) = proof(PERSON);
        d[field] = invalid;
        expect(&app, M::GET, ME, &headers(&a, &d), Value::Null, 401).await;
    }
    let (a, mut d) = proof(PERSON);
    d["act"]["sub"] = json!("another-service");
    expect(&app, M::GET, ME, &headers(&a, &d), Value::Null, 403).await;
    let mut forwarded = personal(PERSON);
    let delegation = forwarded.remove(DELEGATION_HEADER).unwrap();
    forwarded.insert(
        "authorization",
        format!("Bearer {}", delegation.to_str().unwrap())
            .parse()
            .unwrap(),
    );
    expect(&app, M::GET, ME, &forwarded, Value::Null, 401).await;
    for (field, invalid) in [
        ("id", json!(OTHER)),
        ("is_active", json!(false)),
        ("credential_source", json!({"type":"org"})),
        ("catalog_service_id", json!(OTHER)),
        ("catalog_service_slug", json!("catalogue")),
        ("node_id", json!(OTHER)),
        ("has_node_binding", json!(true)),
        ("source", json!("catalog")),
        ("endpoint_url", json!("https://other.test")),
        ("endpoint_url", json!(format!("{ORIGIN}/nested"))),
        ("identity_propagation_mode", json!("headers")),
        ("identity_jwt_audience", json!("wrong")),
        ("inject_delegation_token", json!(false)),
        ("delegation_token_scope", json!("proxy")),
        ("forward_access_token", json!(true)),
        ("auth_method", json!("bearer")),
        ("api_key_id", json!(OTHER)),
        ("credential_type", json!("oauth2")),
    ] {
        let mut record = personal_key();
        record[field] = invalid;
        *upstream.key.lock().unwrap() = record;
        expect(&app, M::GET, ME, &personal(PERSON), Value::Null, 403).await;
    }
    *upstream.key.lock().unwrap() = personal_key();
    for (field, invalid) in [
        ("id", json!(OTHER)),
        ("is_active", json!(false)),
        ("user_type", json!("service_account")),
    ] {
        let mut record = json!({"id":PERSON,"is_active":true,"user_type":"person"});
        record[field] = invalid;
        *upstream.profile.lock().unwrap() = record;
        expect(&app, M::GET, ME, &personal(PERSON), Value::Null, 403).await;
    }
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn research_consent_follows_signed_person_and_replays_only_existing_grants() {
    let upstream = MockIdentity::new().await;
    let app = upstream.app().await;
    let path = crate::research_consent::PATH;
    let mut web = browser(&app, PERSON, None);
    web.insert("x-chrono-expected-subject", PERSON.parse().unwrap());
    let empty = expect(&app, M::GET, path, &web, Value::Null, 200).await;
    let mut choice = json!({"revision":0,"termsVersion":empty["termsVersion"],"termsDigest":empty["termsDigest"],"scopes":["research","inventory"]});
    expect(&app, M::PUT, path, &personal(PERSON), choice.clone(), 401).await;
    let saved = expect(&app, M::PUT, path, &web, choice.clone(), 200).await;
    assert_eq!(
        expect(&app, M::GET, path, &personal(PERSON), Value::Null, 200).await,
        saved
    );
    let mut missing = personal(PERSON);
    missing.remove(DELEGATION_HEADER);
    expect(&app, M::GET, path, &missing, Value::Null, 401).await;
    let (mut identity, _) = proof(PERSON);
    identity["nyx_service_id"] = json!("registered");
    identity["aud"] = json!("registered-portal");
    identity["sa"] = json!(true);
    let mut service = HeaderMap::new();
    service.insert(IDENTITY_HEADER, signed(&identity).parse().unwrap());
    expect(&app, M::GET, path, &service, Value::Null, 403).await;
    let mut paper = inventory('a');
    paper["researchConsentRevision"] = json!(1);
    let mut no_license = paper.clone();
    no_license.as_object_mut().unwrap().remove("contentLicense");
    expect(&app, M::POST, PAPERS, &personal(PERSON), no_license, 400).await;
    let first = expect(&app, M::POST, PAPERS, &personal(PERSON), paper.clone(), 200).await;
    let mut another = inventory('b');
    another["researchConsentRevision"] = json!(1);
    // Authorization never raises the normal one-slot submission quota.
    expect(
        &app,
        M::POST,
        PAPERS,
        &personal(PERSON),
        another.clone(),
        429,
    )
    .await;
    app.store
        .durable_collection("settings")
        .insert_one(
            doc! {"_id":"paper-review","submissionQuota":{"base":2,"creditsPerSlot":3,"cap":20}},
        )
        .await
        .unwrap();
    let second = expect(&app, M::POST, PAPERS, &personal(PERSON), another, 200).await;
    assert_ne!(first["id"], second["id"]);
    assert!(first.get("researchConsentRevision").is_none());
    assert_eq!(first["contentLicense"], "CC-BY-4.0");
    let comments = format!("{PAPERS}/{}/comments", first["id"].as_str().unwrap());
    let mut note = json!({"contentLicense":"CC-BY-4.0","message":"Check this claim.","researchConsentRevision":1});
    let posted = expect(
        &app,
        M::POST,
        &comments,
        &personal(PERSON),
        note.clone(),
        200,
    )
    .await;
    assert!(posted.get("researchConsentRevision").is_none());
    for (collection, count) in [("papers", 2), ("paper_comments", 1)] {
        assert_eq!(app.store.durable_collection(collection).count_documents(doc!{"researchConsentRevision":1_i64,"licenseBasis":"standing","researchTermsDigest":empty["termsDigest"].as_str().unwrap()}).await.unwrap(),count);
    }
    choice["revision"] = json!(1);
    choice["scopes"] = json!([]);
    expect(&app, M::PUT, path, &web, choice, 200).await;
    assert_eq!(
        expect(&app, M::POST, PAPERS, &personal(PERSON), paper, 200).await["id"],
        first["id"]
    );
    assert_eq!(
        expect(
            &app,
            M::POST,
            &comments,
            &personal(PERSON),
            note.clone(),
            200
        )
        .await,
        posted
    );
    note["message"] = json!("A new correction.");
    expect(
        &app,
        M::POST,
        &comments,
        &personal(PERSON),
        note.clone(),
        409,
    )
    .await;
    note.as_object_mut()
        .unwrap()
        .remove("researchConsentRevision");
    expect(&app, M::POST, &comments, &personal(PERSON), note, 200).await;
    assert_eq!(
        app.store
            .durable_collection("paper_comments")
            .count_documents(doc! {"licenseBasis":"single"})
            .await
            .unwrap(),
        1
    );
    app.store.db.drop().await.unwrap();
}
