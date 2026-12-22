use super::*;
use crate::auth::tests::{
    browser, defaults, jwks, mongo_fixture, settings, signed_with_kid, MockServer,
};
use crate::identity::now;
use crate::test_http::{call, raw_call};
use axum::body::{to_bytes, Body};
use axum::http::Request;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};
use tower::ServiceExt;

const ISSUER: &str = "https://issuer.test";
const PROBLEM: &str = "L4H-20261202-120102-ABCD-DetlefsSequence";
const RUN: &str = "46772912669";
const REPO: &str = "1479996813";
const KEY: &str = "20:1479996813:46772912669:1";
const INPUT: &str = include_str!("fixtures/proof-receipt-provider.json");
const TOPIC: &str = "L4H-20261221-214146-F80E-ThreeTimeNSITFormulas";
const TOPIC_RUN: u64 = 50917721881;
const TOPIC_HEAD: &str = "02064f0c562d7f00d6974400d9dc8c8bca95cf52";

fn path() -> String {
    format!("/api/v1/problems/{PROBLEM}/proof-attempts/{RUN}/1/recheck")
}

fn proxy(subject: &str, service: bool) -> HeaderMap {
    let claims = json!({"iss": ISSUER, "aud": "portal", "sub": subject, "sa": service,
        "nyx_service_id": "service", "iat": now(), "exp": now()+60, "jti": ObjectId::new().to_hex()});
    let mut headers = HeaderMap::new();
    headers.insert(
        auth::IDENTITY_HEADER,
        signed_with_kid(&claims, "test").parse().unwrap(),
    );
    headers.insert(auth::DELEGATION_HEADER, subject.parse().unwrap());
    headers
}

fn alice() -> HeaderMap {
    proxy("alice", false)
}

async fn read(app: &App, headers: HeaderMap, status: StatusCode) -> Value {
    read_at(app, &path(), headers, status).await
}

async fn read_at(app: &App, url: &str, headers: HeaderMap, status: StatusCode) -> Value {
    let mut req = Request::get(url).body(Body::empty()).unwrap();
    req.headers_mut().extend(headers);
    let response = router(app.clone())
        .await
        .unwrap()
        .oneshot(req)
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 4096).await.unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(parts.status, status, "{value}");
    value
}

