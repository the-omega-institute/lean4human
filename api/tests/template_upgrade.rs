use super::*;
use crate::auth::tests::{defaults, settings};
use crate::test_http::{call, raw_call};

const TOPIC: &str = "L4H-20261211-050042-6146-AndersonWeippertControlledQubitGateSufficiency";
const ENDPOINT: &str = "/api/v1/problems/{problemId}/template-upgrade";

#[tokio::test]
async fn template_upgrade_discovery_and_identity() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    for spec in ["/api/openapi.json", "/api/nyxid/openapi.json"] {
        let (status, _, schema) =
            call(&app, Method::GET, spec, HeaderMap::new(), Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        let path = &schema["paths"][ENDPOINT];
        assert_eq!(path["get"]["operationId"], "getTemplateUpgrade");
        assert_eq!(path["post"]["operationId"], "requestTemplateUpgrade");
        assert_eq!(
            path["post"]["requestBody"]["content"]["application/json"]["schema"]["required"],
            json!(["agentDisclosure"])
        );
        assert!(path["post"]["responses"]["202"]["headers"]["X-Agent-Disclosure-Id"].is_object());
    }
    for method in [Method::POST, Method::GET] {
        let url = ENDPOINT.replace("{problemId}", TOPIC);
        let (status, _, _) = raw_call(&app, method, &url, HeaderMap::new(), Value::Null).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}

use crate::auth::tests::{jwks, mongo_fixture, signed_with_kid, MockServer};
use crate::identity::now;
use crate::provisioning::{git_blob_oid, SIX_HOUR_PROOF_CHECKER};
use axum::body::Body;
use axum::http::Request;
use std::sync::Mutex;
use tower::ServiceExt;

const BASE: &str = "dc7f91605228d359a07b557c230c5521bc25e5ba";
const ADMISSION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1";
const PROOF: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa2";
const REV: &str = "234a5970f84736dfa02d211fd93095a509568ec1";
const HEAD: &str = "ffffffffffffffffffffffffffffffffffffffff";
const LAND: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const ROOT: &str = "dddddddddddddddddddddddddddddddddddddddd";
const NEXT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OFFICIAL: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ISSUER: &str = "https://issuer.test";

fn signed_identity(service_account: bool) -> HeaderMap {
    let claims = json!({"iss":ISSUER,"sub":"alice","aud":"portal","sa":service_account,"nyx_service_id":"service",
        "iat":now(),"exp":now()+60,"jti":ObjectId::new().to_hex()});
    let mut h = HeaderMap::new();
    h.insert(
        auth::IDENTITY_HEADER,
        signed_with_kid(&claims, "test").parse().unwrap(),
    );
    h
}

fn signed() -> HeaderMap {
    let mut h = signed_identity(false);
    h.insert(auth::DELEGATION_HEADER, "alice".parse().unwrap());
    h
}

#[derive(Default)]
struct Provider {
    writes: Vec<String>,
    pulls: Vec<Value>,
    reads: usize,
    current: bool,
    moved: bool,
    fail_tree: bool,
    writer: bool,
    advanced: bool,
    hidden: bool,
    unsolved: bool,
}

async fn fixture() -> (App, App, Arc<Mutex<Provider>>, MockServer) {
    fixture_for(None).await
}

const ROLLOUT: &str = "6baede7d90a756da078ecd87e94268e6f81c8d37";

#[derive(Clone, Copy)]
struct Unsolved {
    name: &'static str,
    repo: u64,
    base: &'static str,
    digest: &'static str,
    checker: &'static str,
    tree: &'static str,
}

const UNSOLVED: [Unsolved; 3] = [
    Unsolved {
        name: "L4H-20261211-180308-A10C-RosenzweigStanfillFirstResidueSummandNonvanishing",
        repo: 1493015559,
        base: "f2fcd753eff20ffdf4169b01c6179861bc2ea0a7",
        digest: "8b3765181ecca41cba749297dc3fea020f85646d30a98513751d5f126f456e98",
        checker: "d1b183641e0034958572fd9d11ea0f424bd7d938",
        tree: "b4c1c9573275daf157d571c48480b96771a00810",
    },
    Unsolved {
        name: "L4H-20261215-085156-9046-PrimeDegreeMinimumVertexConnectivityAtMostTwoEdgeOrbits",
        repo: 1497509728,
        base: "7e25ad4fd9c3c06122a887bd01e491781121572a",
        digest: "5b68d7ea42ae0e0bcbec66103568ad9436c3cfdbf90812fe74b55e912f57bb4d",
        checker: "4b61356bc65d05ed90cee2f342db5cae1e8c2381",
        tree: "daa2f1d387ba85df3569f6babaf64e1e78695e8d",
    },
    Unsolved {
        name: "L4H-20261211-211902-2C59-HalfSuccessForLocallyDiagonalOrthogonallyInvariantBases",
        repo: 1493195542,
        base: "26950954b092bf6e68305c2bd6083434d66f1f23",
        digest: "c8174a4df5c728b2e7edc8f7bc51ed799d75b50b90ec2478eb3fad44f662e759",
        checker: "d1b183641e0034958572fd9d11ea0f424bd7d938",
        tree: "244c70ecf0e79c7e0b85dd141d62f46f335c7c16",
    },
];

async fn fixture_for(early: Option<Unsolved>) -> (App, App, Arc<Mutex<Provider>>, MockServer) {
    let (topic, repo, admission, base, revision, target, checker, next_tree) = match early {
        Some(t) => (
            t.name, t.repo, t.base, t.base, ROLLOUT, t.digest, t.checker, t.tree,
        ),
        None => (
            TOPIC,
            42,
            ADMISSION,
            BASE,
            REV,
            "frozen",
            SIX_HOUR_PROOF_CHECKER,
            NEXT,
        ),
    };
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
    let slug = format!("lean4human/{topic}");
    db.collection::<Document>("proofProblems").insert_one(doc!{
        "problemId":topic,"stage":"ready",
        "repository":{"id":repo.to_string(),"installationId":"20","url":format!("https://github.com/{slug}")},
        "target":{"baselineSha":admission,"id":"proposition","digest":target}
    }).await.unwrap();
    db.collection::<Document>("githubIdentities")
        .insert_one(doc! {
            "githubId":"17","login":"author","subject":"alice","issuer":ISSUER
        })
        .await
        .unwrap();
    if early.is_none() {
        let mut record = proof_binding("20", &repo.to_string(), "proposition", target, admission);
        record.extend(doc! {"problemId":topic, "verifiedReceipt":{"citation":{
            "verdict":"proved","proofSha":PROOF,"pullRequestNumber":"1","author":{"githubId":"17"},
            "receiptEvidence":{"workflowKind":TOPIC_SOURCE,"workflowRevision":admission}
        }}});
        db.collection::<Document>("proofWorkflowAttempts")
            .insert_one(record)
            .await
            .unwrap();
    }
    let store = Arc::new(Mutex::new(Provider::default()));
    let provider = store.clone();
    let routes=Router::new()
        .route("/keys",get(jwks))
        .route("/api/v1/users/me/authorization",get(|| async {Json(json!({"id":"alice","is_active":true}))}))
        .fallback(move |method:Method,uri:Uri,body:Bytes|{
            let provider=provider.clone();
            let slug=slug.clone();
            async move {
                let mut state=provider.lock().unwrap();
                let path=uri.path();
                let p=path.strip_prefix(&format!("/repos/{slug}")).unwrap_or(path);
                let input:Value=serde_json::from_slice(&body).unwrap_or(Value::Null);
                let mut official:Value=serde_json::from_str::<Value>(include_str!("fixtures/mathesis/template-contract.json")).unwrap()["registry"].take();
                official["harness_revision"]=json!(crate::provisioning::SOLUTION_PAPER_CHECKER);
                let mut registry=official.clone();
                registry["repository"]=json!(slug);
                registry["targets"]=json!({"proposition":{"target_digest":target,"state":"ready"}});
                let installed=serde_json::to_string_pretty(&registry).unwrap()+"\n";
                if !state.current {registry["harness_revision"]=json!(checker);}
                let original=registry.to_string();
                let source=official.take().to_string();
                let files=[
                    (TARGET_REGISTRY,source.as_str()),
                    (book_template::FILEMAP,"lean/proofs/proposition/Solution.lean"),
                    (PROOF_WORKFLOW,include_str!("fixtures/mathesis/solution-paper-proof.yml")),
                    (PUBLISH_WORKFLOW,include_str!("fixtures/mathesis/solution-paper-publish.yml"))
                ];
                let tree=|root:&str,registry:&str|{
                    let entries=files.iter().map(|(name,text)|{
                        let contents=if *name==TARGET_REGISTRY {registry} else {*text};
                        json!({"path":name,"type":"blob","mode":"100644","sha":git_blob_oid(contents.as_bytes()),"size":contents.len()})
                    }).collect::<Vec<_>>();
                    json!({"sha":root,"truncated":false,"tree":entries})
                };
                let branch=transfer::portal_branch(revision,base);
                if method==Method::GET {state.reads+=1;}
                else if p.starts_with("/git/") || p=="/pulls" {state.writes.push(p.into());}
                let created=|value| (StatusCode::CREATED,Json(value)).into_response();
                let value=match (method.as_str(),p) {
                    ("POST","/app/installations/20/access_tokens")=>{
                        assert_eq!(input["repository_ids"],json!([repo]));
                        return created(json!({"token":"fixture"}))
                    }
                    ("GET","")=>json!({"id":repo,"full_name":slug,"default_branch":"main","private":false}),
                    ("GET","/branches/main")=>json!({"name":"main","protected":true,"commit":{"sha":if state.unsolved {admission} else if state.moved {LAND}else{base}}}),
                    ("GET",v) if early.is_some() && v==format!("/compare/{NEXT}...{base}")=>json!({
                        "merge_base_commit":{"sha":NEXT},"total_commits":0,"commits":[]
                    }),
                    ("GET",v) if early.is_some() && v==format!("/compare/{admission}...{ROOT}")=>json!({
                        "merge_base_commit":{"sha":admission},"total_commits":2,
                        "commits":[{"sha":LAND,"parents":[{"sha":admission},{"sha":HEAD}]},
                                   {"sha":ROOT,"parents":[{"sha":LAND},{"sha":PROOF}]}]
                    }),
                    ("GET",v) if early.is_some() && v==format!("/commits/{ROOT}/pulls")=>json!([{
                        "id":82,"number":3,"base":{"repo":{"id":repo},"ref":"main","sha":LAND},
                        "user":{"id":29},"merged_at":"2027-01-03T10:00:00Z","merge_commit_sha":ROOT
                    }]),
                    ("GET",v) if early.is_some() && v==format!("/compare/{admission}...{LAND}")=>json!({
                        "merge_base_commit":{"sha":admission},"total_commits":1,
                        "commits":[{"sha":LAND,"parents":[{"sha":admission},{"sha":HEAD}]}]
                    }),
                    ("GET",v) if early.is_some() && v==format!("/commits/{LAND}/pulls")=>json!(state.pulls),
                    ("GET",v) if v==format!("/compare/{admission}...{base}") || v==format!("/compare/{admission}...{LAND}")=>{
                        let mut commits=vec![json!({"sha":base,"parents":[{"sha":admission},{"sha":PROOF}]})];
                        if v.ends_with(LAND) {commits.push(json!({"sha":LAND,"parents":[{"sha":base},{"sha":HEAD}]}));}
                        json!({"merge_base_commit":{"sha":admission},"total_commits":commits.len(),"commits":commits})
                    }
                    ("GET",v) if v==format!("/commits/{base}/pulls")=>json!([{
                        "id":75,"number":1,"base":{"repo":{"id":repo},"ref":"main","sha":admission},
                        "user":{"id":17},"merged_at":"2026-12-26T22:00:00Z","merge_commit_sha":base
                    }]),
                    ("GET","/collaborators/author/permission")=>json!({"user":{"id":if early.is_some() {17} else {18}},"permission":if state.writer {"write"} else {"read"}}),
                    ("GET","/repos/the-omega-institute/lean4human-prover-template")=>json!({"id":1479728351,"full_name":SOURCE,"default_branch":"main","private":false,"is_template":true,"owner":{"id":1,"login":"the-omega-institute"}}),
                    ("GET","/repositories/1479728351/commits/refs%2Fheads%2Fmain")=>json!({"sha":if state.advanced {NEXT} else {revision},"parents":[],"commit":{"tree":{"sha":OFFICIAL}}}),
                    ("GET",v) if v==format!("/git/commits/{base}")=>json!({"sha":base,"tree":{"sha":ROOT}}),
                    ("GET",v) if v==format!("/repositories/1479728351/git/trees/{OFFICIAL}")=>tree(OFFICIAL,&source),
                    ("GET",v) if v==format!("/git/trees/{ROOT}")=>tree(ROOT,&original),
                    ("GET",v) if v==format!("/git/trees/{next_tree}")=>tree(next_tree,&installed),
                    ("GET","/contents/lean/targets.json")=>return original.into_response(),
                    ("POST","/graphql")=>{
                        let mut repo=json!({"fullDatabaseId":"1479728351"});
                        for (_,text) in files {
                            let oid=git_blob_oid(text.as_bytes());
                            repo[format!("b{oid}")]=json!({"oid":oid,"text":text,"isTruncated":false});
                        }
                        json!({"data":{"repository":repo}})
                    }
                    ("POST","/git/trees")=>{
                        if state.fail_tree {return StatusCode::SERVICE_UNAVAILABLE.into_response()}
                        assert_eq!(input["base_tree"],ROOT);
                        assert_eq!(input["tree"][0]["content"],installed);
                        return created(json!({"sha":next_tree}))
                    }
                    ("POST","/git/commits")=>return created(json!({"sha":HEAD,"tree":{"sha":next_tree},"parents":[{"sha":base}]})),
                    ("POST","/git/refs")=>{
                        assert_eq!(input,json!({"ref":format!("refs/heads/{branch}"),"sha":HEAD}));
                        return StatusCode::BAD_GATEWAY.into_response()
                    }
                    ("GET",v) if v==format!("/git/ref/heads/{branch}")=>json!({"ref":format!("refs/heads/{branch}"),"object":{"type":"commit","sha":HEAD}}),
                    ("GET","/pulls")=>{
                        assert!(uri.query().unwrap().contains("state=all"));
                        if state.hidden {return Json(json!([])).into_response()}
                        json!(state.pulls)
                    }
                    ("POST","/pulls")=>{
                        assert_eq!(input["base"],"main");
                        assert_eq!(input["head"],branch);
                        state.pulls.push(json!({"id":81,"number":2,"state":"open",
                            "user":{"login":"lean4human[bot]","id":363727369,"type":"Bot"},
                            "base":{"repo":{"id":repo},"ref":"main","sha":base},
                            "head":{"repo":{"id":repo},"ref":branch,"sha":HEAD}}));
                        return StatusCode::BAD_GATEWAY.into_response()
                    }
                    _=>panic!("unexpected {method} {path}"),
                };
                Json(value).into_response()
            }
        });
    let server = MockServer::start(routes).await;
    let replica = || async {
        let mut app = Application::new(defaults(), &env).await.unwrap();
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.org_base = server.url.clone();
        inner
            .identity
            .test_key_url(server.url.join("keys").unwrap());
        inner
            .problem_provisioner
            .set_test_origin(server.url.clone());
        app
    };
    (replica().await, replica().await, store, server)
}

async fn read(app: &App, expected: StatusCode) -> Value {
    read_topic(app, TOPIC, expected).await
}

async fn read_topic(app: &App, name: &str, expected: StatusCode) -> Value {
    let mut request = Request::get(ENDPOINT.replace("{problemId}", name))
        .body(Body::empty())
        .unwrap();
    request.headers_mut().extend(signed());
    let response = router(app.clone())
        .await
        .unwrap()
        .oneshot(request)
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 4096).await.unwrap();
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(parts.status, expected, "{value}");
    value
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn template_upgrade_coalesces_replicas_and_recovers_lost_writes() {
    let (a, b, state, _server) = fixture().await;
    let url = ENDPOINT.replace("{problemId}", TOPIC);
    let start = std::time::Instant::now();
    let available = read(&a, StatusCode::OK).await;
    eprintln!(
        "preflight GET {:?}, GitHub GETs {}, writes 0",
        start.elapsed(),
        state.lock().unwrap().reads
    );
    assert_eq!(
        available,
        json!({"problemId":TOPIC,"status":"available","baseSha":BASE,"templateSha":REV})
    );
    assert!(state.lock().unwrap().writes.is_empty());
    assert_eq!(
        a.store
            .durable_collection(REQUESTS)
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        raw_call(&a, Method::POST, &url, signed(), json!({}))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    for field in ["head", "repository", "templateSha", "githubId", "files"] {
        assert_eq!(
            call(&a, Method::POST, &url, signed(), json!({(field):"other"}))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        call(
            &a,
            Method::POST,
            &format!("{url}?merge=true"),
            signed(),
            json!({})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let before = state.lock().unwrap().reads;
    let start = std::time::Instant::now();
    let responses = futures_util::future::join_all((0..8).map(|i| {
        call(
            if i % 2 == 0 { &a } else { &b },
            Method::POST,
            &url,
            signed(),
            json!({}),
        )
    }))
    .await;
    for (code, headers, body) in responses {
        assert_eq!(code, StatusCode::ACCEPTED, "{body}");
        assert!(headers.contains_key("x-agent-disclosure-id"));
        assert_eq!(body["status"], "pending");
        assert_eq!(body["templateSha"], REV);
    }
    let reads = {
        let counts = state.lock().unwrap();
        eprintln!(
            "8 concurrent requests in {:?}, GitHub GETs {}, topic writes {:?}",
            start.elapsed(),
            counts.reads - before,
            counts.writes
        );
        counts.reads
    };
    let start = std::time::Instant::now();
    let pending = read(&b, StatusCode::OK).await;
    let observed = state.lock().unwrap().reads;
    eprintln!(
        "GET {:?}, GitHub GETs {}",
        start.elapsed(),
        observed - reads
    );
    assert_eq!(pending["pullRequestNumber"], 2);
    assert_eq!(pending["headSha"], HEAD);
    let start = std::time::Instant::now();
    let (_, _, again) = call(&a, Method::POST, &url, signed(), json!({})).await;
    eprintln!(
        "repeat POST {:?}, GitHub GETs {}",
        start.elapsed(),
        state.lock().unwrap().reads - observed
    );
    assert_eq!(pending, again);
    let registration = Topic::load(&a, TOPIC).await.unwrap().registration;
    assert_eq!(
        requester(&a, &registration, BASE, REV, HEAD)
            .await
            .unwrap()
            .id,
        17
    );
    assert!(requester(&a, &registration, BASE, REV, LAND).await.is_err());
    let identities = a.store.durable_collection("githubIdentities");
    let original = identities
        .find_one_and_delete(doc! {"githubId":"17"})
        .await
        .unwrap()
        .unwrap();
    assert!(requester(&a, &registration, BASE, REV, HEAD).await.is_err());
    read(&a, StatusCode::FORBIDDEN).await;
    assert_eq!(
        call(&b, Method::POST, &url, signed(), json!({})).await.0,
        StatusCode::FORBIDDEN
    );
    let mut replacement = original.clone();
    replacement.insert("_id", ObjectId::new());
    identities.insert_one(replacement).await.unwrap();
    assert!(requester(&a, &registration, BASE, REV, HEAD).await.is_err());
    identities.delete_one(doc! {"githubId":"17"}).await.unwrap();
    identities.insert_one(original).await.unwrap();
    assert_eq!(
        requester(&a, &registration, BASE, REV, HEAD)
            .await
            .unwrap()
            .id,
        17
    );
    state.lock().unwrap().advanced = true;
    assert_eq!(read(&a, StatusCode::OK).await["status"], "stale");
    state.lock().unwrap().advanced = false;
    {
        let mut state = state.lock().unwrap();
        assert_eq!(
            state.writes,
            ["/git/trees", "/git/commits", "/git/refs", "/pulls"]
        );
        state.pulls[0]["head"]["sha"] = json!(LAND);
    }
    read(&b, StatusCode::CONFLICT).await;
    {
        let mut state = state.lock().unwrap();
        state.pulls[0]["head"]["sha"] = json!(HEAD);
        state.moved = true;
    }
    assert_eq!(read(&b, StatusCode::OK).await["status"], "stale");
    {
        let mut state = state.lock().unwrap();
        state.pulls[0]["state"] = json!("closed");
    }
    assert_eq!(read(&a, StatusCode::OK).await["status"], "closed");
    {
        let mut state = state.lock().unwrap();
        state.pulls[0]["merged_at"] = json!("2026-12-26T22:00:00Z");
        state.pulls[0]["merge_commit_sha"] = json!(LAND);
    }
    assert_eq!(read(&b, StatusCode::OK).await["status"], "pending");
    let (code, _, pending) = call(&a, Method::POST, &url, signed(), json!({})).await;
    assert_eq!(code, StatusCode::ACCEPTED, "{pending}");
    assert_eq!(pending["pullRequestNumber"], 2);
    let mut receipt = registration.proof_filter();
    receipt.extend(doc! {"problemId":TOPIC,"verifiedReceipt":{"citation":{
    "verdict":POLICY_UPGRADE,"officialTemplateRevision":REV,
    "proofSha":HEAD,"pullRequestNumber":"2","receiptEvidence":{"workflowRevision":BASE,"bookTemplateRevision":REV}}},
    "mergeStatus":"success","mergeCommitSha":LAND});
    a.store
        .proof_attempts()
        .await
        .unwrap()
        .insert_one(receipt)
        .await
        .unwrap();
    let merged = read(&a, StatusCode::OK).await;
    assert_eq!(merged["status"], "merged");
    assert_eq!(merged["mergeCommitSha"], LAND);
    assert_eq!(
        call(&b, Method::POST, &url, signed(), json!({})).await.2,
        merged
    );
    a.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn template_upgrade_interrupted_writer_is_recoverable() {
    let (a, b, state, _server) = fixture().await;
    let url = ENDPOINT.replace("{problemId}", TOPIC);
    state.lock().unwrap().fail_tree = true;
    let (code, _, body) = call(&a, Method::POST, &url, signed(), json!({})).await;
    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(
        read(&b, StatusCode::SERVICE_UNAVAILABLE).await["error"],
        "template_upgrade_interrupted"
    );
    state.lock().unwrap().fail_tree = false;
    let requests = a.store.durable_collection(REQUESTS);
    requests
        .update_one(
            doc! {"_id":TOPIC},
            doc! {"$set":{"until":mongodb::bson::DateTime::from_millis(0)}},
        )
        .await
        .unwrap();
    let (code, _, out) = call(&b, Method::POST, &url, signed(), json!({})).await;
    assert_eq!(code, StatusCode::ACCEPTED, "{out}");
    assert_eq!(out["pullRequestNumber"], 2);
    assert_eq!(
        state.lock().unwrap().writes,
        [
            "/git/trees",
            "/git/trees",
            "/git/commits",
            "/git/refs",
            "/pulls"
        ]
    );
    a.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn template_upgrade_current_never_publishes() {
    let (a, b, state, _server) = fixture().await;
    state.lock().unwrap().current = true;
    let url = ENDPOINT.replace("{problemId}", TOPIC);
    assert_eq!(read(&a, StatusCode::OK).await["status"], "current");
    assert_eq!(
        a.store
            .durable_collection(REQUESTS)
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
    let problems = a.store.durable_collection("proofProblems");
    problems
        .update_one(
            doc! {"problemId":TOPIC},
            doc! {"$set":{"target.digest":"different"}},
        )
        .await
        .unwrap();
    let (code, _, bad) = call(&a, Method::POST, &url, signed(), json!({})).await;
    assert_eq!(code, StatusCode::CONFLICT, "{bad}");
    assert_eq!(bad["error"], "repository_owner_unverified");
    problems
        .update_one(
            doc! {"problemId":TOPIC},
            doc! {"$set":{"target.digest":"frozen"}},
        )
        .await
        .unwrap();
    read(&a, StatusCode::OK).await;
    let before = state.lock().unwrap().reads;
    let start = std::time::Instant::now();
    let (code, _, first) = call(&a, Method::POST, &url, signed(), json!({})).await;
    assert_eq!(code, StatusCode::OK, "{first}");
    assert_eq!(first["status"], "current");
    let cold = start.elapsed();
    let mut latencies = Vec::new();
    for _ in 0..20 {
        let start = std::time::Instant::now();
        assert_eq!(
            call(&b, Method::POST, &url, signed(), json!({})).await.2,
            first
        );
        latencies.push(start.elapsed());
    }
    latencies.sort();
    eprintln!(
        "current first {cold:?}, repeats 20 p95 {:?}, upstream reads {}",
        latencies[18],
        state.lock().unwrap().reads - before
    );
    assert_eq!(read(&a, StatusCode::OK).await, first);
    assert!(state.lock().unwrap().writes.is_empty());
    a.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn template_upgrade_names_missing_credential_on_verified_identity() {
    let (app, _, provider, _server) = fixture().await;
    let (status, _, me) = call(
        &app,
        Method::GET,
        "/api/v1/me",
        signed_identity(false),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me, json!({"subject":"alice", "serviceId":"service"}));

    let path = ENDPOINT.replace("{problemId}", TOPIC);
    for method in [Method::GET, Method::POST] {
        let mut ambiguous = signed();
        ambiguous.insert("authorization", "Bearer alice".parse().unwrap());
        let mut malformed = signed_identity(false);
        malformed.insert(auth::DELEGATION_HEADER, "".parse().unwrap());
        let cases = [
            (
                signed_identity(false),
                StatusCode::FORBIDDEN,
                "proof_participant_credential_required",
            ),
            (signed_identity(true), StatusCode::FORBIDDEN, "forbidden"),
            (ambiguous, StatusCode::FORBIDDEN, "forbidden"),
            (malformed, StatusCode::UNAUTHORIZED, "invalid_identity"),
        ];
        for (headers, status, error) in cases {
            let body = if method == Method::POST {
                Body::from(json!({"agentDisclosure":{"agents":[{
                    "tool":"test-client", "model":"fixture-v1", "role":"exercise the original route"
                }]}}).to_string())
            } else {
                Body::empty()
            };
            let mut request = Request::builder()
                .uri(&path)
                .method(method.clone())
                .header("content-type", "application/json")
                .body(body)
                .unwrap();
            request.headers_mut().extend(headers);
            let (parts, body) = router(app.clone())
                .await
                .unwrap()
                .oneshot(request)
                .await
                .unwrap()
                .into_parts();
            let bytes = axum::body::to_bytes(body, 1024).await.unwrap();
            let report: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(parts.status, status, "{report}");
            assert_eq!(report["error"], error);
            assert!(parts.headers.contains_key("x-request-id"));
        }
    }

    assert_eq!(provider.lock().unwrap().reads, 0);
    assert!(provider.lock().unwrap().writes.is_empty());
    assert_eq!(
        app.store
            .durable_collection(REQUESTS)
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
    assert_eq!(read(&app, StatusCode::OK).await["status"], "available");
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn template_upgrade_requires_accepted_solution_and_live_rights() {
    let (a, b, state, _server) = fixture().await;
    let url = ENDPOINT.replace("{problemId}", TOPIC);
    state.lock().unwrap().unsolved = true;
    assert_eq!(
        read(&a, StatusCode::CONFLICT).await["error"],
        "accepted_solution_required"
    );
    assert_eq!(
        call(&a, Method::POST, &url, signed(), json!({})).await.0,
        StatusCode::CONFLICT
    );
    state.lock().unwrap().unsolved = false;
    let identities = a.store.durable_collection("githubIdentities");
    identities
        .update_one(doc! {"githubId":"17"}, doc! {"$set":{"githubId":"18"}})
        .await
        .unwrap();
    assert_eq!(
        read(&a, StatusCode::FORBIDDEN).await["error"],
        "proof_author_or_write_access_required"
    );
    assert_eq!(
        call(&a, Method::POST, &url, signed(), json!({})).await.0,
        StatusCode::FORBIDDEN
    );
    assert!(state.lock().unwrap().writes.is_empty());
    assert_eq!(
        a.store
            .durable_collection(REQUESTS)
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
    state.lock().unwrap().writer = true;
    let before = state.lock().unwrap().reads;
    let start = std::time::Instant::now();
    assert_eq!(
        call(&b, Method::POST, &url, signed(), json!({})).await.0,
        StatusCode::ACCEPTED
    );
    {
        let mut provider = state.lock().unwrap();
        eprintln!(
            "first writer POST {:?}, GitHub GETs {}, writes {:?}",
            start.elapsed(),
            provider.reads - before,
            provider.writes
        );
        provider.writer = false;
    }
    read(&a, StatusCode::FORBIDDEN).await;
    let topic = Topic::load(&a, TOPIC).await.unwrap();
    let attempt = Attempt {
        registration: &topic.registration,
        slug: &topic.slug,
        repository: 42,
        run: 3,
        attempt: 1,
    };
    let canonical: CanonicalPull =
        serde_json::from_value(state.lock().unwrap().pulls[0].clone()).unwrap();
    let evidence = MergeEvidence {
        topic: TopicProof {
            pull_id: "81".into(),
            head_repository: "42".into(),
            head_branch: transfer::portal_branch(REV, BASE),
            author_id: "363727369".into(),
            base_sha: Some(BASE.into()),
            paper_only: false,
        },
        recovery: false,
        number: 2,
        head: HEAD.into(),
        base: BASE.into(),
    };
    let check = || attempt.check_proof_author(&a, &topic.access, &evidence, true, &canonical);
    assert_eq!(check().await, Err("proof_author_or_write_access_required"));
    state.lock().unwrap().writer = true;
    assert_eq!(check().await, Ok(()));
    state.lock().unwrap().advanced = true;
    assert_eq!(check().await, Err("official_template_revision_changed"));
    state.lock().unwrap().writer = false;
    assert_eq!(
        call(&a, Method::POST, &url, signed(), json!({})).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(state.lock().unwrap().writes.len(), 4);
    let problems = a.store.durable_collection("proofProblems");
    problems.update_one(doc!{"problemId":TOPIC},doc!{"$set":{"repository.url":format!("https://github.com/lean4human-staging/{TOPIC}")}}).await.unwrap();
    assert_eq!(
        read(&a, StatusCode::SERVICE_UNAVAILABLE).await["error"],
        "invalid_proof_registration"
    );
    assert_eq!(state.lock().unwrap().writes.len(), 4);
    a.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn template_upgrade_missing_pr_after_timeout_does_not_resend() {
    let (a, b, state, _server) = fixture().await;
    let url = ENDPOINT.replace("{problemId}", TOPIC);
    state.lock().unwrap().hidden = true;
    for app in [&a, &b] {
        assert_eq!(
            call(app, Method::POST, &url, signed(), json!({})).await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
    state.lock().unwrap().hidden = false;
    assert_eq!(read(&b, StatusCode::OK).await["pullRequestNumber"], 2);
    assert_eq!(state.lock().unwrap().writes.len(), 4);
    a.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn template_upgrade_before_first_solution_is_one_time_and_non_scoring() {
    for t in UNSOLVED {
        let (a, b, provider, _server) = fixture_for(Some(t)).await;
        let url = ENDPOINT.replace("{problemId}", t.name);
        let get = |expected| read_topic(&a, t.name, expected);
        let post = || call(&b, Method::POST, &url, signed(), json!({}));
        let problems = a.store.durable_collection("proofProblems");
        get(StatusCode::FORBIDDEN).await;
        provider.lock().unwrap().writer = true;
        provider.lock().unwrap().advanced = true;
        assert_eq!(post().await.0, StatusCode::CONFLICT);
        provider.lock().unwrap().advanced = false;
        for (path, bad, good) in [
            ("target.digest", "wrong", t.digest),
            ("target.baselineSha", NEXT, t.base),
            ("target.id", "other", "proposition"),
        ] {
            problems
                .update_one(doc! {}, doc! {"$set":{path:bad}})
                .await
                .unwrap();
            assert!(!post().await.0.is_success(), "{path}");
            problems
                .update_one(doc! {}, doc! {"$set":{path:good}})
                .await
                .unwrap();
        }
        problems
            .update_one(
                doc! {},
                doc! {"$set":{"acceptedSolution":{"mergeSha":PROOF}}},
            )
            .await
            .unwrap();
        assert_eq!(post().await.0, StatusCode::CONFLICT);
        problems
            .update_one(doc! {}, doc! {"$unset":{"acceptedSolution":""}})
            .await
            .unwrap();
        assert!(provider.lock().unwrap().writes.is_empty());
        assert_eq!(
            a.store
                .durable_collection(REQUESTS)
                .count_documents(doc! {})
                .await
                .unwrap(),
            0
        );
        let available = get(StatusCode::OK).await;
        assert_eq!(
            available,
            json!({"problemId":t.name,"baseSha":t.base,"templateSha":ROLLOUT,"status":"available"})
        );
        let start = std::time::Instant::now();
        let results = futures_util::future::join_all((0..8).map(|i| {
            call(
                if i % 2 == 0 { &a } else { &b },
                Method::POST,
                &url,
                signed(),
                json!({}),
            )
        }))
        .await;
        eprintln!("{} eight concurrent upgrades {:?}", t.repo, start.elapsed());
        for (code, _, result) in results {
            assert_eq!(code, StatusCode::ACCEPTED, "{result}");
        }
        assert_eq!(
            provider.lock().unwrap().writes,
            ["/git/trees", "/git/commits", "/git/refs", "/pulls"]
        );
        let topic = Topic::load(&a, t.name).await.unwrap();
        let r = &topic.registration;
        let attempt = Attempt {
            registration: r,
            slug: &topic.slug,
            repository: t.repo,
            run: 4,
            attempt: 1,
        };
        let canonical: CanonicalPull =
            serde_json::from_value(provider.lock().unwrap().pulls[0].clone()).unwrap();
        let branch = transfer::portal_branch(ROLLOUT, t.base);
        let citation = doc! {
            "verdict":POLICY_UPGRADE,"officialTemplateRevision":ROLLOUT,"proofSha":HEAD,
            "author":{"githubId":"363727369"},"pullRequestNumber":"2",
            "topicProof":{"headBranch":&branch,"headRepository":t.repo.to_string(),"baseSha":t.base,"authorId":"363727369","pullId":"81"},
            "receiptEvidence":{"workflowKind":TOPIC_SOURCE,"workflowRevision":t.base,"bookTemplateRevision":ROLLOUT,
                "checkerRevision":t.checker,"nextCheckerRevision":crate::provisioning::SOLUTION_PAPER_CHECKER}
        };
        let head = json!({"tree":{"sha":t.tree},"parents":[{"sha":t.base}]});
        assert_eq!(
            check_portal_commit(&canonical, &head, t.base, t.repo),
            Ok(())
        );
        let wrong = json!({"tree":{"sha":NEXT},"parents":[{"sha":t.base}]});
        assert_eq!(
            check_portal_commit(&canonical, &wrong, t.base, t.repo),
            Err(INVALID_UPGRADE)
        );
        let evidence = attempt.merge_evidence(&citation).unwrap();
        let check = || attempt.check_proof_author(&a, &topic.access, &evidence, true, &canonical);
        assert_eq!(check().await, Ok(()));
        provider.lock().unwrap().writer = false;
        assert_eq!(check().await, Err("proof_author_or_write_access_required"));
        provider.lock().unwrap().writer = true;
        provider.lock().unwrap().advanced = true;
        assert_eq!(check().await, Err("official_template_revision_changed"));
        {
            let mut s = provider.lock().unwrap();
            s.moved = true;
            s.pulls[0]["state"] = json!("closed");
            s.pulls[0]["merged_at"] = json!("2027-01-02T10:00:00Z");
            s.pulls[0]["merge_commit_sha"] = json!(LAND);
        }
        let inbox = a.store.proof_attempts().await.unwrap();
        let mut row = r.proof_filter();
        row.extend(doc!{"problemId":t.name,"verifiedReceipt":{"citation":citation},"mergeStatus":"success","mergeCommitSha":LAND});
        inbox.insert_one(row).await.unwrap();
        let merged = get(StatusCode::OK).await;
        assert_eq!(merged["status"], "merged", "{merged}");
        assert_eq!(merged["mergeCommitSha"], LAND);
        assert_eq!(post().await.2, merged);
        assert_eq!(provider.lock().unwrap().writes.len(), 4);
        assert_eq!(
            r.repository_owner(&topic.access, &topic.slug, inbox, LAND, false)
                .await
                .unwrap(),
            None
        );
        assert!(!problems
            .find_one(doc! {})
            .await
            .unwrap()
            .unwrap()
            .contains_key("acceptedSolution"));
        provider.lock().unwrap().writer = false;
        get(StatusCode::FORBIDDEN).await;

        // The next accepted proof, not the maintenance bot, owns the first solution.
        let mut proof = r.proof_filter();
        proof.extend(doc! {"problemId":t.name,"verifiedReceipt":{"citation":{
            "verdict":"proved","proofSha":PROOF,"pullRequestNumber":"3","author":{"githubId":"29"},
            "receiptEvidence":{"workflowKind":TOPIC_SOURCE,"workflowRevision":LAND}
        }}});
        inbox.insert_one(proof).await.unwrap();
        let history = || r.repository_owner(&topic.access, &topic.slug, inbox, ROOT, false);
        assert_eq!(history().await.unwrap().as_deref(), Some("29"));
        let original = doc! {"mergeCommitSha":LAND};
        for (path, bad, good) in [
            ("verifiedReceipt.citation.topicProof.pullId", "88", "81"),
            (
                "verifiedReceipt.citation.topicProof.headRepository",
                "42",
                &t.repo.to_string(),
            ),
            (
                "verifiedReceipt.citation.receiptEvidence.checkerRevision",
                NEXT,
                t.checker,
            ),
            (
                "verifiedReceipt.citation.receiptEvidence.nextCheckerRevision",
                NEXT,
                crate::provisioning::SOLUTION_PAPER_CHECKER,
            ),
            (
                "verifiedReceipt.citation.officialTemplateRevision",
                REV,
                ROLLOUT,
            ),
            ("mergeStatus", "pending", "success"),
        ] {
            inbox
                .update_one(original.clone(), doc! {"$set":{path:bad}})
                .await
                .unwrap();
            assert_eq!(history().await, Err(OWNER_UNVERIFIED), "{path}");
            inbox
                .update_one(original.clone(), doc! {"$set":{path:good}})
                .await
                .unwrap();
        }
        assert_eq!(history().await.unwrap().as_deref(), Some("29"));
        a.store.db.drop().await.unwrap();
    }
}
