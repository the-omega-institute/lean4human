use super::*;
use crate::test_http::expect;

const PROOF_REPLAY: &str =
    "/api/v1/admin/problems/L4H-20261201-235959-CDEF-AddZero/proof-attempts/2/1/replay";
const PROOF_RECONCILE: &str =
    "/api/v1/admin/problems/L4H-20261201-235959-CDEF-AddZero/accepted-solution/reconcile";
const PROOF_MERGE: &str =
    "/api/v1/admin/problems/L4H-20261201-235959-CDEF-AddZero/proof-attempts/2/1/merge";
const SERVICE_SUBJECT: &str = "2e8fd33f-d76d-46ef-86bb-fe79b7b598c5";
const ISSUER: &str = "https://issuer.test";
const PERMISSIONS: &str = "/api/v1/admin/permissions";

fn publisher_defaults() -> Value {
    let mut config = defaults();
    config["permissionNamespace"] = json!("lean4human");
    config
}

fn bearer(claims: &Value) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        format!("Bearer {}", signed(claims)).parse().unwrap(),
    );
    headers
}

fn service_token(action: &str) -> HeaderMap {
    bearer(&json!({
        "iss": ISSUER, "aud": ISSUER, "sub": SERVICE_SUBJECT, "exp": now() + 600,
        "sa": true, "token_type": "access", "scope": format!("lean4human:{action}")
    }))
}
const PUBLICATIONS: &str = "/api/v1/problems/publications";
const PUBLISHER_OPERATIONS: [(&str, &str, &str); 12] = [
    (PUBLICATIONS, "post", "publishProblemContent"),
    ("/api/v1/admin/problems/{id}", "delete", "deleteProblem"),
    (PROBLEMS, "get", "listAdminProblems"),
    (
        "/api/v1/admin/problems/{problemId}/accepted-solution/reconcile",
        "post",
        "reconcileAcceptedSolution",
    ),
    (PROBLEMS, "post", "createProblemDraft"),
    ("/api/v1/admin/problems/{id}", "get", "readAdminProblem"),
    ("/api/v1/admin/problems/{id}", "put", "saveProblemDraft"),
    (
        "/api/v1/admin/problems/{id}/publish",
        "post",
        "publishProblem",
    ),
    (
        "/api/v1/admin/problems/{id}/recover",
        "post",
        "recoverProblemPublication",
    ),
    (
        "/api/v1/admin/problems/{id}/metadata",
        "patch",
        "editProblemMetadata",
    ),
    (
        "/api/v1/admin/problems/{problemId}/proof-attempts/{run}/{attempt}/replay",
        "post",
        "replayProofAttempt",
    ),
    (
        "/api/v1/admin/problems/{problemId}/proof-attempts/{run}/{attempt}/merge",
        "post",
        "mergeVerifiedProofAttempt",
    ),
];