#[tokio::test]
async fn proof_recheck_discovery_and_anonymous_access() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    for spec in ["/api/openapi.json", "/api/nyxid/openapi.json"] {
        let (code, _, catalog) = call(&app, Method::GET, spec, HeaderMap::new(), Value::Null).await;
        assert_eq!(code, StatusCode::OK);
        let endpoint = &catalog["paths"][PATH];
        for method in ["post", "get"] {
            assert_eq!(
                endpoint[method]["security"],
                json!([
                    {"NyxIDProxy":[],"NyxIDDelegation":[]},
                    {"NyxIDProxy":[],"NyxIDForwardedBearer":[]}
                ])
            );
            assert_eq!(
                endpoint[method]["responses"]["200"]["content"]["application/json"]["schema"]
                    ["$ref"],
                "#/components/schemas/ProofRecheck"
            );
        }
        assert!(endpoint["get"].get("requestBody").is_none());
        let command = &endpoint["post"]["requestBody"];
        assert_eq!(command["required"], true);
        let schema = &command["content"]["application/json"]["schema"];
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["required"], json!(["agentDisclosure"]));
        assert_eq!(
            schema["properties"]["agentDisclosure"]["$ref"],
            "#/components/schemas/InlineAgentDisclosure"
        );
        assert!(
            endpoint["post"]["responses"]["202"]["headers"]["X-Agent-Disclosure-Id"].is_object()
        );
        let result = &catalog["components"]["schemas"]["ProofRecheck"];
        assert_eq!(
            result["properties"]["status"]["enum"],
            json!(["pending", "proved", "disproved", "unverified"])
        );
    }
    for h in [HeaderMap::new(), browser(&app, "alice", None)] {
        read(&app, h.clone(), StatusCode::UNAUTHORIZED).await;
        assert_eq!(
            raw_call(&app, Method::POST, &path(), h, json!({})).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    Unavailable,
    BadRun,
    WrongWorkflow,
    Fork,
    PrecheckOnly,
    MovedHead,
    WrongArtifact,
    Relink,
}

// #1945 F80E supplies the coordinates, head and job names. Repository IDs,
// author and upload window come from the existing mock provider.
fn topic_fork(relative: &str, fixture: &Value, mode: Mode) -> Value {
    match relative {
        "actions/runs/50917721881/attempts/1" => {
            let mut run = fixture["attempt"].clone();
            run.as_object_mut()
                .unwrap()
                .extend(fixture["fork"]["attempt"].as_object().unwrap().clone());
            run["repository"]["full_name"] = json!(format!("lean4human/{TOPIC}"));
            run["id"] = json!(TOPIC_RUN);
            run["head_sha"] = json!(TOPIC_HEAD);
            run["path"] = json!(".github/workflows/paper-proof.yml");
            run["event"] = json!("pull_request_target");
            run
        }
        "actions/runs/50917721881/attempts/1/jobs" => {
            let mut jobs = vec![json!({
                "name":"Fork proof precheck", "conclusion":"success", "run_id":TOPIC_RUN,
                "run_attempt":1, "head_sha":TOPIC_HEAD, "steps":[]
            })];
            if mode != Mode::PrecheckOnly {
                let mut job = fixture["jobs"]["jobs"][0].clone();
                job["name"] = json!("Paper contribution checks");
                job["run_id"] = json!(TOPIC_RUN);
                job["head_sha"] = json!(TOPIC_HEAD);
                let mut upload = job["steps"][0].take();
                upload["name"] = json!("Preserve actual inputs and receipts");
                upload["number"] = json!(19);
                job["steps"] = json!([{
                    "number":17, "name":"Check the exact proof in the offline sandbox",
                    "conclusion":"success"
                }, upload]);
                jobs.push(job);
            }
            json!({"total_count":jobs.len(), "jobs":jobs})
        }
        "actions/runs/50917721881/artifacts" => {
            let mut artifact = fixture["artifact"].clone();
            artifact["name"] = json!("paper-proof-2-1");
            artifact["size_in_bytes"] = json!(2048);
            artifact["digest"] = json!(format!("sha256:{}", "a".repeat(64)));
            artifact["workflow_run"]["id"] = json!(TOPIC_RUN);
            artifact["workflow_run"]["head_repository_id"] =
                fixture["fork"]["attempt"]["head_repository"]["id"].clone();
            artifact["workflow_run"]["head_sha"] = json!(TOPIC_HEAD);
            json!({"total_count":1, "artifacts":[artifact]})
        }
        "pulls/2" => {
            let mut pull = fixture["fork"]["pull"].clone();
            pull["number"] = json!(2);
            pull["state"] = json!("open");
            if mode != Mode::MovedHead {
                pull["head"]["sha"] = json!(TOPIC_HEAD);
            }
            pull
        }
        _ => panic!("unexpected topic path {relative}"),
    }
}

struct Fixture {
    app: App,
    other: App,
    mode: Arc<Mutex<Mode>>,
    token_calls: Arc<AtomicUsize>,
    reads: Arc<Mutex<Vec<String>>>,
    _server: MockServer,
}

impl Fixture {
    async fn new() -> Self {
        Self::for_problem(PROBLEM).await
    }

    async fn for_problem(problem: &'static str) -> Self {
        let (mut env, db) = mongo_fixture().await;
        env.extend(provisioning::tests::settings());
        for (key, value) in [
            ("NYXID_JWT_ISSUER", ISSUER),
            ("NYXID_JWKS_URL", "https://issuer.test/keys"),
            ("NYXID_JWT_AUDIENCE", "portal"),
            ("NYXID_SERVICE_ID", "service"),
            ("L4H_PUBLISHER_ORG_ID", "publisher"),
        ] {
            env.insert(key.into(), value.into());
        }
        let mode = Arc::new(Mutex::new(Mode::Normal));
        let token_calls = Arc::new(AtomicUsize::new(0));
        let reads = Arc::new(Mutex::new(Vec::new()));
        let bindings = db.collection::<Document>("githubIdentities");
        bindings
            .insert_many([
                doc! {"issuer":ISSUER, "subject":"alice", "githubId":"234"},
                doc! {"issuer":ISSUER, "subject":"bob", "githubId":"235"},
            ])
            .await
            .unwrap();
        let data: Value = serde_json::from_str(INPUT).unwrap();
        db.collection::<Document>("proofProblems").insert_one(doc! {
            "problemId": problem, "stage":"ready",
            "repository":{"id":REPO,"installationId":"20","url":format!("https://github.com/lean4human/{problem}")},
            "target":{"id":"detlefs-a008365", "digest":data["registry"]["targets"]["detlefs-a008365"]["target_digest"].as_str().unwrap(),
                "baselineSha":data["attempt"]["pull_requests"][0]["base"]["sha"].as_str().unwrap()}
        }).await.unwrap();
        let routes = Router::new()
            .route("/keys", get(jwks))
            .route("/api/v1/users/me/authorization", get(|h: HeaderMap| async move {
                let user = h["authorization"].to_str().unwrap().strip_prefix("Bearer ").unwrap();
                Json(json!({"id":user, "is_active": user != "inactive"}))
            }))
            .route("/oauth/userinfo", get(|h: HeaderMap| async move {
                assert_eq!(h["authorization"], "Bearer forwarded");
                Json(json!({"sub":"alice"}))
            }))
            .route("/api/v1/orgs/publisher/authorization", get(|| async {
                Json(json!({"id":"publisher","your_role":"member"}))
            }))
            .route("/app/installations/20/access_tokens",post({
                let calls = token_calls.clone();
                move |Json(body): Json<Value>| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    async move {
                        assert_eq!(body, json!({"repository_ids":[1479996813],
                            "permissions":{"actions":"read","checks":"read","contents":"read","pull_requests":"read"}}));
                        (StatusCode::CREATED, Json(json!({"token":"mock-read-token"})))
                    }
                }
            }))
            .fallback({
                let state = mode.clone();
                let observed = reads.clone();
                move |req: Request<Body>| {
                    let mode = *state.lock().unwrap();
                    let mut fixture = data.clone();
                    let bindings = bindings.clone();
                    let relative = req.uri().path().strip_prefix(&format!("/repos/lean4human/{problem}/")).unwrap().to_owned();
                    observed.lock().unwrap().push(relative.clone());
                    async move {
                        assert_eq!(req.method(), Method::GET);
                        if problem == TOPIC {
                            return Json(topic_fork(&relative, &fixture, mode)).into_response();
                        }
                        let fork = matches!(mode, Mode::Fork | Mode::WrongArtifact);
                        let mut run = fixture["attempt"].take();
                        run["repository"]["full_name"] = json!(format!("lean4human/{PROBLEM}"));
                        let mut pull = run["pull_requests"][0].clone();
                        pull["user"] = json!({"id":234, "login":"renamed"});
                        if fork {
                            run.as_object_mut().unwrap().extend(fixture["fork"]["attempt"].as_object().unwrap().clone());
                            pull = fixture["fork"]["pull"].clone();
                            pull["head"]["sha"] = run["head_sha"].clone();
                        }
                        match relative.as_str() {
                            "actions/runs/46772912669/attempts/1" => {
                                match mode {
                                    Mode::Unavailable => return StatusCode::BAD_GATEWAY.into_response(),
                                    Mode::BadRun => run["run_attempt"] = json!(2),
                                    Mode::WrongWorkflow => run["path"] = json!(".github/workflows/build.yml"),
                                    _ => {}
                                }
                                Json(run).into_response()
                            }
                            "pulls/4" => {
                                if mode == Mode::Relink {
                                    bindings.update_one(doc!{"subject":"alice"},doc!{"$set":{"githubId":"999"}}).await.unwrap();
                                }
                                Json(pull).into_response()
                            }
                            "actions/runs/46772912669/attempts/1/jobs" if fork => Json(fixture["jobs"].take()).into_response(),
                            "actions/runs/46772912669/artifacts" if fork => {
                                let mut artifact = fixture["artifact"].take();
                                artifact["size_in_bytes"] = json!(2048);
                                artifact["digest"] = json!(format!("sha256:{}", "a".repeat(64)));
                                artifact["workflow_run"]["head_repository_id"] = run["head_repository"]["id"].clone();
                                if mode == Mode::WrongArtifact {
                                    artifact["name"] = json!("mathesis-proof-decision-4-2");
                                }
                                Json(json!({"total_count":1, "artifacts":[artifact]})).into_response()
                            }
                            _ => panic!("unexpected GitHub path {relative}"),
                        }
                    }
                }
            });
        let server = MockServer::start(routes).await;
        let replica = || async {
            let mut app = Application::new(defaults(), &env).await.unwrap();
            let state = Arc::get_mut(&mut app).unwrap();
            state.org_base = server.url.clone();
            state
                .identity
                .test_key_url(server.url.join("keys").unwrap());
            state
                .problem_provisioner
                .set_test_origin(server.url.clone());
            app
        };
        let app = replica().await;
        let other = replica().await;
        Self {
            app,
            other,
            mode,
            token_calls,
            reads,
            _server: server,
        }
    }

    async fn after_cooldown(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
        self.app
            .store
            .db
            .collection::<Document>("githubIdentities")
            .update_one(
                doc! {"subject":"alice"},
                doc! {"$set":{"proofRecheckAfter":DateTime::from_millis(0)}},
            )
            .await
            .unwrap();
    }

    async fn relink_alice(&self) -> Binding {
        let identities = self.app.store.db.collection::<Document>("githubIdentities");
        identities
            .delete_one(doc! {"subject":"alice"})
            .await
            .unwrap();
        let id = ObjectId::new();
        identities
            .insert_one(doc! {"_id":id, "issuer":ISSUER, "subject":"alice", "githubId":"234"})
            .await
            .unwrap();
        Binding {
            id,
            github_id: "234".into(),
        }
    }

    async fn queue_webhook(&self) -> Document {
        let problem = ready_attempt_problem(&self.app, PROBLEM, RUN.parse().unwrap(), 1)
            .await
            .unwrap();
        let registration = Registration::read(&problem).unwrap();
        let url = registered_repository_url(&problem).unwrap();
        let attempt = receipt::Attempt {
            registration: &registration,
            slug: url.path().trim_start_matches('/'),
            repository: REPO.parse().unwrap(),
            run: RUN.parse().unwrap(),
            attempt: 1,
        };
        store_attempt(&self.app, &attempt, 437662047, true)
            .await
            .unwrap();
        let mut filter = live_attempt(&attempt);
        filter.insert("workflowId", "437662047");
        filter
    }

    async fn attempt(&self) -> Document {
        self.app
            .store
            .proof_attempts()
            .await
            .unwrap()
            .find_one(doc! {"_id":KEY})
            .await
            .unwrap()
            .unwrap()
    }

    async fn post(&self, expected: StatusCode) -> Value {
        let (status, headers, reply) =
            call(&self.app, Method::POST, &path(), alice(), json!({})).await;
        assert_eq!(status, expected, "{reply}");
        assert!(headers.contains_key("x-agent-disclosure-id"));
        reply
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn proof_recheck_refuses_unverified_people_and_untrusted_input() {
    let f = Fixture::new().await;
    let request = path();
    let mut other = alice();
    other.insert(auth::DELEGATION_HEADER, "bob".parse().unwrap());
    let mut missing = alice();
    missing.remove(auth::DELEGATION_HEADER);
    let mut ambiguous = alice();
    ambiguous.insert("authorization", "Bearer forwarded".parse().unwrap());
    for (h, expected) in [
        (proxy("alice", true), StatusCode::FORBIDDEN),
        (proxy("inactive", false), StatusCode::UNAUTHORIZED),
        (other, StatusCode::UNAUTHORIZED),
        (missing, StatusCode::FORBIDDEN),
        (ambiguous, StatusCode::FORBIDDEN),
        (proxy("unlinked", false), StatusCode::FORBIDDEN),
    ] {
        assert_eq!(
            call(&f.app, Method::POST, &request, h, json!({})).await.0,
            expected
        );
    }
    let (status, _, failure) = raw_call(&f.app, Method::POST, &request, alice(), json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(failure["error"], "agent_disclosure_required");
    for field in ["url", "verdict", "merge", "githubId", "pullRequestNumber"] {
        let mut input = json!({});
        input[field] = json!("unauthorized");
        assert_eq!(
            call(&f.app, Method::POST, &request, alice(), input).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    for invalid in [
        request.replace(RUN, "0"),
        request.replace(RUN, "01"),
        request.replace("/1/recheck", "/-1/recheck"),
        request.replace("/1/recheck", "/9223372036854775808/recheck"),
        format!("{request}?merge=true"),
    ] {
        assert_eq!(
            call(&f.app, Method::POST, &invalid, alice(), json!({}))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        raw_call(
            &f.app,
            Method::GET,
            &request,
            alice(),
            json!({"merge":true})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    read(&f.app, alice(), StatusCode::NOT_FOUND).await;
    assert_eq!(f.token_calls.load(Ordering::Relaxed), 0);
    let (status, _, error) = call(
        &f.app,
        Method::POST,
        &request,
        proxy("bob", false),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error["error"], "proof_recheck_not_author");
    let (status, _, _) = call(
        &f.other,
        Method::POST,
        &request.replace(RUN, "1"),
        proxy("bob", false),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(f.token_calls.load(Ordering::Relaxed), 1);
    for mode in [Mode::BadRun, Mode::WrongWorkflow, Mode::WrongArtifact] {
        f.after_cooldown(mode).await;
        f.post(StatusCode::CONFLICT).await;
    }
    f.after_cooldown(Mode::Relink).await;
    assert_eq!(
        f.post(StatusCode::CONFLICT).await["error"],
        "github_binding_changed"
    );
    let inbox = f.app.store.proof_attempts().await.unwrap();
    assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 0);
    f.app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn proof_recheck_coalesces_replicas_and_reads_only_the_bound_result() {
    let f = Fixture::new().await;
    let request = path();
    let (a, b) = tokio::join!(
        call(&f.app, Method::POST, &request, alice(), json!({})),
        call(&f.other, Method::POST, &request, alice(), json!({})),
    );
    assert!(a.0 == StatusCode::ACCEPTED || b.0 == StatusCode::ACCEPTED);
    let pending = json!({"problemId":PROBLEM,"runId":RUN,"runAttempt":1,"status":"pending"});
    for (status, headers, reply) in [a, b] {
        if status == StatusCode::ACCEPTED {
            assert_eq!(reply, pending);
            let id = headers["x-agent-disclosure-id"].to_str().unwrap();
            let saved = f
                .app
                .store
                .db
                .collection::<Document>("agentDisclosures")
                .find_one(doc! {"id":id})
                .await
                .unwrap()
                .unwrap();
            assert_eq!(saved.get_str("outcome").unwrap(), "accepted");
            assert_eq!(saved.get_str("objectId").unwrap(), PROBLEM);
        } else {
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{reply}");
        }
    }
    let inbox = f.app.store.proof_attempts().await.unwrap();
    assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 1);
    let saved = f.attempt().await;
    assert_eq!(saved.get_str("recheckGithubId").unwrap(), "234");
    assert!(saved.get_datetime("receiptDueAt").is_ok());
    assert!(!saved.contains_key("receiptClaims"));
    assert_eq!(f.post(StatusCode::ACCEPTED).await, pending);
    let mut forwarded = alice();
    forwarded.remove(auth::DELEGATION_HEADER);
    forwarded.insert("authorization", "Bearer forwarded".parse().unwrap());
    assert_eq!(read(&f.other, forwarded, StatusCode::OK).await, pending);
    read(&f.app, proxy("bob", false), StatusCode::NOT_FOUND).await;
    assert_eq!(f.attempt().await, saved);
    for verdict in ["proved", "disproved"] {
        inbox
            .update_one(
                doc! {"_id":KEY},
                doc! {"$set":{
                    "receiptPublished":true,"receiptStatus":verdict,"receiptClaims":1,
                    "receiptReason":"private", "mergeStatus":"private"
                }},
            )
            .await
            .unwrap();
        let published = f.attempt().await;
        let expected = json!({"problemId":PROBLEM, "runId":RUN, "runAttempt":1, "status":verdict});
        assert_eq!(read(&f.other, alice(), StatusCode::OK).await, expected);
        assert_eq!(f.post(StatusCode::OK).await, expected);
        assert_eq!(f.attempt().await, published);
    }
    let replay = request
        .replace("/v1/problems/", "/v1/admin/problems/")
        .replace("/recheck", "/replay");
    assert_eq!(
        call(&f.app, Method::POST, &replay, alice(), json!({}))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(f.token_calls.load(Ordering::Relaxed), 1);
    assert_eq!(
        *f.reads.lock().unwrap(),
        ["actions/runs/46772912669/attempts/1", "pulls/4"]
    );
    f.relink_alice().await;
    read(&f.app, alice(), StatusCode::NOT_FOUND).await;
    f.app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn proof_recheck_resolves_a_topic_fork_from_the_formal_upload() {
    let f = Fixture::for_problem(TOPIC).await;
    let url = format!("/api/v1/problems/{TOPIC}/proof-attempts/{TOPIC_RUN}/1/recheck");
    let inbox = f.app.store.proof_attempts().await.unwrap();
    f.after_cooldown(Mode::PrecheckOnly).await;
    let (status, _, _) = call(&f.app, Method::POST, &url, alice(), json!({})).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(f.reads.lock().unwrap().len(), 2);
    f.after_cooldown(Mode::MovedHead).await;
    let (status, _, _) = call(&f.app, Method::POST, &url, alice(), json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    f.after_cooldown(Mode::Normal).await;
    let (status, _, error) = call(&f.app, Method::POST, &url, proxy("bob", false), json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error["error"], "proof_recheck_not_author");
    assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 0);
    f.reads.lock().unwrap().clear();

    let pending = json!({
        "problemId":TOPIC, "runId":TOPIC_RUN.to_string(), "runAttempt":1, "status":"pending"
    });
    for app in [&f.app, &f.other] {
        let (status, _, result) = call(app, Method::POST, &url, alice(), json!({})).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{result}");
        assert_eq!(result, pending);
    }
    assert_eq!(
        read_at(&f.other, &url, alice(), StatusCode::OK).await,
        pending
    );
    assert_eq!(
        *f.reads.lock().unwrap(),
        [
            "actions/runs/50917721881/attempts/1",
            "actions/runs/50917721881/attempts/1/jobs",
            "actions/runs/50917721881/artifacts",
            "pulls/2",
        ]
    );
    assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 1);
    let row = inbox.find_one(doc! {}).await.unwrap().unwrap();
    assert_eq!(
        row.get_str("_id").unwrap(),
        format!("20:{REPO}:{TOPIC_RUN}:1")
    );
    assert_eq!(row.get_str("recheckGithubId").unwrap(), "234");
    assert!(row.get_datetime("receiptDueAt").is_ok());
    assert!(!row.contains_key("receiptClaims"));
    f.app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn proof_recheck_late_write_cannot_replace_a_new_binding() {
    let f = Fixture::new().await;
    let inbox = f.app.store.proof_attempts().await.unwrap();
    let other = f.other.store.proof_attempts().await.unwrap();
    let filter = f.queue_webhook().await;
    let lease = DateTime::from_millis(DateTime::now().timestamp_millis() + 120_000);
    inbox
        .update_one(
            filter.clone(),
            doc! {"$set":{"receiptDueAt":lease,"receiptClaims":1}},
        )
        .await
        .unwrap();
    // First the webhook has no request. On the second pass it already carries
    // the previous request's binding. Neither pass may change the active lease.
    for existing in [false, true] {
        let old = f.relink_alice().await;
        let mut expected = f.attempt().await;
        let saved = other
            .find_one(filter.clone())
            .projection(projection())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.contains_key("recheckBindingId"), existing);
        let current = f.relink_alice().await;
        read(&f.app, alice(), StatusCode::NOT_FOUND).await;
        let pending = f.post(StatusCode::ACCEPTED).await;

        // Complete the other replica's already authorized MongoDB write last.
        let err = record_request(other, filter.clone(), &saved, &old, false)
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        expected.insert("recheckGithubId", "234");
        expected.insert("recheckBindingId", current.id);
        assert_eq!(f.attempt().await, expected);
        assert_eq!(read(&f.other, alice(), StatusCode::OK).await, pending);
    }
    assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 1);
    f.app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn proof_recheck_recovers_a_released_webhook_once_with_the_original_budget() {
    let f = Fixture::new().await;
    let inbox = f.app.store.proof_attempts().await.unwrap();
    f.queue_webhook().await;
    let key = doc! {"_id": KEY};
    let failure = policy::pending_receipt("artifact_unavailable");
    let before = f.attempt().await;
    inbox
        .update_one(key.clone(), doc! {"$set":{"receiptClaims":1}})
        .await
        .unwrap();
    save_receipt_status(inbox, key.clone(), failure, true)
        .await
        .unwrap();
    let released = f.attempt().await;
    assert!(!released.contains_key("receiptDueAt"));
    f.after_cooldown(Mode::Unavailable).await;
    f.post(StatusCode::SERVICE_UNAVAILABLE).await;
    f.post(StatusCode::TOO_MANY_REQUESTS).await;
    assert_eq!(f.attempt().await, released);
    f.after_cooldown(Mode::Fork).await;
    assert_eq!(f.post(StatusCode::ACCEPTED).await["status"], "pending");
    let resumed = f.attempt().await;
    assert_eq!(resumed.get_i32("receiptClaims").unwrap(), 1);
    assert_eq!(
        resumed.get_str("receiptReason").unwrap(),
        "artifact_unavailable"
    );
    assert_eq!(resumed.get("expiresAt"), before.get("expiresAt"));
    assert!(resumed.get_datetime("receiptDueAt").is_ok());
    assert_eq!(f.reads.lock().unwrap().len(), 5);
    let stopped = policy::pending_receipt("invalid_artifact");
    save_receipt_status(inbox, key.clone(), stopped, true)
        .await
        .unwrap();
    let final_row = f.attempt().await;
    f.after_cooldown(Mode::Normal).await;
    assert_eq!(f.post(StatusCode::OK).await["status"], "unverified");
    assert_eq!(
        read(&f.other, alice(), StatusCode::OK).await["status"],
        "unverified"
    );
    assert_eq!(f.attempt().await, final_row);
    assert_eq!(f.reads.lock().unwrap().len(), 5);

    // A first participant request may attach to an active lease, an exhausted
    // webhook or a published result, without rescheduling any of them.
    let lease = DateTime::from_millis(DateTime::now().timestamp_millis() + 120_000);
    for (fields, expected, status) in [
        (doc! {"receiptDueAt":lease}, StatusCode::ACCEPTED, "pending"),
        (
            doc! {"receiptClaims":RECEIPT_MAX_CLAIMS},
            StatusCode::OK,
            "unverified",
        ),
        (
            doc! {"receiptStatus":"proved","receiptPublished":true},
            StatusCode::OK,
            "proved",
        ),
    ] {
        let mut row = released.clone();
        row.extend(fields);
        inbox.replace_one(key.clone(), row.clone()).await.unwrap();
        f.after_cooldown(Mode::Normal).await;
        assert_eq!(f.post(expected).await["status"], status);
        let mut stored = f.attempt().await;
        stored.remove("recheckBindingId");
        stored.remove("recheckGithubId");
        assert_eq!(stored, row);
    }
    let mut conflicting = released;
    conflicting.insert("workflowId", "999");
    inbox.replace_one(key, conflicting.clone()).await.unwrap();
    f.after_cooldown(Mode::Normal).await;
    f.post(StatusCode::CONFLICT).await;
    assert_eq!(f.attempt().await, conflicting);
    f.app.store.db.drop().await.unwrap();
}
