use super::*;

const ID: &str = "a8733106-4200-4c69-84a8-123456789012";
const ROUTE: &str = "/api/v1/account/agent-disclosures/a8733106-4200-4c69-84a8-123456789012";
const DISCOVERY: &str = "/api/v1/account/agent-disclosures/{id}";

fn edit(revision: i64, role: &str) -> Value {
    json!({"expectedRevision": revision, "area":"paper-review", "reference":"private round / item 2",
        "agents":[{"tool":"agent A","model":"unknown","role":role},{"tool":"agent B","model":"runtime alias","role":"read a cited proof"}]})
}

#[tokio::test]
async fn agent_disclosure_discovery_and_input_boundaries() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let user = browser(&app, "alice", None);
    for url in ["/api/openapi.json", "/api/nyxid/openapi.json"] {
        let spec = expect(&app, M::GET, url, &HeaderMap::new(), Value::Null, 200).await;
        assert_eq!(
            spec["paths"][DISCOVERY]["get"]["operationId"],
            "readAgentDisclosure"
        );
        assert_eq!(
            spec["paths"][DISCOVERY]["put"]["operationId"],
            "saveAgentDisclosure"
        );
    }
    for (method, body) in [(M::GET, Value::Null), (M::PUT, edit(0, "review"))] {
        let (status, headers, _) = call(&app, method, ROUTE, HeaderMap::new(), body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(headers["cache-control"], "no-store");
    }
    let mut wrong_origin = user.clone();
    wrong_origin.insert("origin", "https://other.test".parse().unwrap());
    expect(&app, M::PUT, ROUTE, &wrong_origin, edit(0, "review"), 403).await;
    let mut stale_user = user.clone();
    stale_user.insert("x-chrono-expected-subject", "bob".parse().unwrap());
    expect(&app, M::PUT, ROUTE, &stale_user, edit(0, "review"), 409).await;
    expect(
        &app,
        M::GET,
        &ROUTE.replace(ID, "bad-id"),
        &user,
        Value::Null,
        400,
    )
    .await;
    for (field, value) in [
        ("reference", json!("a\nb")),
        ("expectedRevision", json!(-1)),
        ("area", json!("anonymous person")),
        ("agents", json!([])),
        ("agents", json!([{"tool":"a","model":"","role":"review"}])),
    ] {
        let mut bad = edit(0, "review");
        bad[field] = value;
        assert_eq!(
            expect(&app, M::PUT, ROUTE, &user, bad, 400).await["error"],
            "invalid_agent_disclosure"
        );
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn agent_disclosure_private_replay_correction_and_concurrency() {
    let app = mongo_app().await;
    let alice = browser(&app, "alice", None);
    let bob = browser(&app, "bob", None);
    let request = edit(0, "translate one lemma");
    // Warm the database connection before measuring the first concurrent submissions.
    expect(&app, M::GET, ROUTE, &alice, Value::Null, 404).await;
    let started = std::time::Instant::now();
    let writes = futures_util::future::join_all(
        (0..8).map(|_| call(&app, M::PUT, ROUTE, alice.clone(), request.clone())),
    )
    .await;
    let first = &writes[0].2;
    for (status, headers, saved) in &writes {
        assert_eq!(*status, StatusCode::OK);
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(saved, first);
    }
    assert_eq!(first["revision"], 1);
    assert_eq!(first["id"], ID);
    assert_eq!(first["agents"], request["agents"]);
    let (status, headers, read) = call(&app, M::GET, ROUTE, alice.clone(), Value::Null).await;
    let elapsed = started.elapsed();
    eprintln!(
        "agent_disclosure 8 concurrent PUTs + 1 GET: {} ms, revision {}",
        elapsed.as_millis(),
        read["revision"]
    );
    assert!(elapsed < Duration::from_secs(10));
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(&read, first);
    expect(&app, M::GET, ROUTE, &bob, Value::Null, 404).await;
    let own = expect(&app, M::PUT, ROUTE, &bob, edit(0, "separate report"), 200).await;
    assert_eq!(own["revision"], 1);
    let (a, b) = tokio::join!(
        call(&app, M::PUT, ROUTE, alice.clone(), edit(1, "check sources")),
        call(
            &app,
            M::PUT,
            ROUTE,
            alice.clone(),
            edit(1, "edit translation")
        )
    );
    let (winner, conflict) = if a.0 == StatusCode::OK {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(winner.2["revision"], 2);
    assert_eq!(conflict.0, StatusCode::CONFLICT);
    assert_eq!(conflict.2["error"], "agent_disclosure_changed");
    let role = winner.2["agents"][0]["role"].as_str().unwrap();
    assert_eq!(
        expect(&app, M::PUT, ROUTE, &alice, edit(1, role), 200).await,
        winner.2
    );
    expect(&app, M::PUT, ROUTE, &alice, request, 409).await;
    assert_eq!(
        expect(&app, M::GET, ROUTE, &bob, Value::Null, 200).await,
        own
    );
}