#[tokio::test]
async fn publishing_discovery_requires_authorization() {
    let mut env = settings();
    env.insert("L4H_PUBLISHER_ORG_ID".into(), "publisher".into());
    let app = Application::new(publisher_defaults(), &env).await.unwrap();
    for (method, path) in [
        (M::POST, PUBLICATIONS),
        (M::GET, PROBLEMS),
        (M::GET, "/api/v1/admin/backups/catalog"),
        (M::DELETE, "/api/v1/admin/problems/000000000000000000000001"),
        (M::POST, PROBLEMS),
        (
            M::POST,
            "/api/v1/admin/problems/000000000000000000000001/publish",
        ),
        (
            M::POST,
            "/api/v1/admin/problems/000000000000000000000001/recover",
        ),
        (M::POST, PROOF_REPLAY),
        (M::POST, PROOF_MERGE),
        (M::POST, PROOF_RECONCILE),
    ] {
        expect(&app, method, path, &HeaderMap::new(), json!({}), 401).await;
    }
    let full = expect(
        &app,
        M::GET,
        "/api/openapi.json",
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    assert!(full["paths"]
        .as_object()
        .unwrap()
        .values()
        .any(|path| path["get"]["operationId"] == "getProofProblem"));
    for schema in ["AdminProblemSummary", "AdminProblem"] {
        let schema = &full["components"]["schemas"][schema];
        assert_eq!(schema["properties"]["problemId"]["readOnly"], true);
        assert!(schema["properties"].get("number").is_none());
        assert!(!schema["required"]
            .as_array()
            .unwrap()
            .contains(&json!("number")));
    }
    assert_eq!(
        full["paths"]["/api/v1/problems/{problemId}"]["get"]["operationId"],
        "getProofProblem"
    );
    assert!(full["components"]["responses"]["AdminProblemUnavailable"].is_object());
    let discovery = expect(
        &app,
        M::GET,
        "/api/nyxid/openapi.json",
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    let proxy_security = json!([
        {"NyxIDProxy": [], "NyxIDDelegation": []},
        {"NyxIDProxy": [], "NyxIDForwardedBearer": []}
    ]);
    let mut full_security = proxy_security.clone();
    full_security
        .as_array_mut()
        .unwrap()
        .push(json!({"BrowserSession": []}));
    full_security
        .as_array_mut()
        .unwrap()
        .push(json!({"NyxIDServiceAccount": []}));
    for (path, method, operation) in PUBLISHER_OPERATIONS {
        assert_eq!(
            full["paths"][path][method]["security"], full_security,
            "{operation}"
        );
        assert_eq!(discovery["paths"][path][method]["operationId"], operation);
        assert_eq!(
            discovery["paths"][path][method]["security"], proxy_security,
            "{operation}"
        );
    }
    let schemes = &full["components"]["securitySchemes"];
    assert_eq!(
        schemes["NyxIDDelegation"]["name"],
        "X-NyxID-Delegation-Token"
    );
    assert_eq!(schemes["NyxIDForwardedBearer"]["scheme"], "bearer");
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn organization_service_account_grant_and_revocation() {
    use std::sync::atomic::{AtomicBool, Ordering};

    const FOREIGN: &str = "01234567-0123-4123-8123-0123456789ab";
    let active = Arc::new(AtomicBool::new(true));
    let profile = Arc::new(Mutex::new(json!({"sub": SERVICE_SUBJECT})));
    let upstream = MockServer::start(
        Router::new()
            .route("/keys", get(jwks))
            .route("/oauth/userinfo", get({
                let active = active.clone();
                let profile = profile.clone();
                move |headers: HeaderMap| {
                    let machine_active = active.load(Ordering::Relaxed);
                    let profile = profile.lock().unwrap().clone();
                    async move {
                        if headers["authorization"] == "Bearer browser-token" {
                            Json(json!({"sub": "browser-admin"})).into_response()
                        } else if machine_active {
                            Json(profile).into_response()
                        } else {
                            StatusCode::UNAUTHORIZED.into_response()
                        }
                    }
                }
            }))
            .route("/api/v1/orgs/publisher/authorization", get(|headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], "Bearer browser-token");
                Json(json!({"id": "publisher", "your_role": "admin"}))
            }))
            .route("/api/v1/admin/service-accounts/{id}", get(
                |headers: HeaderMap, axum::extract::Path(id): axum::extract::Path<String>| async move {
                    assert_eq!(headers["authorization"], "Bearer browser-token");
                    Json(json!({"id": id, "owner_id": if id == SERVICE_SUBJECT {"publisher"} else {"other-org"},
                        "purpose": "general", "is_active": true}))
                }
            )),
    ).await;
    let mut env = settings();
    env.insert("L4H_PUBLISHER_ORG_ID".into(), "publisher".into());
    env.insert(
        "MONGODB_URI".into(),
        std::env::var("TEST_MONGODB_URI").unwrap(),
    );
    env.insert(
        "MONGODB_DATABASE".into(),
        format!("publisher_service_account_{}", ObjectId::new()),
    );
    let mut app = Application::new(publisher_defaults(), &env).await.unwrap();
    Arc::get_mut(&mut app).unwrap().org_base = upstream.url.clone();
    let browser_settings = app.browser.as_ref().unwrap();
    assert!(browser_settings
        .provider
        .set(Provider {
            issuer: ISSUER.into(),
            authorization_endpoint: upstream.url.join("authorize").unwrap(),
            token_endpoint: upstream.url.join("token").unwrap(),
            jwks_uri: upstream.url.join("keys").unwrap(),
            introspection_endpoint: None,
        })
        .is_ok());
    let expires = now() + 600;
    app.store.grants().await.unwrap().insert_one(doc! {
        "_id": "browser-grant", "subject": "browser-admin",
        "ciphertext": browser_settings.seal("grant:browser-admin:browser-grant", "browser-token", expires),
        "expiresAt": DateTime::from_millis(expires as i64 * 1000),
    }).await.unwrap();
    let admin = browser(&app, "browser-admin", Some("browser-grant".into()));
    let edit = |revision, subjects: Value| {
        json!({
            "organizationId": "publisher", "subject": "browser-admin", "revision": revision,
            "action": "problem.publish", "roles": null, "serviceAccountSubjects": subjects,
        })
    };
    let mut claims = json!({
        "iss": ISSUER, "aud": ISSUER, "sub": SERVICE_SUBJECT, "exp": expires,
        "sa": true, "token_type": "access", "scope": "lean4human:problem.publish roles",
        "permissions": ["release.approve"],
    });
    let machine = bearer(&claims);
    let (status, _, error) = crate::test_http::raw_call(
        &app,
        M::POST,
        PROBLEMS,
        service_token("problem.edit"),
        fixture("Draft"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(error["error"], "agent_disclosure_required");
    let mut content = fixture("Displacement");
    let answer_target = include_str!("fixtures/mathesis/displacement-answer.lean");
    content["leanStatement"] = json!(answer_target);
    content["tags"] = json!([form_tag("open-question")]);
    content["targetRegistration"]["kind"] = json!("open-question");
    content["statement"] = json!("Give the displacement function at every natural time for each integer velocity, starting at zero and adding the velocity each tick.");
    content["translations"]["zh"]["statement"] =
        json!("起点为零，每个时刻增加相同的整数速度。求任意自然数时刻的位移函数。");
    content["statementSlug"] = json!("Displacement");
    let mut direct = machine.clone();
    direct.insert(
        "Idempotency-Key",
        "50be32c1-16c4-4844-8a6b-9ccba40db367".parse().unwrap(),
    );
    let mut direct_content = fixture("Constant velocity from two observations");
    direct_content["tags"] = json!([form_tag("other")]);
    direct_content["statementSlug"] = json!("VelocityFromTwoObservations");
    direct_content["translations"] =
        json!({"zh":{"title":"两次观测的恒定速度","statement":"给定两次观测求恒定速度。"}});
    expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &direct,
        direct_content.clone(),
        403,
    )
    .await;
    assert_eq!(
        app.store
            .problems()
            .await
            .unwrap()
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
    let draft = expect(&app, M::POST, PROBLEMS, &admin, content, 201).await;
    let draft_id = draft["id"].as_str().unwrap();
    let revision = draft["revision"].as_i64().unwrap();
    let path = format!("{PROBLEMS}/{draft_id}/publish");
    let publish = json!({"revision": revision});
    publish_revision(&app, &machine, &path, revision, 403).await;
    expect(
        &app,
        M::PUT,
        PERMISSIONS,
        &admin,
        edit(0, json!([FOREIGN])),
        400,
    )
    .await;
    expect(
        &app,
        M::PUT,
        PERMISSIONS,
        &admin,
        edit(0, json!([SERVICE_SUBJECT, SERVICE_SUBJECT])),
        400,
    )
    .await;
    let mut unsupported = edit(0, json!([SERVICE_SUBJECT]));
    unsupported["action"] = json!("unregistered");
    assert_eq!(
        expect(&app, M::PUT, PERMISSIONS, &admin, unsupported, 400).await,
        json!({"error": "unknown_action"})
    );
    let saved = expect(
        &app,
        M::PUT,
        PERMISSIONS,
        &admin,
        edit(0, json!([SERVICE_SUBJECT])),
        200,
    )
    .await;
    let action = saved["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["id"] == "problem.publish")
        .unwrap();
    assert_eq!(action["serviceAccountSubjects"], json!([SERVICE_SUBJECT]));
    assert_eq!(action["serviceAccountScope"], "lean4human:problem.publish");
    let read = saved["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["id"] == "problem.read")
        .unwrap();
    assert_eq!(read["serviceAccountScope"], "lean4human:problem.read");
    assert_eq!(read["serviceAccountSubjects"], json!([]));
    assert_eq!(
        expect(&app, M::GET, PERMISSIONS, &admin, Value::Null, 200).await,
        saved
    );
    let problems = app.store.problems().await.unwrap();
    let baseline = problems.count_documents(doc! {}).await.unwrap();
    let mut wrong_scope = claims.clone();
    wrong_scope["scope"] = json!("roles");
    let mut denied = bearer(&wrong_scope);
    denied.insert("Idempotency-Key", direct["Idempotency-Key"].clone());
    expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &denied,
        direct_content.clone(),
        403,
    )
    .await;
    for (tags, expected) in [
        (
            json!([form_tag("necessary-and-sufficient-condition")]),
            "source_form_required",
        ),
        (
            json!([form_tag("proved-in-source"), form_tag("conjecture")]),
            "source_form_conflict",
        ),
    ] {
        let mut invalid = direct_content.clone();
        invalid["tags"] = tags;
        let rejection = expect(&app, M::POST, PUBLICATIONS, &direct, invalid, 400).await;
        assert_eq!(rejection["error"], expected);
    }
    let mut invalid = direct_content.clone();
    invalid["statement"] = json!("");
    expect(&app, M::POST, PUBLICATIONS, &direct, invalid, 400).await;
    let mut incomplete = direct_content.clone();
    incomplete["targetRegistration"]["authors"] = json!([]);
    incomplete["translations"]["zh"]["title"] = json!("");
    incomplete["targetRegistration"]["value"]["zh"] = json!("pending");
    let error = expect(&app, M::POST, PUBLICATIONS, &direct, incomplete, 400).await;
    assert_eq!(error["error"], "incomplete_target_registration");
    assert_eq!(
        error["fields"],
        json!([
            "targetRegistration.authors",
            "translations.zh.title",
            "targetRegistration.value.zh"
        ])
    );
    for command in [
        "namespace",
        "section",
        "attribute",
        "end",
        "set_option",
        "sorry",
    ] {
        let mut invalid_target = direct_content.clone();
        invalid_target["leanStatement"] = json!(format!(
            "import Mathlib\n{command}\ndef wishpool_target_prop : Prop := True\n"
        ));
        let error = expect(&app, M::POST, PUBLICATIONS, &direct, invalid_target, 400).await;
        assert_eq!(
            error,
            json!({"error":"invalid_lean_target","path":"/leanStatement","diagnostic":format!("forbidden construct: {command}")})
        );
    }
    expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &machine,
        direct_content.clone(),
        400,
    )
    .await;
    let mut duplicate = direct.clone();
    duplicate.append("Idempotency-Key", direct["Idempotency-Key"].clone());
    expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &duplicate,
        direct_content.clone(),
        400,
    )
    .await;
    assert_eq!(problems.count_documents(doc! {}).await.unwrap(), baseline);

    let mut machine_source = direct_content.clone();
    machine_source["source"] = json!(format!(
        "Ma and Zhang (2026).\nPublic package SHA-256: {}",
        "0".repeat(64)
    ));
    let rejected = expect(&app, M::POST, PUBLICATIONS, &direct, machine_source, 400).await;
    assert_eq!(rejected["path"], "/source");
    assert_eq!(rejected["error"], "machine_provenance_in_reference");
    let (one, two) = tokio::join!(
        expect(
            &app,
            M::POST,
            PUBLICATIONS,
            &direct,
            direct_content.clone(),
            200
        ),
        expect(
            &app,
            M::POST,
            PUBLICATIONS,
            &direct,
            direct_content.clone(),
            200
        ),
    );
    assert!(one["problemId"]
        .as_str()
        .unwrap()
        .ends_with("-VelocityFromTwoObservations"));
    assert_eq!(one["id"], two["id"]);
    assert_eq!(one["problemId"], two["problemId"]);
    assert_eq!(
        one["content"]["translations"]["zh"]["title"],
        "两次观测的恒定速度"
    );
    assert_eq!(one["content"]["source"], direct_content["source"]);
    assert_eq!(
        one["content"]["references"][0]["citation"],
        direct_content["references"][0]["citation"]
    );
    assert_eq!(
        one["content"]["references"][0]["url"],
        direct_content["references"][0]["url"]
    );
    let submitted = problems
        .find_one(doc! {"_id": ObjectId::parse_str(one["id"].as_str().unwrap()).unwrap()})
        .await
        .unwrap()
        .unwrap();
    assert_eq!(submitted.get_str("publishedBy").unwrap(), SERVICE_SUBJECT);
    assert_eq!(one["publishedBy"], SERVICE_SUBJECT);
    assert_eq!(submitted.get_i64("publishedRevision").unwrap(), 1);
    // This is the exact normalized JSON serialized by the pre-registration publisher.
    let old_bytes = r#"{"translations":{},"title":"Historical $x$ claim","statement":"Two is even.","source":"Exercise two.","assumptions":"","leanStatement":"Even (2 : Nat)","leanInputKind":"proposition","tags":[],"subjects":[],"references":[]}"#;
    let old_content: Value = serde_json::from_str(old_bytes).unwrap();
    let legacy_key = "33333333-5555-4444-9999-123456789abc";
    let legacy_id = ObjectId::new();
    let mut namespace: Value =
        serde_json::from_str(submitted.get_str("publicationRequest").unwrap()).unwrap();
    namespace[2] = json!(legacy_key);
    let mut old = submitted.clone();
    old.extend(doc! {
        "_id":legacy_id, "problemId":"L4H-20250101-000000-0001-HistoricalClaim", "problemIdPrefix": "legacy-test-prefix",
        "publicationRequest":namespace.to_string(), "publicationDigest":crate::auth::sha256(old_bytes),
    });
    old.remove("targetRegistration");
    old.get_document_mut("frozen")
        .unwrap()
        .remove("targetRegistration");
    problems.insert_one(old).await.unwrap();
    let mut legacy_headers = direct.clone();
    legacy_headers.insert("Idempotency-Key", legacy_key.parse().unwrap());
    let replayed = expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &legacy_headers,
        old_content,
        200,
    )
    .await;
    assert_eq!(replayed["id"], legacy_id.to_hex());
    problems.delete_one(doc! {"_id":legacy_id}).await.unwrap();

    // Reconstruct the normalized bytes of a publication issued before the stricter
    // naming rule. An exact replay may read its frozen ID, while a new key cannot issue it.
    let historical_slug = "velocity-from-two-observations";
    let historical_name = "L4H-20250101-000000-0001-velocity-from-two-observations";
    let normalized: crate::publishing::Content =
        serde_json::from_value(one["content"].clone()).unwrap();
    let bytes = serde_json::to_string(&normalized).unwrap();
    assert_eq!(
        crate::auth::sha256(&bytes),
        submitted.get_str("publicationDigest").unwrap()
    );
    let mut discarded_subject = direct_content.clone();
    discarded_subject["subjects"] = json!(["$x$"]);
    let rejected = expect(&app, M::POST, PUBLICATIONS, &direct, discarded_subject, 400).await;
    assert_eq!(rejected["path"], "/subjects/0");
    let mut legacy_reference = direct_content.clone();
    legacy_reference["references"][0]["locator"] =
        json!(r"Section II, page 3, for all $U\rho U^\dagger$.");
    let rejected = expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &legacy_headers,
        legacy_reference.clone(),
        400,
    )
    .await;
    assert_eq!(rejected["error"], "formula_in_plain_text");
    assert_eq!(rejected["path"], "/references/0/locator");
    let mut normalized_reference: Value = serde_json::from_str(&bytes).unwrap();
    normalized_reference["references"][0]["locator"] =
        legacy_reference["references"][0]["locator"].clone();
    let old_typed: crate::publishing::Content =
        serde_json::from_value(normalized_reference).unwrap();
    let mut old = submitted.clone();
    old.extend(doc! {
        "_id":legacy_id,"problemId":historical_name,"problemIdPrefix":"legacy-test-prefix",
        "publicationRequest":namespace.to_string(),
        "publicationDigest":crate::auth::sha256(&serde_json::to_string(&old_typed).unwrap()),
    });
    old.get_array_mut("references").unwrap()[0]
        .as_document_mut()
        .unwrap()
        .insert(
            "locator",
            legacy_reference["references"][0]["locator"]
                .as_str()
                .unwrap(),
        );
    problems.insert_one(old).await.unwrap();
    let replayed = expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &legacy_headers,
        legacy_reference.clone(),
        200,
    )
    .await;
    assert_eq!(replayed["id"], legacy_id.to_hex());
    assert_eq!(
        replayed["content"]["references"][0]["locator"],
        legacy_reference["references"][0]["locator"]
    );
    problems.delete_one(doc! {"_id":legacy_id}).await.unwrap();

    let old_bytes = bytes.replace("VelocityFromTwoObservations", historical_slug);
    let mut historical_input = direct_content.clone();
    historical_input["statementSlug"] = json!(historical_slug);
    let rejected = expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &legacy_headers,
        historical_input.clone(),
        400,
    )
    .await;
    assert_eq!(rejected["error"], "invalid_statement_slug");
    let mut historical = submitted.clone();
    historical.extend(doc! {
        "_id":legacy_id, "problemId":historical_name, "problemIdPrefix":"legacy-test-prefix",
        "statementSlug":historical_slug, "publicationRequest":namespace.to_string(),
        "publicationDigest":crate::auth::sha256(&old_bytes)
    });
    problems.insert_one(historical).await.unwrap();
    let replayed = expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &legacy_headers,
        historical_input,
        200,
    )
    .await;
    assert_eq!(replayed["problemId"], historical_name);
    assert_eq!(replayed["content"]["statementSlug"], historical_slug);
    problems.delete_one(doc! {"_id":legacy_id}).await.unwrap();

    let retry = expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &direct,
        direct_content.clone(),
        200,
    )
    .await;
    assert_eq!(retry["problemId"], one["problemId"]);
    // Recreate the committed state after a worker stops before its first provisioning call.
    problems
        .update_one(
            doc! {"_id": submitted.get_object_id("_id").unwrap()},
            doc! {"$set": {"stage":"queued"}, "$unset":{"provisioning":""}},
        )
        .await
        .unwrap();
    let resumed = expect(
        &app,
        M::POST,
        PUBLICATIONS,
        &direct,
        direct_content.clone(),
        200,
    )
    .await;
    assert_eq!(resumed["problemId"], one["problemId"]);
    assert_eq!(resumed["stage"], "failed");
    assert_eq!(
        resumed["provisioning"]["errorCode"],
        "github_app_not_configured"
    );
    let mut changed = direct_content.clone();
    changed["title"] = json!("Different question");
    let conflict = expect(&app, M::POST, PUBLICATIONS, &direct, changed, 409).await;
    assert_eq!(conflict["error"], "idempotency_conflict");
    assert_eq!(
        problems.count_documents(doc! {}).await.unwrap(),
        baseline + 1
    );
    let published = publish_revision(&app, &machine, &path, revision, 200).await;
    assert_eq!(
        published["problemId"],
        draft["problemIdPreview"].as_str().unwrap()
    );
    let problems = app.store.problems().await.unwrap();
    let filter = doc! {"_id": ObjectId::parse_str(draft_id).unwrap()};
    let stored = problems.find_one(filter.clone()).await.unwrap().unwrap();
    assert_eq!(published["content"]["leanStatement"], answer_target);
    let frozen = stored.get_document("frozen").unwrap();
    assert_eq!(frozen.get_str("leanStatement").unwrap(), answer_target);
    assert_eq!(frozen.get_str("leanInputKind").unwrap(), "file");
    assert_eq!(stored.get_str("publishedBy").unwrap(), SERVICE_SUBJECT);
    assert_eq!(stored.get_i64("publishedRevision").unwrap(), revision);
    assert_eq!(
        publish_revision(&app, &machine, &path, revision, 200).await,
        published
    );
    assert_eq!(problems.find_one(filter).await.unwrap().unwrap(), stored);
    let recover = format!("{PROBLEMS}/{draft_id}/recover");
    let recovered = expect(&app, M::POST, &recover, &machine, Value::Null, 200).await;
    assert_eq!(recovered["problemId"], published["problemId"]);
    assert_eq!(recovered["publishedBy"], SERVICE_SUBJECT);
    assert_eq!(
        recovered["provisioning"]["errorCode"],
        "github_app_not_configured"
    );
    let mut edit_condition = edit(1, json!([SERVICE_SUBJECT]));
    edit_condition["proxyCondition"] = json!({"permissions": ["release.approve"]});
    expect(&app, M::PUT, PERMISSIONS, &admin, edit_condition, 200).await;
    // The same signed access token is used throughout. Its own permission field
    // cannot satisfy the rule when NyxID UserInfo omits or removes the permission.
    publish_revision(&app, &machine, &path, revision, 403).await;
    publish_revision(&app, &admin, &path, revision, 200).await;
    profile.lock().unwrap()["permissions"] = json!(["release.inspect"]);
    publish_revision(&app, &machine, &path, revision, 403).await;
    profile.lock().unwrap()["permissions"] = json!(["release.approve"]);
    publish_revision(&app, &machine, &path, revision, 200).await;
    assert_eq!(
        expect(
            &app,
            M::POST,
            "/api/v1/admin/problems/invalid-id/publish",
            &machine,
            publish.clone(),
            404
        )
        .await,
        json!({"error":"not_found"})
    );
    for (method, path) in [
        (M::GET, PROBLEMS),
        (M::POST, PROBLEMS),
        (M::POST, PROOF_REPLAY),
        (M::PUT, PERMISSIONS),
    ] {
        let request = if path == PERMISSIONS {
            edit(1, json!([]))
        } else {
            publish.clone()
        };
        expect(
            &app,
            method,
            path,
            &machine,
            request,
            if path == PERMISSIONS { 401 } else { 403 },
        )
        .await;
    }
    for (field, value, status) in [
        ("sa", json!(false), 401),
        ("token_type", json!("refresh"), 401),
        ("scope", json!("lean4human:problem.publish.other"), 403),
        ("aud", json!("https://other.example"), 401),
        ("exp", json!(now() - 60), 401),
    ] {
        let original = std::mem::replace(&mut claims[field], value);
        expect(
            &app,
            M::POST,
            &path,
            &bearer(&claims),
            publish.clone(),
            status,
        )
        .await;
        claims[field] = original;
    }
    active.store(false, Ordering::Relaxed);
    publish_revision(&app, &machine, &path, revision, 401).await;
    active.store(true, Ordering::Relaxed);
    expect(&app, M::PUT, PERMISSIONS, &admin, edit(0, json!([])), 409).await;
    expect(&app, M::PUT, PERMISSIONS, &admin, edit(2, json!([])), 200).await;
    publish_revision(&app, &machine, &path, revision, 403).await;
    expect(&app, M::POST, PUBLICATIONS, &direct, direct_content, 403).await;
    expect(&app, M::POST, &recover, &machine, Value::Null, 403).await;

    let mut policy_revision = 3;
    let record_path = format!("{PROBLEMS}/{draft_id}");
    let mut new_content = fixture("Unpublished machine draft");
    new_content["statementSlug"] = json!("UnpublishedMachineDraft");
    for (action, method, path, body, status) in [
        (
            "problem.read",
            M::GET,
            record_path.as_str(),
            Value::Null,
            200,
        ),
        ("problem.edit", M::POST, PROBLEMS, new_content, 201),
    ] {
        let scoped = service_token(action);
        expect(&app, method.clone(), path, &scoped, body.clone(), 403).await;
        let mut grant = edit(policy_revision, json!([SERVICE_SUBJECT]));
        grant["action"] = json!(action);
        expect(&app, M::PUT, PERMISSIONS, &admin, grant.clone(), 200).await;
        expect(&app, method.clone(), path, &machine, body.clone(), 403).await;
        let result = expect(&app, method.clone(), path, &scoped, body.clone(), status).await;
        if action == "problem.read" {
            assert_eq!(result["id"], draft_id);
        } else {
            assert_eq!(result["content"]["title"], body["title"]);
            let mut updated = body.clone();
            updated["title"] = json!("Saved machine draft");
            let save_path = format!("{PROBLEMS}/{}", result["id"].as_str().unwrap());
            let saved = expect(
                &app,
                M::PUT,
                &save_path,
                &scoped,
                json!({"revision":result["revision"], "content":updated}),
                200,
            )
            .await;
            assert_eq!(saved["content"]["title"], "Saved machine draft");
        }
        policy_revision += 1;
        grant["revision"] = json!(policy_revision);
        grant["serviceAccountSubjects"] = json!([]);
        expect(&app, M::PUT, PERMISSIONS, &admin, grant, 200).await;
        expect(&app, method, path, &scoped, body, 403).await;
        policy_revision += 1;
    }
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn publisher_rejects_proxy_credentials_that_do_not_prove_the_current_admin() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let role = Arc::new(Mutex::new("admin"));
    let calls = Arc::new(AtomicUsize::new(0));
    let upstream = MockServer::start(
        Router::new()
            .route("/keys", get(jwks))
            .route(
                "/oauth/introspect",
                post(|Form(form): Form<HashMap<String, String>>| async move {
                    assert_eq!(form["token"], "browser-token");
                    Json(json!({
                        "active": true, "token_type": "access", "sub": "browser-admin", "client_id": "client",
                        "iss": "https://issuer.test", "exp": now() + 600,
                        "roles": ["publisher"], "groups": ["reviewers", "referees"],
                        "permissions": ["draft.write"]
                    }))
                }),
            )
            .route(
                "/api/v1/users/me/authorization",
                get(|h: HeaderMap| async move {
                    let (id, active) = match h["authorization"].to_str().unwrap() {
                        "Bearer delegated" => ("agent-user", true),
                        "Bearer second-agent" => ("second-user", true),
                        "Bearer other-subject" => ("browser-admin", true),
                        "Bearer inactive" => ("agent-user", false),
                        "Bearer expired" => return StatusCode::UNAUTHORIZED.into_response(),
                        "Bearer missing-scope" => return StatusCode::FORBIDDEN.into_response(),
                        _ => panic!("unexpected account lookup"),
                    };
                    Json(json!({"id": id, "is_active": active})).into_response()
                }),
            )
            .route(
                "/oauth/userinfo",
                get(|h: HeaderMap| async move {
                    let sub = match h["authorization"].to_str().unwrap() {
                        "Bearer forwarded" => "agent-user",
                        "Bearer browser-token" => "browser-admin",
                        _ => panic!("unexpected userinfo lookup"),
                    };
                    Json(json!({"sub": sub}))
                }),
            )
            .route(
                "/api/v1/orgs/publisher/authorization",
                get({
                    let role = role.clone();
                    move |h: HeaderMap| {
                        let role = *role.lock().unwrap();
                        async move {
                            let (id, role) = match h["authorization"].to_str().unwrap() {
                                "Bearer delegated" if role == "removed" => {
                                    return StatusCode::NOT_FOUND.into_response();
                                }
                                "Bearer delegated" if role == "unavailable" => {
                                    return StatusCode::BAD_GATEWAY.into_response();
                                }
                                "Bearer delegated" if role == "other-org" => ("other", "admin"),
                                "Bearer delegated" | "Bearer second-agent" => ("publisher", role),
                                "Bearer forwarded" | "Bearer browser-token" => {
                                    ("publisher", "admin")
                                }
                                _ => panic!("unexpected organization lookup"),
                            };
                            Json(json!({"id": id, "your_role": role})).into_response()
                        }
                    }
                }),
            )
            .layer(axum::middleware::map_request({
                let calls = calls.clone();
                move |request: Request<Body>| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    async move { request }
                }
            })),
    )
    .await;
    let mut env = settings();
    enable_proxy(&mut env);
    env.insert("L4H_PUBLISHER_ORG_ID".into(), "publisher".into());
    env.insert(
        "MONGODB_URI".into(),
        std::env::var("TEST_MONGODB_URI").unwrap(),
    );
    env.insert(
        "MONGODB_DATABASE".into(),
        format!("rust_publisher_auth_{}", ObjectId::new()),
    );
    let mut app = Application::new(publisher_defaults(), &env).await.unwrap();
    let state = Arc::get_mut(&mut app).unwrap();
    state.org_base = upstream.url.clone();
    state
        .identity
        .test_key_url(upstream.url.join("keys").unwrap());
    let b = app.browser.as_ref().unwrap();
    assert!(b
        .provider
        .set(Provider {
            issuer: "https://issuer.test".into(),
            authorization_endpoint: Url::parse("https://issuer.test/authorize").unwrap(),
            token_endpoint: upstream.url.join("token").unwrap(),
            jwks_uri: upstream.url.join("keys").unwrap(),
            introspection_endpoint: Some(
                upstream.url.join("oauth/introspect").unwrap().to_string()
            ),
        })
        .is_ok());
    let expires = now() + 600;
    app.store
        .grants()
        .await
        .unwrap()
        .insert_one(doc! {
            "_id": "browser-grant", "subject": "browser-admin",
            "ciphertext": b.seal("grant:browser-admin:browser-grant", "browser-token", expires),
            "expiresAt": DateTime::from_millis(expires as i64 * 1000)
        })
        .await
        .unwrap();
    let browser_headers = browser(&app, "browser-admin", Some("browser-grant".into()));
    expect(&app, M::GET, PROBLEMS, &browser_headers, Value::Null, 200).await;

    let denied = [
        (M::GET, PROBLEMS.to_owned()),
        (M::POST, PROBLEMS.to_owned()),
        (M::GET, format!("{PROBLEMS}/000000000000000000000001")),
        (M::PUT, format!("{PROBLEMS}/000000000000000000000001")),
        (
            M::POST,
            format!("{PROBLEMS}/000000000000000000000001/publish"),
        ),
        (
            M::POST,
            format!("{PROBLEMS}/000000000000000000000001/recover"),
        ),
        (
            M::PATCH,
            format!("{PROBLEMS}/000000000000000000000001/metadata"),
        ),
        (M::POST, PROOF_REPLAY.to_owned()),
    ];
    for non_admin in ["member", "viewer", "removed"] {
        *role.lock().unwrap() = non_admin;
        for (method, path) in &denied {
            let mut h = browser_headers.clone();
            h.extend(agent("agent-user", Some("delegated")));
            h.insert("authorization", "Bearer browser-token".parse().unwrap());
            expect(&app, method.clone(), path, &h, json!({}), 403).await;
        }
    }
    // A role grant through the browser editor applies to the signed proxy only
    // for this operation, and restoring the default revokes it on the next call.
    *role.lock().unwrap() = "member";
    let policy_path = "/api/v1/admin/permissions";
    let mut edit = json!({"organizationId":"publisher", "subject":"browser-admin",
        "revision":0, "action":"problem.read", "roles":null,"agentRoles":["member"]});
    let policy = expect(
        &app,
        M::PUT,
        policy_path,
        &browser_headers,
        edit.clone(),
        200,
    )
    .await;
    let h = agent("agent-user", Some("delegated"));
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 200).await;
    let h = agent("agent-user", Some("delegated"));
    expect(&app, M::POST, PROBLEMS, &h, fixture("Denied"), 403).await;
    edit["revision"] = policy["revision"].clone();
    edit["agentRoles"] = Value::Null;
    expect(&app, M::PUT, policy_path, &browser_headers, edit, 200).await;
    let h = agent("agent-user", Some("delegated"));
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 403).await;
    for bad_role in ["other-org", "unavailable"] {
        *role.lock().unwrap() = bad_role;
        let h = agent("agent-user", Some("delegated"));
        expect(&app, M::GET, PROBLEMS, &h, Value::Null, 503).await;
    }
    *role.lock().unwrap() = "admin";
    for token in [
        None,
        Some("other-subject"),
        Some("inactive"),
        Some("expired"),
        Some("missing-scope"),
        Some("bad token"),
    ] {
        let mut h = browser_headers.clone();
        h.extend(agent("agent-user", token));
        expect(&app, M::POST, PROBLEMS, &h, fixture("Denied"), 401).await;
    }
    let mut h = browser_headers.clone();
    h.insert("authorization", "Bearer browser-token".parse().unwrap());
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 401).await;
    h.remove("authorization");
    h.insert("x-nyxid-delegation-token", "delegated".parse().unwrap());
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 401).await;
    h.insert("x-nyxid-identity-token", "forged".parse().unwrap());
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 401).await;
    h.extend(agent("agent-user", Some("delegated")));
    h.append("x-nyxid-delegation-token", "other-subject".parse().unwrap());
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 401).await;
    let mut h = agent("agent-user", Some("other-subject"));
    h.insert("authorization", "Bearer forwarded".parse().unwrap());
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 401).await;
    let mut h = agent("agent-user", None);
    h.insert("authorization", "Bearer browser-token".parse().unwrap());
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 401).await;
    let mut h = agent("agent-user", Some("delegated"));
    h.insert("x-chrono-expected-subject", "agent-user".parse().unwrap());
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 409).await;

    let mut h = agent("agent-user", None);
    h.insert("authorization", "Bearer forwarded".parse().unwrap());
    expect(&app, M::GET, PROBLEMS, &h, Value::Null, 200).await;
    let h = agent("agent-user", Some("delegated"));
    assert_eq!(
        expect(&app, M::GET, PROBLEMS, &h, Value::Null, 200).await,
        json!({"problems": [], "nextCursor": null})
    );
    expect(&app, M::POST, PROBLEMS, &h, fixture("Replay"), 401).await;
    let h = agent("agent-user", Some("delegated"));
    expect(&app, M::POST, PROOF_REPLAY, &h, Value::Null, 404).await;
    for retired in ["1", "L4H-000001"] {
        let h = agent("agent-user", Some("delegated"));
        let path = format!("{PROBLEMS}/{retired}/proof-attempts/2/1/replay");
        let result = expect(&app, M::POST, &path, &h, Value::Null, 400).await;
        assert_eq!(result["error"], "invalid_proof_attempt");
    }
    let h = agent("agent-user", Some("delegated"));
    assert_eq!(
        expect(
            &app,
            M::GET,
            "/api/v1/discussions/context",
            &h,
            Value::Null,
            200
        )
        .await["organizationsError"],
        "organization_unavailable"
    );

    // A warm delegated read uses the existing active-account and membership lookups.
    let before = calls.load(Ordering::Relaxed);
    expect(
        &app,
        M::GET,
        PROBLEMS,
        &agent("agent-user", Some("delegated")),
        Value::Null,
        200,
    )
    .await;
    let ordinary_read = calls.load(Ordering::Relaxed) - before;
    assert_eq!(ordinary_read, 2);

    // The editor can set each of the four publishing conditions independently.
    let mut revision = expect(
        &app,
        M::GET,
        policy_path,
        &browser_headers,
        Value::Null,
        200,
    )
    .await["revision"]
        .clone();
    let choices = expect(
        &app,
        M::GET,
        "/api/v1/admin/permissions/claim-options",
        &browser_headers,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(choices["subject"], "browser-admin");
    assert_eq!(choices["organizationId"], "publisher");
    for (action, claim, value) in [
        ("problem.read", "groups", "reviewers"),
        ("problem.edit", "permissions", "draft.write"),
        ("problem.publish", "roles", "publisher"),
        ("proof.review", "groups", "referees"),
    ] {
        assert!(choices[claim].as_array().unwrap().contains(&json!(value)));
        let result = expect(
            &app,
            M::PUT,
            policy_path,
            &browser_headers,
            json!({"organizationId":"publisher", "subject":"browser-admin", "revision":revision,
                "action":action,"roles":null,"proxyCondition":{"claim":claim,"value":value}}),
            200,
        )
        .await;
        revision = result["revision"].clone();
        let action = result["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == action)
            .unwrap();
        assert_eq!(
            action["proxyCondition"],
            json!({"claim":claim,"value":value})
        );
    }

    let reader = || {
        agent_with_claims(
            "agent-user",
            Some("delegated"),
            json!({"groups":["reviewers"]}),
        )
    };
    for headers in [reader(), reader()] {
        let start = calls.load(Ordering::Relaxed);
        expect(&app, M::GET, PROBLEMS, &headers, Value::Null, 200).await;
        assert_eq!(calls.load(Ordering::Relaxed) - start, ordinary_read);
    }
    let other = agent_with_claims(
        "second-user",
        Some("second-agent"),
        json!({"groups":["writers"]}),
    );
    expect(&app, M::GET, PROBLEMS, &other, Value::Null, 403).await;
    let mut missing = agent("agent-user", Some("delegated"));
    missing.insert("x-nyxid-groups", "reviewers".parse().unwrap());
    expect(&app, M::GET, PROBLEMS, &missing, Value::Null, 403).await;
    expect(&app, M::GET, PROBLEMS, &browser_headers, Value::Null, 200).await;

    // Draft editors must belong to either writing group and have draft.write.
    // Other actions retain the original single-field rules above.
    let edit_groups = json!({
        "groups": ["editors", "on-call"],
        "permissions": ["draft.write"]
    });
    let updated = expect(
        &app,
        M::PUT,
        policy_path,
        &browser_headers,
        json!({"organizationId":"publisher", "subject":"browser-admin","revision":revision,
            "action":"problem.edit","roles":null,"proxyCondition":edit_groups}),
        200,
    )
    .await;
    revision = updated["revision"].clone();
    let draft_agent = |claims| agent_with_claims("agent-user", Some("delegated"), claims);
    for claims in [
        json!({"groups":["reviewers"], "permissions":["draft.write"]}),
        json!({"groups":["editors"], "permissions":["draft.read"]}),
        json!({"permissions":["draft.write"]}),
    ] {
        expect(
            &app,
            M::POST,
            PROBLEMS,
            &draft_agent(claims),
            fixture("Refused"),
            403,
        )
        .await;
    }
    let list = expect(&app, M::GET, PROBLEMS, &reader(), Value::Null, 200).await;
    assert_eq!(list["problems"], json!([]));
    let write = || draft_agent(json!({"groups":["editors"], "permissions":["draft.write"]}));
    let draft = expect(&app, M::POST, PROBLEMS, &write(), fixture("Accepted"), 201).await;
    let before = calls.load(Ordering::Relaxed);
    expect(
        &app,
        M::POST,
        PROBLEMS,
        &draft_agent(json!({"groups":["on-call"], "permissions":["draft.write"]})),
        fixture("On call"),
        201,
    )
    .await;
    assert_eq!(calls.load(Ordering::Relaxed) - before, ordinary_read);
    expect(
        &app,
        M::POST,
        PROBLEMS,
        &browser_headers,
        fixture("Browser editor"),
        201,
    )
    .await;
    // Queue membership and job permissions are independent signed attributes.
    let paths = json!({"anyOf":[
        {"groups":["editors"], "permissions":["draft.write"]},
        {"groups":["on-call"], "permissions":["release.approve"]}
    ]});
    let updated = expect(
        &app,
        M::PUT,
        policy_path,
        &browser_headers,
        json!({"organizationId":"publisher", "subject":"browser-admin","revision":revision,
            "action":"problem.edit","roles":null,"proxyCondition":paths}),
        200,
    )
    .await;
    revision = updated["revision"].clone();
    let before = expect(&app, M::GET, PROBLEMS, &reader(), Value::Null, 200).await;
    for (group, permission) in [("editors", "release.approve"), ("on-call", "draft.write")] {
        let claims = json!({"groups":[group],"permissions":[permission]});
        expect(
            &app,
            M::POST,
            PROBLEMS,
            &draft_agent(claims),
            fixture("Crossed"),
            403,
        )
        .await;
    }
    *role.lock().unwrap() = "viewer";
    expect(&app, M::POST, PROBLEMS, &write(), fixture("Revoked"), 403).await;
    *role.lock().unwrap() = "admin";
    assert_eq!(
        expect(&app, M::GET, PROBLEMS, &reader(), Value::Null, 200).await,
        before
    );
    let on_call = || {
        agent_with_claims(
            "second-user",
            Some("second-agent"),
            json!({"groups":["on-call"],"permissions":["release.approve"]}),
        )
    };
    let before = calls.load(Ordering::Relaxed);
    let saved = expect(
        &app,
        M::POST,
        PROBLEMS,
        &on_call(),
        fixture("On-call approval"),
        201,
    )
    .await;
    assert_eq!(calls.load(Ordering::Relaxed) - before, ordinary_read);
    let doc = format!("{PROBLEMS}/{}", saved["id"].as_str().unwrap());
    let update = json!({"revision":saved["revision"],"content":fixture("Edited")});
    let edited = expect(&app, M::PUT, &doc, &write(), update.clone(), 200).await;
    expect(&app, M::PUT, &doc, &on_call(), update, 409).await;
    let after_conflict = expect(&app, M::GET, &doc, &reader(), Value::Null, 200).await;
    assert_eq!(after_conflict["revision"], edited["revision"]);
    assert_eq!(after_conflict["content"]["title"], "Edited");

    let path = format!("{PROBLEMS}/{}/publish", draft["id"].as_str().unwrap());
    expect(&app, M::POST, &path, &write(), json!({"revision":1}), 403).await;
    expect(&app, M::POST, PROOF_REPLAY, &reader(), Value::Null, 403).await;
    let referee = agent_with_claims(
        "agent-user",
        Some("delegated"),
        json!({"groups":["referees"]}),
    );
    expect(&app, M::POST, PROOF_REPLAY, &referee, Value::Null, 404).await;
    let removed = expect(
        &app,
        M::PUT,
        policy_path,
        &browser_headers,
        json!({
            "organizationId":"publisher", "subject":"browser-admin", "revision":revision,
            "action":"problem.edit", "roles":null, "proxyCondition":null
        }),
        200,
    )
    .await;
    assert!(removed["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "problem.edit")
        .unwrap()["proxyCondition"]
        .is_null());
    expect(
        &app,
        M::POST,
        PROBLEMS,
        &reader(),
        fixture("After clearing"),
        201,
    )
    .await;
    expect(&app, M::POST, &path, &reader(), json!({"revision":1}), 403).await;
    *role.lock().unwrap() = "viewer";
    expect(&app, M::POST, PROBLEMS, &write(), fixture("Revoked"), 403).await;
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn proof_merge_reconciles_the_original_request_without_sending_it_twice() {
    check_merge_recovery(false, None).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn concurrent_recovery_claims_an_aged_merge_lock_once() {
    check_merge_recovery(true, None).await;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CommitReadCase {
    SameCommit,
    DifferentCommit,
    WrongLandedTree,
    WrongLandedParents,
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn proof_merge_reads_each_immutable_commit_once_and_verifies_landing() {
    for case in [
        CommitReadCase::SameCommit,
        CommitReadCase::DifferentCommit,
        CommitReadCase::WrongLandedTree,
        CommitReadCase::WrongLandedParents,
    ] {
        check_merge_recovery(false, Some(case)).await;
    }
}

async fn check_merge_recovery(retry_aged_lock: bool, case: Option<CommitReadCase>) {
    use mongodb::bson::{spec::BinarySubtype, Binary, Document};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::Barrier;

    const ID: &str = "L4H-20261201-235959-CDEF-AddZero";
    const SLUG: &str = "lean4human/L4H-20261201-235959-CDEF-AddZero";
    const BASE: &str = "1111111111111111111111111111111111111111";
    const HEAD: &str = "2222222222222222222222222222222222222222";
    const TEST_MERGE: &str = "3333333333333333333333333333333333333333";
    const LANDED: &str = "4444444444444444444444444444444444444444";
    const TREE: &str = "5555555555555555555555555555555555555555";
    const DIGEST: &str = "1234123412341234123412341234123412341234123412341234123412341234";

    let landed = Arc::new(AtomicBool::new(false));
    let writes = Arc::new(AtomicUsize::new(0));
    let pull_reads = Arc::new(AtomicUsize::new(0));
    let object_reads = Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new()));
    let landed_sha = if case == Some(CommitReadCase::SameCommit) {
        TEST_MERGE
    } else {
        LANDED
    };
    let read_barriers = Arc::new(std::sync::Mutex::new(Vec::<Arc<Barrier>>::new()));
    let provider = MockServer::start(Router::new().route("/keys", get(jwks)).fallback({
        let (landed, writes) = (landed.clone(), writes.clone());
        let object_reads = object_reads.clone();
        let pull_reads = pull_reads.clone();
        let read_barriers = read_barriers.clone();
        move |request: axum::extract::Request| async move {
            let path = request.uri().path();
            let method = request.method().clone();
            if path == "/api/v1/orgs/publisher/authorization" {
                assert_eq!(request.headers()["authorization"], "Bearer browser-token");
                return Json(json!({"id":"publisher","your_role":"admin"})).into_response();
            }
            if path == "/oauth/userinfo" {
                let subject = if request.headers()["authorization"] == "Bearer browser-token" {
                    "browser-admin"
                } else {
                    SERVICE_SUBJECT
                };
                return Json(json!({"sub":subject})).into_response();
            }
            if path == format!("/api/v1/admin/service-accounts/{SERVICE_SUBJECT}") {
                assert_eq!(request.headers()["authorization"], "Bearer browser-token");
                return Json(json!({"id":SERVICE_SUBJECT,"owner_id":"publisher","purpose":"general","is_active":true})).into_response();
            }
            if path == "/app/installations/20/access_tokens" {
                assert_eq!(method, M::POST);
                let input: Value = serde_json::from_slice(
                    &to_bytes(request.into_body(), 4096).await.unwrap(),
                ).unwrap();
                assert_eq!(input["repository_ids"], json!([7]));
                let tokens = [
                    (json!({"administration":"write"}), "admin"),
                    (json!({"statuses":"write"}), "status"),
                    (json!({"contents":"write"}), "merge"),
                    (json!({"actions":"read","checks":"read","contents":"read","pull_requests":"read"}), "read"),
                ];
                let (_, token) = tokens.into_iter().find(|(permissions, _)| {
                    input["permissions"] == *permissions
                }).unwrap();
                return (StatusCode::CREATED, Json(json!({"token":token}))).into_response();
            }
            let prefix = format!("/repos/{SLUG}");
            let relative = path.strip_prefix(&prefix).expect("topic path");
            if relative == format!("/statuses/{HEAD}") {
                assert_eq!(method, M::POST);
                assert_eq!(request.headers()["authorization"], "Bearer status");
                let status: Value = serde_json::from_slice(
                    &to_bytes(request.into_body(), 4096).await.unwrap(),
                ).unwrap();
                assert_eq!(status["state"], "success");
                return StatusCode::CREATED.into_response();
            }
            if relative == "/pulls/4/merge" {
                assert_eq!(method, M::PUT);
                assert_eq!(request.headers()["authorization"], "Bearer merge");
                let input: Value = serde_json::from_slice(
                    &to_bytes(request.into_body(), 4096).await.unwrap(),
                ).unwrap();
                assert_eq!(input, json!({"sha":HEAD,"merge_method":"merge"}));
                writes.fetch_add(1, Ordering::Relaxed);
                if case.is_some() {
                    landed.store(true, Ordering::Relaxed);
                    return Json(json!({"merged": true, "sha": landed_sha})).into_response();
                }
                return StatusCode::BAD_GATEWAY.into_response();
            }
            assert_eq!(method, M::GET);
            assert_eq!(
                request.headers()["authorization"],
                if relative.starts_with("/rulesets") { "Bearer admin" } else { "Bearer read" }
            );
            if relative == "/pulls/4" {
                pull_reads.fetch_add(1, Ordering::Relaxed);
                let barrier = read_barriers.lock().unwrap().pop();
                if let Some(barrier) = barrier { barrier.wait().await; }
            }
            if relative.starts_with("/git/commits/") || relative.starts_with("/compare/") {
                *object_reads.lock().unwrap().entry(relative.to_owned()).or_insert(0_usize) += 1;
            }
            let done = landed.load(Ordering::Relaxed);
            let proof_rules = [
                json!({"type":"deletion"}),
                json!({"type":"non_fast_forward"}),
                json!({"type":"pull_request","parameters":{
                    "required_approving_review_count":0,"dismiss_stale_reviews_on_push":false,
                    "require_code_owner_review":false,"require_last_push_approval":false,
                    "required_review_thread_resolution":false,"allowed_merge_methods":["merge"]
                }}),
                json!({"type":"required_status_checks","parameters":{
                    "strict_required_status_checks_policy":true,"do_not_enforce_on_create":false,
                    "required_status_checks":[{"context":"Lean4Human proof-only merge","integration_id":10}]
                }}),
            ];
            let update_rule = json!({"type":"update","parameters":{"update_allows_fetch_and_merge":false}});
            let proof_name = "Lean4Human proof-only main";
            let update_name = "Lean4Human App-only topic merges";
            let main_only = json!({"ref_name":{"include":["refs/heads/main"],"exclude":[]}});
            let result = match relative {
                "" => json!({"full_name":SLUG,"id":7,"default_branch":"main","private":false}),
                "/branches/main" => json!({"name":"main","protected":true,"commit":{"sha":if done { landed_sha } else { BASE }}}),
                "/pulls/4" => json!({
                    "id":44,"number":4,"user":{"id":123},"state":if done { "closed" } else {"open"},
                    "merged":done,"mergeable":!done,"merge_commit_sha":if done { landed_sha } else { TEST_MERGE },
                    "base":{"repo":{"id":7},"ref":"main","sha":BASE},
                    "head":{"repo":{"id":8},"ref":"proof","sha":HEAD}
                }),
                "/rulesets" => json!([{"id":11,"name":proof_name},{"id":12,"name":update_name}]),
                "/rulesets/11" => json!({"id":11,"name":proof_name,"target":"branch","enforcement":"active",
                    "bypass_actors":[],"conditions":main_only,"rules":proof_rules}),
                "/rulesets/12" => json!({"id":12,"name":update_name,"target":"branch","enforcement":"active",
                    "bypass_actors":[{"actor_id":10,"actor_type":"Integration","bypass_mode":"pull_request"}],
                    "conditions":main_only,"rules":[update_rule]}),
                "/rules/branches/main" => {
                    let mut rules = proof_rules.to_vec();
                    for rule in &mut rules { rule["ruleset_id"] = json!(11); }
                    let mut update = update_rule;
                    update["ruleset_id"] = json!(12);
                    rules.push(update);
                    json!(rules)
                }
                path if path == format!("/git/commits/{HEAD}") => {
                    let mut head = json!({"sha":HEAD,"tree":{"sha":TREE}});
                    match case {
                        Some(CommitReadCase::SameCommit) => head["parents"] = json!([{"sha":BASE}]),
                        Some(CommitReadCase::DifferentCommit) => head["parents"] = json!([{"sha":TREE}]),
                        _ => {}
                    }
                    head
                }
                path if path == format!("/git/commits/{TEST_MERGE}") => json!({"sha":TEST_MERGE,"tree":{"sha":TREE},"parents":[{"sha":BASE},{"sha":HEAD}]}),
                path if path == format!("/git/commits/{LANDED}") => json!({
                    "sha":LANDED,
                    "tree":{"sha":if case == Some(CommitReadCase::WrongLandedTree) { HEAD } else { TREE }},
                    "parents":[{"sha":BASE},{"sha":if case == Some(CommitReadCase::WrongLandedParents) { TREE } else { HEAD }}]
                }),
                path if path == format!("/compare/{BASE}...{HEAD}") => json!({"base_commit":{"sha":BASE},"merge_base_commit":{"sha":BASE}}),
                _ => panic!("unexpected endpoint {relative}"),
            };
            Json(result).into_response()
        }
    })).await;

    let mut env = settings();
    env.extend(crate::provisioning::tests::settings());
    env.insert("L4H_PUBLISHER_ORG_ID".into(), "publisher".into());
    env.insert(
        "MONGODB_URI".into(),
        std::env::var("TEST_MONGODB_URI").unwrap(),
    );
    env.insert(
        "MONGODB_DATABASE".into(),
        format!("rust_proof_merge_{}", ObjectId::new()),
    );
    let mut app = Application::new(publisher_defaults(), &env).await.unwrap();
    let state = Arc::get_mut(&mut app).unwrap();
    state.org_base = provider.url.clone();
    state
        .problem_provisioner
        .set_test_origin(provider.url.clone());
    let config = app.browser.as_ref().unwrap();
    assert!(config
        .provider
        .set(Provider {
            issuer: ISSUER.into(),
            authorization_endpoint: provider.url.join("authorize").unwrap(),
            token_endpoint: provider.url.join("token").unwrap(),
            jwks_uri: provider.url.join("keys").unwrap(),
            introspection_endpoint: None,
        })
        .is_ok());
    let expires = now() + 600;
    app.store.grants().await.unwrap().insert_one(doc! {
        "_id": "browser-grant", "subject": "browser-admin",
        "ciphertext": config.seal("grant:browser-admin:browser-grant", "browser-token", expires),
        "expiresAt": DateTime::from_millis(expires as i64 * 1000)
    }).await.unwrap();
    let headers = browser(&app, "browser-admin", Some("browser-grant".into()));
    let problems = app.store.db.collection::<Document>("proofProblems");
    let problem = ObjectId::new();
    problems.insert_one(doc! {
        "_id": problem,"problemId":ID,"stage":"ready",
        "repository":{"id":"7","installationId":"20","url":format!("https://github.com/{SLUG}")},
        "target":{"id":"add-zero","digest":DIGEST,"baselineSha":BASE}
    }).await.unwrap();
    let archive = b"already verified original archive";
    let artifact_digest = format!(
        "sha256:{}",
        ring::digest::digest(&ring::digest::SHA256, archive)
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let inbox = app.store.proof_attempts().await.unwrap();
    for run in [2, 3] {
        inbox.insert_one(doc! {
            "_id":format!("20:7:{run}:1"),"problemId":ID,
            "installationId":"20","repositoryId":"7","targetId":"add-zero",
            "targetDigest":DIGEST,"baselineSha":BASE,"runId":run.to_string(),"runAttempt":1_i64,
            "verifiedReceipt":{
                "archive": Binary { subtype: BinarySubtype::Generic, bytes: archive.to_vec() },
                "citation": {
                    "verdict":"proved","proofSha":HEAD,"runId":run.to_string(),"runAttempt":1_i64,
                    "pullRequestNumber":"4","receiptEvidence":{"artifactDigest":&artifact_digest},
                    "topicProof":{"pullId":"44","headRepository":"8","headBranch":"proof","authorId":"123","baseSha":BASE}
                }
            }
        }).await.unwrap();
    }
    let grant = |revision, subjects| {
        json!({"organizationId":"publisher","subject":"browser-admin",
        "revision":revision,"action":"proof.review","roles":null,"serviceAccountSubjects":subjects})
    };
    let reviewer = service_token("proof.review");
    expect(&app, M::POST, PROOF_REPLAY, &reviewer, Value::Null, 403).await;
    expect(
        &app,
        M::PUT,
        PERMISSIONS,
        &headers,
        grant(0, json!([SERVICE_SUBJECT])),
        200,
    )
    .await;
    expect(
        &app,
        M::POST,
        PROOF_REPLAY,
        &service_token("problem.publish"),
        Value::Null,
        403,
    )
    .await;
    let send = |run: u32, extra: Option<(&str, Value)>| {
        let mut data = json!({"agentDisclosure":{"agents":[{"tool":"test","model":"fixture-v1","role":"reconcile the verified merge"}]}});
        if let Some((key, value)) = extra {
            data[key] = value;
        }
        let body = Body::from(data.to_string());
        let app = app.clone();
        let headers = reviewer.clone();
        async move {
            let mut request = Request::post(format!(
                "/api/v1/admin/problems/{ID}/proof-attempts/{run}/1/merge"
            ))
            .body(body)
            .unwrap();
            request.headers_mut().extend(headers);
            let response = router(app).await.unwrap().oneshot(request).await.unwrap();
            let (parts, body) = response.into_parts();
            let data: Value = serde_json::from_slice(&to_bytes(body, 4096).await.unwrap()).unwrap();
            (parts.status, data)
        }
    };
    assert_eq!(
        send(2, Some(("unexpected", json!(true)))).await.0,
        StatusCode::BAD_REQUEST
    );
    // Deliver an archived CI success to the ordinary worker. GitHub loses
    // the merge response. An administrator can reconcile it without a second PUT.
    let winner = doc! {"_id":"20:7:2:1"};
    inbox.update_one(winner.clone(), doc! {"$set":{
        "workflowId":"9", "receiptDueAt":DateTime::now(),
        "verifiedReceipt.citation.receiptEvidence.workflowKind":"protected_default_branch",
        "verifiedReceipt.citation.receiptEvidence.workflowRevision":BASE,
        "verifiedReceipt.citation.receiptEvidence.checkerRevision":crate::provisioning::CHECKER,
        "verifiedReceipt.citation.receiptEvidence.checkSuiteNodeId":"CS_winner",
        "verifiedReceipt.citation.receiptEvidence.artifactId":"7",
        "verifiedReceipt.citation.receiptEvidence.inputDigest":DIGEST,
        "verifiedReceipt.citation.receiptEvidence.kernelLogSha256":DIGEST
    }}).await.unwrap();
    if let Some(case) = case {
        let expected = match case {
            CommitReadCase::SameCommit | CommitReadCase::DifferentCommit => {
                (StatusCode::OK, json!({"mergeCommitSha":landed_sha}))
            }
            CommitReadCase::WrongLandedTree | CommitReadCase::WrongLandedParents => (
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error":"proof_merge_outcome_unknown"}),
            ),
        };
        assert_eq!(send(2, None).await, expected, "{case:?}");
        {
            let reads = object_reads.lock().unwrap();
            let count = |path: String| reads.get(&path).copied().unwrap_or_default();
            assert_eq!(count(format!("/git/commits/{HEAD}")), 1, "{case:?}");
            assert_eq!(count(format!("/git/commits/{TEST_MERGE}")), 1, "{case:?}");
            let different = usize::from(case != CommitReadCase::SameCommit);
            assert_eq!(
                count(format!("/git/commits/{LANDED}")),
                different,
                "{case:?}"
            );
            assert_eq!(
                count(format!("/compare/{BASE}...{HEAD}")),
                different,
                "{case:?}"
            );
        }
        app.store.db.drop().await.unwrap();
        return;
    }
    assert_eq!(crate::proofs::process_pending(&app).await.unwrap(), 1);
    assert_eq!(writes.load(Ordering::Relaxed), 1);
    // Initial state, candidate recheck, guarded write precondition, then uncertain-write readback.
    assert_eq!(pull_reads.load(Ordering::Relaxed), 4);
    assert_eq!(send(3, None).await.0, StatusCode::CONFLICT);
    assert_eq!(send(2, None).await.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(writes.load(Ordering::Relaxed), 1);

    let expected_writes = if retry_aged_lock {
        let old_id = ObjectId::from_bytes([0; 12]);
        let aged = problems
            .update_one(
                doc! {"_id": problem, "proofMerge.attemptKey": "20:7:2:1"},
                doc! {"$set": {"proofMerge.id": old_id}},
            )
            .await
            .unwrap();
        assert_eq!(aged.modified_count, 1);

        // The first PR read follows the database snapshot. Both requests must
        // observe the same old lock before either can claim it.
        let recovery_barrier = Arc::new(Barrier::new(2));
        *read_barriers.lock().unwrap() = vec![Arc::clone(&recovery_barrier), recovery_barrier];
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            tokio::join!(send(2, None), send(2, None))
        })
        .await
        .expect("both recovery requests finished");
        let mut responses = [first, second];
        responses.sort_by_key(|(status, _)| status.as_u16());
        assert_eq!(responses[0].0, StatusCode::CONFLICT);
        assert_eq!(responses[0].1["error"], "proof_merge_in_progress");
        assert_eq!(responses[1].0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(responses[1].1["error"], "proof_merge_outcome_unknown");
        let row = problems
            .find_one(doc! {"_id": problem})
            .await
            .unwrap()
            .unwrap();
        let lock = row.get_document("proofMerge").unwrap();
        assert_ne!(lock.get_object_id("id").unwrap(), old_id);
        assert!(lock.get_datetime("replayedAt").is_ok());
        assert_eq!(send(2, None).await.0, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(writes.load(Ordering::Relaxed), 2);
        2
    } else {
        1
    };
    object_reads.lock().unwrap().clear();
    landed.store(true, Ordering::Relaxed);
    inbox
        .update_one(
            winner.clone(),
            doc! {"$set":{"receiptDueAt":DateTime::now()}},
        )
        .await
        .unwrap();
    assert_eq!(crate::proofs::process_pending(&app).await.unwrap(), 1);
    {
        let reads = object_reads.lock().unwrap();
        assert_eq!(reads.get(&format!("/git/commits/{HEAD}")), Some(&1));
        assert_eq!(reads.get(&format!("/git/commits/{LANDED}")), Some(&1));
    }
    let recovered = inbox.find_one(winner).await.unwrap().unwrap();
    assert_eq!(recovered.get_str("mergeCommitSha").unwrap(), LANDED);
    assert_eq!(recovered.get_str("mergeStatus").unwrap(), "success");
    for _ in 0..2 {
        assert_eq!(
            send(2, None).await,
            (StatusCode::OK, json!({"mergeCommitSha":LANDED}))
        );
    }
    assert_eq!(writes.load(Ordering::Relaxed), expected_writes);
    let row = problems
        .find_one(doc! {"_id":problem})
        .await
        .unwrap()
        .unwrap();
    assert!(!row.contains_key("proofMerge"));
    let replay = expect(&app, M::POST, PROOF_REPLAY, &reviewer, Value::Null, 200).await;
    assert_eq!(replay["status"], "proved");
    expect(
        &app,
        M::PUT,
        PERMISSIONS,
        &headers,
        grant(1, json!([])),
        200,
    )
    .await;
    expect(&app, M::POST, PROOF_REPLAY, &reviewer, Value::Null, 403).await;
    assert_eq!(send(2, None).await.0, StatusCode::FORBIDDEN);
    app.store.db.drop().await.unwrap();
}
