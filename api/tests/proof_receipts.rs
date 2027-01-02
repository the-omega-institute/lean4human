use super::*;
use crate::provisioning::{
    DIAGNOSTICS_CHECKER, FORK_CHECKER, INDEX_COVERAGE_CHECKER, MODULE_CACHE_CHECKER,
    RECEIPT_INDEX_CHECKER, RUN_UPSTREAM_CHECKER, SHARED_IMAGE_CHECKER, SITE_REVIEW_CHECKER,
    SIX_HOUR_PROOF_CHECKER, VERIFIED_FORK_CHECKER,
};
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use mongodb::bson::oid::ObjectId;
use std::{
    io::Write,
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
};
use tokio::{sync::Semaphore, time::Instant};
use tower::ServiceExt;

#[test]
fn title_erratum_only_replaces_the_manuscript_headings() {
    let old = "# Old English\n\n## Source\n\nOriginal citation.\n\n## 中文题面\n\n原命题。\n";
    let corrected = "# New English\n\n## Source\n\nOriginal citation.\n\n## 中文题名\n\n新题名\n\n## 中文题面\n\n原命题。\n";
    assert_eq!(
        corrected_readme_titles(old, "New English", "新题名").as_deref(),
        Some(corrected)
    );
    assert_eq!(
        corrected_readme_titles(corrected, "New English", "新题名").as_deref(),
        Some(corrected)
    );
    assert_eq!(corrected_readme_titles(old, " ", "新题名"), None);
    assert_eq!(
        corrected_readme_titles(old, "New English", "题名\n替换正文"),
        None
    );
    assert_eq!(
        corrected_readme_titles("# No Chinese section\n", "New", "新"),
        None
    );
    assert_eq!(
        corrected_readme_titles(
            &old.replace("原命题。", "额外\n## 中文题面\n\n文字"),
            "New",
            "新"
        ),
        None
    );
    let ambiguous = corrected.replace("新题名\n", "新题名\n附加文字\n");
    assert_eq!(corrected_readme_titles(&ambiguous, "New", "新"), None);
}

const MOCK: &str = include_str!("fixtures/proof-receipt-provider.json");
const SLUG: &str = "the-omega-institute/lean4human-prover-example-a008365";
const PROBLEM_ID: &str = "L4H-20261202-120102-ABCD-DetlefsSequence";
const REPOSITORY: u64 = 1479996813;
const RUN: u64 = 46772912669;
const LATER_RUN: u64 = RUN + 1;
const WORKFLOW: u64 = 437662047;
const ARTIFACT: u64 = 123456;
const BASE: &str = "075a0befad859168dcd795fdf7769f2f05bdd6c3";
const HEAD: &str = "e8dfe6f879e5d286109d14677ed9c1c301467740";
const LATER_HEAD: &str = "a8dfe6f879e5d286109d14677ed9c1c301467740";
const LATER_SUITE: &str = "CS_fixture_second_run";
const LATER_NODE: &str = "WFR_fixture_second_run";
const LATER_ARTIFACT: u64 = 123457;
const TARGET: &str = "detlefs-a008365";
const DIGEST: &str = "c40c9b0d14e28bd1e6bbf8c5876b3b0c8f408bed7b4be0438f966a1a72c89c4e";

#[tokio::test]
async fn proof_reads_log_provider_failures_without_changing_outcomes() {
    use summer::tracing::instrument::WithSubscriber;

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let fixture = axum::Router::new()
        .route(
            "/graphql",
            axum::routing::post(|| async {
                (
                    [("x-github-request-id", "BEAD:1234")],
                    axum::Json(json!({"data": null, "errors": [{
                        "type": "FORBIDDEN",
                        "message": "private fixture details"
                    }]})),
                )
            }),
        )
        .route(
            "/repos/lean4human/example/artifact",
            axum::routing::get(|| async {
                (
                    [("x-github-request-id", "CDEF:6789")],
                    "private artifact body",
                )
            }),
        );
    let server = tokio::spawn(async move { axum::serve(listener, fixture).await });
    // Parallel API tests can emit the shared timing callsite on other threads.
    // Establish the application dispatcher before registering this local capture.
    summer::log::install_bootstrap_logger();
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(move || writer.clone())
        .finish();
    let client = reqwest::Client::new();
    async {
        let failure = graphql::<Graphql<SourceData>>(
            RequestBuilder::external(client.post(format!("{origin}/graphql"))),
            "workflowSource",
            |reply| (!reply.errors.is_empty()).then_some(reply.errors.as_slice()),
            "workflow_source_unavailable",
        )
        .await;
        assert_eq!(failure.err(), Some("workflow_source_unavailable"));
        let request = client.get(format!("{origin}/repos/lean4human/example/artifact"));
        let response = provider_response(
            RequestBuilder::external(request),
            StatusCode::OK,
            "artifact_download_failed",
        )
        .await
        .unwrap();
        assert_eq!(
            bounded(response, 4).await.unwrap_err(),
            "github_response_too_large"
        );
    }
    .with_subscriber(subscriber)
    .await;
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    let bytes = capture.0.lock().unwrap();
    let raw = std::str::from_utf8(&bytes).unwrap();
    assert!(!raw.contains("private "));
    let events: Vec<Value> = raw
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let [graphql_timing, event, read_timing, artifact] = events.as_slice() else {
        panic!("{raw}")
    };
    for (sample, operation) in [
        (graphql_timing, "github_graphql_headers"),
        (read_timing, "github_rest_read_headers"),
    ] {
        assert_eq!(sample["fields"]["event"], "operation_timing");
        assert_eq!(sample["fields"]["operation"], operation);
        assert_eq!(sample["fields"]["outcome"], "http_2xx");
    }
    assert_eq!(event["fields"]["operation"], "workflowSource");
    assert_eq!(event["fields"]["http_status"], 200);
    assert_eq!(event["fields"]["github_request_id"], "BEAD:1234");
    assert_eq!(event["fields"]["github_reason"], "forbidden");
    assert_eq!(artifact["fields"]["http_status"], 200);
    assert_eq!(artifact["fields"]["github_request_id"], "CDEF:6789");
    assert_eq!(artifact["fields"]["details"], "github_response_too_large");
}

fn registration_document() -> Document {
    doc! {
        "problemId": PROBLEM_ID, "stage": "ready",
        "title": "Detlefs sequence", "statement": "The fixture proposition",
        "source": "", "assumptions": "", "leanStatement": "True",
        "target": {"id": TARGET, "digest": DIGEST, "baselineSha": BASE,
                   "sourcePath": "Target.lean", "proofPath": "Proof.lean"},
        "repository": {"id": REPOSITORY.to_string(), "installationId": "20", "url": format!("https://github.com/{SLUG}")}
    }
}

fn registration() -> Registration {
    Registration::read(&registration_document()).unwrap()
}

#[tokio::test]
async fn closure_reads_all_pages_then_checks_only_unresolved_pulls() {
    use crate::provisioning::tests::github_at;
    use axum::{extract::Request as HttpRequest, response::IntoResponse, Json, Router};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let github = github_at(
        format!("http://{}/", listener.local_addr().unwrap())
            .parse()
            .unwrap(),
    );
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let broken_link = Arc::new(AtomicBool::new(false));
    let provider = Router::new().fallback({
        let calls = calls.clone();
        let broken_link = broken_link.clone();
        move |request: HttpRequest| {
            let calls = calls.clone();
            let broken_link = broken_link.clone();
            async move {
                let path = request.uri().path();
                if path == "/app/installations/20/access_tokens" {
                    return (StatusCode::CREATED, Json(json!({"token":"fixture"}))).into_response();
                }
                let suffix = path.strip_prefix(&format!("/repos/{SLUG}/")).unwrap();
                let pull = |number: u64, author: u64| json!({
                    "number":number, "state":"open", "base":{"ref":"main", "sha":BASE, "repo":{"id":REPOSITORY}},
                    "user":{"id":author, "login":"contributor"}
                });
                if suffix == "pulls" {
                    let params = url::form_urlencoded::parse(request.uri().query().unwrap().as_bytes())
                        .into_owned().collect::<std::collections::HashMap<_, _>>();
                    assert_eq!(params["per_page"], "100");
                    let page = params["page"].parse::<u64>().unwrap();
                    calls.lock().unwrap().push(format!("list {page}"));
                    let (start, mut link) = match page {
                        1 => (1, "</pulls?page=2>; rel=\"next\""),
                        2 => (101, "</pulls?page=1>; rel=\"prev\""),
                        _ => panic!("unexpected PR page {page}")
                    };
                    if page == 2 && broken_link.load(Ordering::SeqCst) {
                        link = "incomplete";
                    }
                    let rows: Vec<_> = (start..start + 100).map(|number| match number {
                        2 => json!({"number":2}),
                        3 => {
                            let mut other_repo = pull(3, 234);
                            other_repo["base"]["repo"]["id"] = json!(REPOSITORY + 1);
                            other_repo
                        }
                        101 => pull(101, 999),
                        _ => pull(number, 234),
                    }).collect();
                    return ([("link", link)], Json(rows)).into_response();
                }
                let method = request.method().as_str();
                calls.lock().unwrap().push(format!("{method} {suffix}"));
                let value = match (method, suffix) {
                    ("GET", "pulls/2") => pull(2, 234),
                    ("GET", "pulls/3") => pull(3, 234),
                    ("GET", "pulls/101") => pull(101, 999),
                    ("GET", "collaborators/contributor/permission") =>
                        json!({"permission":"read", "user":{"id":999}}),
                    ("PATCH", "pulls/101") => json!({"number":101, "state":"closed", "base":{"repo":{"id":REPOSITORY}}}),
                    _ => panic!("unexpected {method} {suffix}"),
                };
                Json(value).into_response()
            }
        }
    });
    let server = tokio::spawn(async move { axum::serve(listener, provider).await });
    let access = github.proof_access("20", REPOSITORY).await.unwrap();
    let registration = registration();
    let run = || registration.close_ineligible_pulls(&access, SLUG, REPOSITORY, "234", None);
    run().await.unwrap();
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "list 1",
            "list 2",
            "GET pulls/2",
            "GET pulls/3",
            "GET pulls/101",
            "GET collaborators/contributor/permission",
            "PATCH pulls/101",
        ]
    );
    calls.lock().unwrap().clear();
    broken_link.store(true, Ordering::SeqCst);
    assert_eq!(run().await.unwrap_err(), "invalid_github_response");
    assert_eq!(*calls.lock().unwrap(), ["list 1", "list 2"]);
    calls.lock().unwrap().clear();
    registration
        .close_ineligible_pulls(&access, SLUG, REPOSITORY, "234", Some(&[2]))
        .await
        .unwrap();
    assert_eq!(*calls.lock().unwrap(), ["GET pulls/2"]);
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}

fn attempt(registration: &Registration) -> Attempt<'_> {
    Attempt {
        registration,
        slug: SLUG,
        repository: REPOSITORY,
        run: RUN,
        attempt: 1,
    }
}

fn fork_fixture() -> Value {
    let mut fixture: Value = serde_json::from_str(MOCK).unwrap();
    let overrides = fixture["fork"]["attempt"].as_object().unwrap().clone();
    fixture["attempt"]
        .as_object_mut()
        .unwrap()
        .extend(overrides);
    fixture["artifact"]["workflow_run"]["head_repository_id"] =
        fixture["attempt"]["head_repository"]["id"].clone();
    fixture
}

fn original_identity() -> Value {
    json!({
        "repository": SLUG, "pull_request": 4, "contributor": "fixture-author",
        "contributor_id": 234, "base": BASE, "head": HEAD, "harness_revision": CHECKER
    })
}

fn archive(fixture: &Value, verdict: &str, log: &[u8]) -> Vec<u8> {
    archive_with_identity(fixture, verdict, log, original_identity())
}

fn archive_with_identity(fixture: &Value, verdict: &str, log: &[u8], identity: Value) -> Vec<u8> {
    let (plan, receipt) = proof_documents(fixture, verdict, identity);
    proof_zip(&plan, &receipt, log)
}

fn proof_documents(fixture: &Value, verdict: &str, identity: Value) -> (Value, Value) {
    let target = &fixture["registry"]["targets"][TARGET];
    let plan = json!({
        "schema": SCHEMA, "identity": identity, "branch": "main", "maintenance": false,
        "shards": [{
            "id": TARGET, "target": target, "environment": fixture["registry"]["environment"],
            "input_digest": DIGEST, "environment_files": {"lean-toolchain": DIGEST},
            "verification": {"target_digest": DIGEST, "toolchain": "fixture-toolchain"}
        }]
    });
    let receipt = json!({
        "schema": SCHEMA, "identity": identity, "target": TARGET, "kind": target["kind"],
        "source": target["source"], "input_digest": DIGEST,
        "receipt": {"verdict": verdict, "target_digest": DIGEST, "solution_digest": DIGEST, "toolchain": "fixture-toolchain"},
        "comparison": {
            "backend": "lean-lake-comparator.v1", "sandboxed": true, "lean_kernel": true, "nanoda": true,
            "target_digest": DIGEST, "solution_digest": DIGEST, "toolchain": "fixture-toolchain",
            "report_digest": hash(b"original kernel result")
        }
    });
    (plan, receipt)
}

fn proof_zip(plan: &Value, receipt: &Value, log: &[u8]) -> Vec<u8> {
    zip_artifact([
        ("plan.json", serde_json::to_vec(plan).unwrap()),
        (
            "proof-output/receipt.json",
            serde_json::to_vec(receipt).unwrap(),
        ),
        ("proof-output/kernel.log", log.to_vec()),
    ])
}

fn upgrade_archive(fixture: &Value, identity: Value) -> Vec<u8> {
    let plan = json!({
        "schema": SCHEMA, "identity": identity, "branch": "main", "maintenance": true,
        "shards": [],
    });
    let elaboration = json!({
        "schema": "mathesis.target-elaboration.v1",
        "closed_prop_guard": true,
        "environment": fixture["registry"]["environment"],
        "targets": {TARGET: DIGEST},
        "checked_at": "2026-12-01T23:46:00Z",
        "environment_files": {
            "lake-manifest.json": DIGEST, "lakefile.toml": DIGEST, "lean-toolchain": DIGEST
        },
    });
    zip_artifact([
        ("plan.json", serde_json::to_vec(&plan).unwrap()),
        (
            "proof-output/elaboration.json",
            serde_json::to_vec(&elaboration).unwrap(),
        ),
    ])
}

fn zip_artifact<const N: usize>(files: [(&str, Vec<u8>); N]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file(name, opts).unwrap();
        writer.write_all(&bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

// A blocked decoder on a single-thread Tokio runtime would prevent either HTTP route from answering.
#[tokio::test(flavor = "current_thread")]
async fn concurrent_receipt_decoding_keeps_health_and_public_routes_responsive() {
    let app = Application::new(
        serde_json::from_str(include_str!("../../app.config.json")).unwrap(),
        &Settings::default(),
    )
    .await
    .unwrap();
    let routes = router(app).await.unwrap();
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let proof = archive(&fixture, "proved", &vec![b'k'; MAX_LOG]);
    let upgrade = upgrade_archive(&fixture, original_identity());
    let (active, mut started) = tokio::sync::mpsc::unbounded_channel();
    let mut release = Vec::new();
    let mut decoders = Vec::new();
    for (bytes, maintenance) in [(proof, false), (upgrade, true)] {
        let active = active.clone();
        let (done, resume) = std::sync::mpsc::channel();
        release.push(done);
        decoders.push(tokio::spawn(decode_artifact(bytes, move |archive| {
            active.send(()).unwrap();
            // The timeout bounds the test if decoding is accidentally returned to the request thread.
            resume
                .recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| "request_scheduler_blocked")?;
            if maintenance {
                read_upgrade_entries(archive).map(|_| ())
            } else {
                read_proof_entries(archive).map(|_| ())
            }
        })));
    }
    started.recv().await.unwrap();
    started.recv().await.unwrap();
    let sample = || async {
        let mut elapsed = Vec::new();
        for path in ["/api/healthz", "/api/app"] {
            let start = Instant::now();
            let response = routes
                .clone()
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let json: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap())
                    .unwrap();
            assert_eq!(status, StatusCode::OK);
            if path == "/api/healthz" {
                assert_eq!(json["status"], "ok");
            } else {
                assert!(json["name"].is_string());
            }
            elapsed.push((path, start.elapsed()));
        }
        elapsed
    };
    let waiting = sample().await;
    for done in release {
        done.send(()).unwrap();
    }
    let decoding = sample().await;
    for task in decoders {
        task.await.unwrap().unwrap();
    }
    let idle = sample().await;
    eprintln!("in-process Axum with 2 receipt workers, waiting={waiting:?}, released={decoding:?}, idle={idle:?}");
    assert_eq!(
        decode_artifact(vec![0], read_proof_entries).await.err(),
        Some("invalid_original_artifact")
    );
    assert_eq!(
        decode_artifact(vec![0], read_upgrade_entries).await.err(),
        Some(INVALID_UPGRADE)
    );
}

#[test]
fn upstream_proofs_are_bound_to_their_run_and_the_fixed_mathlib_target() {
    let mut fixture: Value = serde_json::from_str(MOCK).unwrap();
    fixture["registry"]["harness_revision"] = json!(RUN_UPSTREAM_CHECKER);
    let registration = registration();
    let attempt = attempt(&registration);
    let mut run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    run.path = PROOF_WORKFLOW.into();
    run.event = "pull_request_target".into();
    let mut identity = original_identity();
    identity["harness_revision"] = json!(RUN_UPSTREAM_CHECKER);
    let (mut plan, receipt) = proof_documents(&fixture, "proved", identity);
    let check = |plan: &Value, receipt: &Value| {
        check_archive(
            &attempt,
            &run,
            None,
            serde_json::from_value(fixture["registry"].clone()).unwrap(),
            read_proof_entries(&proof_zip(plan, receipt, b"original kernel result"))?,
        )
        .map(|(receipt, verdict)| (receipt.upstream_revision, verdict.as_str()))
    };
    assert_eq!(check(&plan, &receipt), Err("target_binding_mismatch"));
    plan["shards"][0]["upstream_mode"] = json!("disabled");
    assert_eq!(check(&plan, &receipt), Ok((None, "proved")));
    let proof = |revision: &str, modules: &[&str]| {
        let mut plan = plan.clone();
        let shard = &mut plan["shards"][0];
        shard["upstream_mode"] = json!("trureturing");
        let owners: BTreeMap<_, _> = modules.iter().map(|m| (m, "trureturing")).collect();
        shard["upstream"] =
            json!({"revision":revision,"modules":modules,"module_packages":owners,"packages":[]});
        let mut receipt = receipt.clone();
        receipt["upstream_revision"] = json!(revision);
        if !modules.is_empty() {
            let pin = json!({"name":"trureturing","url":TRURETURING_URL,"revision":revision});
            receipt["receipt"]["library_use"] = json!({
                "libraries":[pin], "declarations":[], "total":0, "complete":true
            });
            let mut library = pin;
            library["roots"] = json!(["D5"]);
            shard["environment"]["libraries"] = json!([library]);
        }
        (plan, receipt)
    };
    for revision in [BASE, HEAD] {
        for modules in [vec![], vec!["D5.Example"]] {
            let (plan, receipt) = proof(revision, &modules);
            assert_eq!(
                check(&plan, &receipt),
                Ok((Some(revision.to_owned()), "proved"))
            );
        }
    }
    let (first, first_receipt) = proof(BASE, &["D5.Example"]);
    let (later, later_receipt) = proof(HEAD, &["D5.Example"]);
    let invalid = Err("target_binding_mismatch");
    let mut dependency = later.clone();
    let mut report = later_receipt.clone();
    let shard = &mut dependency["shards"][0];
    let omega = json!({"name":"omegamath","url":"https://github.com/the-omega-institute/omegamath","revision":BASE});
    let omega_module = "OmegaMath.Algebra.Group.Basic";
    shard["upstream"]["modules"] = json!([omega_module]);
    shard["upstream"]["module_packages"] = json!({omega_module:"omegamath"});
    shard["upstream"]["packages"] = json!([omega]);
    shard["upstream"]["packages"][0]["url"] =
        json!("https://github.com/the-omega-institute/omegamath.git");
    report["receipt"]["library_use"]["libraries"] = json!([omega]);
    let mut library = omega;
    library["roots"] = json!(["OmegaMath"]);
    shard["environment"]["libraries"] = json!([library]);
    assert_eq!(
        check(&dependency, &report),
        Ok((Some(HEAD.to_owned()), "proved"))
    );
    let mut both = dependency.clone();
    both["shards"][0]["upstream"]["modules"] = json!(["D5.Example", omega_module]);
    both["shards"][0]["upstream"]["module_packages"]["D5.Example"] = json!("trureturing");
    both["shards"][0]["environment"]["libraries"]
        .as_array_mut()
        .unwrap()
        .push(later["shards"][0]["environment"]["libraries"][0].clone());
    let mut both_report = report.clone();
    both_report["receipt"]["library_use"]["libraries"]
        .as_array_mut()
        .unwrap()
        .push(later_receipt["receipt"]["library_use"]["libraries"][0].clone());
    assert_eq!(
        check(&both, &both_report),
        Ok((Some(HEAD.to_owned()), "proved"))
    );
    assert_eq!(check(&both, &report), invalid);

    let mut reexport = later.clone();
    reexport["shards"][0]["upstream"]["packages"] =
        dependency["shards"][0]["upstream"]["packages"].clone();
    let mut reexport_report = later_receipt.clone();
    let usage = &mut reexport_report["receipt"]["library_use"];
    usage["libraries"]
        .as_array_mut()
        .unwrap()
        .push(report["receipt"]["library_use"]["libraries"][0].clone());
    assert_eq!(check(&reexport, &reexport_report), invalid);
    reexport_report["receipt"]["library_use"]["declarations"] = json!([{
        "library":"omegamath", "module":omega_module, "name":"OmegaMath.groupLemma"
    }]);
    reexport_report["receipt"]["library_use"]["total"] = json!(1);
    assert_eq!(
        check(&reexport, &reexport_report),
        Ok((Some(HEAD.to_owned()), "proved"))
    );
    reexport_report["receipt"]["library_use"]["libraries"][1]["revision"] = json!(HEAD);
    assert_eq!(check(&reexport, &reexport_report), invalid);
    let mut substituted = dependency.clone();
    substituted["shards"][0]["upstream"]["packages"][0]["revision"] = json!(HEAD);
    assert_eq!(check(&substituted, &report), invalid);
    let mut disabled = dependency.clone();
    disabled["shards"][0]["upstream_mode"] = json!("disabled");
    assert_eq!(check(&disabled, &report), invalid);
    assert_eq!(check(&later, &first_receipt), invalid);
    assert_eq!(check(&first, &later_receipt), invalid);
    let mut missing = later_receipt.clone();
    missing.as_object_mut().unwrap().remove("upstream_revision");
    assert_eq!(check(&later, &missing), invalid);
    let mut missing_use = later_receipt.clone();
    missing_use["receipt"]
        .as_object_mut()
        .unwrap()
        .remove("library_use");
    assert_eq!(check(&later, &missing_use), invalid);
    for (field, value) in [
        ("mathlib_revision", json!(HEAD)),
        ("lean_toolchain", json!("unstable")),
    ] {
        let mut changed = later.clone();
        changed["shards"][0]["environment"][field] = value;
        assert_eq!(check(&changed, &later_receipt), invalid);
    }
    for (field, value) in [
        ("name", "other"),
        ("url", "https://github.com/visitor/trureturing"),
        ("revision", "dev"),
    ] {
        let mut changed = later.clone();
        let mut receipt = later_receipt.clone();
        changed["shards"][0]["environment"]["libraries"][0][field] = json!(value);
        receipt["receipt"]["library_use"]["libraries"][0][field] = json!(value);
        if field == "revision" {
            changed["shards"][0]["upstream"]["revision"] = json!(value);
            receipt["upstream_revision"] = json!(value);
        }
        assert_eq!(check(&changed, &receipt), invalid);
    }
    let mut wrong_modules = later.clone();
    wrong_modules["shards"][0]["upstream"]["modules"] = json!(["Trureturing.Example"]);
    assert_eq!(check(&wrong_modules, &later_receipt), invalid);
    wrong_modules["shards"][0]["upstream"]["modules"] = json!([]);
    assert_eq!(check(&wrong_modules, &later_receipt), invalid);
    assert_eq!(
        check(&first, &first_receipt),
        Ok((Some(BASE.to_owned()), "proved"))
    );

    // The stored citation carries the bound compiler report next to its upstream commit.
    let cited = |plan: &Value, receipt: &Value| {
        let (receipt, _) = check_archive(
            &attempt,
            &run,
            None,
            serde_json::from_value(fixture["registry"].clone()).unwrap(),
            read_proof_entries(&proof_zip(plan, receipt, b"original kernel result")).unwrap(),
        )
        .unwrap();
        let mut citation = Document::new();
        cite_upstream(
            &mut citation,
            receipt.upstream_revision.as_deref(),
            receipt.receipt.library_use.as_ref(),
        )
        .unwrap();
        serde_json::to_value(&citation).unwrap()
    };
    let mut bound_report = reexport_report.clone();
    bound_report["receipt"]["library_use"]["libraries"][1]["revision"] = json!(BASE);
    assert_eq!(
        cited(&reexport, &bound_report),
        json!({
            "trureturingRevision": HEAD,
            "libraryUse": {
                "libraries": [
                    {"name":"trureturing","url":TRURETURING_URL,"revision":HEAD},
                    {"name":"omegamath","url":"https://github.com/the-omega-institute/omegamath","revision":BASE}
                ],
                "declarations": [{
                    "library":"omegamath", "module":omega_module, "name":"OmegaMath.groupLemma"
                }],
                "total": 1,
                "complete": true
            },
        })
    );
    let (unused, unused_receipt) = proof(HEAD, &[]);
    assert_eq!(
        cited(&unused, &unused_receipt),
        json!({"trureturingRevision": HEAD})
    );
    assert_eq!(cited(&plan, &receipt), json!({}));
}

#[test]
fn large_proof_plan_keeps_module_bytes_separate_from_evidence() {
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let registration = registration();
    let attempt = attempt(&registration);
    let run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    let log = b"original kernel result";
    let check = |plan: &Value, receipt: &Value, log: &[u8]| {
        let archive = proof_zip(plan, receipt, log);
        assert!(archive.len() < MAX_ARCHIVE);
        let started = Instant::now();
        let entries = read_proof_entries(&archive)?;
        eprintln!(
            "plan decode {:?} for {} compressed bytes",
            started.elapsed(),
            archive.len()
        );
        check_archive(
            &attempt,
            &run,
            None,
            serde_json::from_value(fixture["registry"].clone()).unwrap(),
            entries,
        )
        .map(|(_, verdict)| verdict.as_str())
    };
    let (mut plan, mut receipt) = proof_documents(&fixture, "proved", original_identity());
    assert_eq!(check(&plan, &receipt, log), Ok("proved"));
    let module = |n| json!({"Proof": "a".repeat(n)});
    plan["shards"][0]["verification"]["modules"] = module(0);
    let overhead = serde_json::to_vec(&plan).unwrap().len();
    for plan_size in [4_236_682, 7_397_016, 8_353_423] {
        plan["shards"][0]["verification"]["modules"] = module(plan_size - overhead);
        assert_eq!(
            check(&plan, &receipt, log),
            Ok("proved"),
            "plan bytes {plan_size}"
        );
    }
    assert_eq!(
        check(&plan, &receipt, b"changed"),
        Err("receipt_evidence_mismatch")
    );
    let invalid = Err("invalid_original_artifact");
    plan["shards"][0]["verification"]["modules"] = module(8 * 1024 * 1024);
    assert_eq!(check(&plan, &receipt, log), invalid);
    plan["shards"][0]["verification"]["modules"] = json!("a".repeat(MAX_JSON));
    assert_eq!(check(&plan, &receipt, log), invalid);
    plan["shards"][0]["verification"]["modules"] = module(128);
    plan["padding"] = json!("a".repeat(MAX_JSON));
    assert_eq!(check(&plan, &receipt, log), invalid);
    receipt["padding"] = plan["padding"].take();
    assert_eq!(check(&plan, &receipt, log), invalid);
}

#[test]
fn compiler_evidence_requires_the_registered_workflow_and_allowed_axioms() {
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let registration = registration();
    let attempt = attempt(&registration);
    let mut run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    run.path = PROOF_WORKFLOW.into();
    run.event = "pull_request_target".into();
    let current: Value =
        serde_json::from_str(include_str!("fixtures/mathesis/template-contract.json")).unwrap();
    let revision = &current["registry"]["harness_revision"];
    let check = |plan: &Value, receipt: &Value| {
        let mut registry = fixture["registry"].clone();
        registry["harness_revision"] = plan["identity"]["harness_revision"].clone();
        let archive = proof_zip(plan, receipt, b"original kernel result");
        check_archive(
            &attempt,
            &run,
            None,
            serde_json::from_value(registry).unwrap(),
            read_proof_entries(&archive)?,
        )
        .map(|(_, result)| result.as_str())
    };
    for verdict in ["proved", "disproved"] {
        let mut identity = original_identity();
        identity["harness_revision"] = revision.clone();
        let (mut plan, mut receipt) = proof_documents(&fixture, verdict, identity);
        plan["shards"][0]["upstream_mode"] = json!("disabled");
        let rejected = Err("receipt_evidence_mismatch");
        assert_eq!(check(&plan, &receipt), rejected);
        receipt["comparison"]["backend"] = json!("lean-compiler.v1");
        receipt["comparison"]["sandboxed"] = json!(false);
        receipt["comparison"]["lean_kernel"] = json!(false);
        receipt["comparison"]["nanoda"] = json!(false);
        assert_eq!(check(&plan, &receipt), rejected);
        receipt["receipt"]["axioms"] = json!(["sorryAx"]);
        assert_eq!(check(&plan, &receipt), rejected);
        receipt["receipt"]["axioms"] = json!(["propext"]);
        assert_eq!(check(&plan, &receipt), Ok(verdict));
        for prior in [
            crate::provisioning::SOLUTION_PAPER_CHECKER,
            crate::provisioning::SERIALIZED_PUBLISHER,
        ] {
            let mut previous = plan.clone();
            let mut prior_receipt = receipt.clone();
            previous["identity"]["harness_revision"] = json!(prior);
            assert_eq!(check(&previous, &receipt), Err("receipt_identity_mismatch"));
            prior_receipt["identity"] = previous["identity"].clone();
            assert_eq!(check(&previous, &prior_receipt), Ok(verdict));
        }
        for field in ["lean_kernel", "sandboxed"] {
            let mut altered = receipt.clone();
            altered["comparison"][field] = json!(true);
            assert_eq!(check(&plan, &altered), rejected);
        }
        let mut altered = receipt.clone();
        altered["comparison"]["target_digest"] = json!(hash(b"another target"));
        assert_eq!(check(&plan, &altered), rejected);
        plan["identity"]["harness_revision"] = json!(RUN_UPSTREAM_CHECKER);
        receipt["identity"] = plan["identity"].clone();
        assert_eq!(check(&plan, &receipt), rejected);
    }
}

#[test]
fn lean_receipts_ignore_nanoda_but_still_require_sandboxed_kernel_evidence() {
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let registration = registration();
    let attempt = attempt(&registration);
    let run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    let pull = attempt.check_pull(&run).unwrap();
    for verdict in ["proved", "disproved"] {
        let (plan, mut receipt) = proof_documents(&fixture, verdict, original_identity());
        let verify = |receipt: &Value| {
            let archive = proof_zip(&plan, receipt, b"original kernel result");
            check_archive(
                &attempt,
                &run,
                pull,
                serde_json::from_value(fixture["registry"].clone()).unwrap(),
                read_proof_entries(&archive)?,
            )
            .map(|(_, result)| result.as_str().to_owned())
        };
        for nanoda in [true, false] {
            receipt["comparison"]["nanoda"] = json!(nanoda);
            assert_eq!(verify(&receipt).as_deref(), Ok(verdict));
        }
        receipt["comparison"]
            .as_object_mut()
            .unwrap()
            .remove("nanoda");
        assert_eq!(verify(&receipt).as_deref(), Ok(verdict));
        for field in ["lean_kernel", "sandboxed"] {
            let mut invalid = receipt.clone();
            invalid["comparison"][field] = json!(false);
            assert_eq!(verify(&invalid), Err("receipt_evidence_mismatch"));
            invalid["comparison"].as_object_mut().unwrap().remove(field);
            assert_eq!(verify(&invalid), Err("invalid_original_artifact"));
        }
    }
}

#[test]
fn exact_source_and_pinned_receipt_are_required() {
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let registration = registration();
    let attempt = attempt(&registration);
    let run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    let source = &fixture["source"]["data"]["node"];
    assert!(attempt
        .check_source(&run, &serde_json::from_value(source.clone()).unwrap())
        .is_ok());
    for (field, value) in [
        ("/workflowRun/runAttempt", json!(2)),
        ("/workflowRun/file/repositoryName", json!(SLUG)),
        (
            "/workflowRun/file/repositoryFileUrl",
            json!(format!("https://github.com/{SOURCE}/blob/main/{PATH}")),
        ),
        ("/app/databaseId", json!(7)),
    ] {
        let mut changed = source.clone();
        *changed.pointer_mut(field).unwrap() = value;
        assert!(attempt
            .check_source(&run, &serde_json::from_value(changed).unwrap())
            .is_err());
    }
    for (repository, expected) in [
        (ORGANIZATION_SOURCE, true),
        ("visitor/copied-policy", false),
    ] {
        let candidate = serde_json::to_string(source)
            .unwrap()
            .replace(SOURCE, repository);
        let suite = serde_json::from_str(&candidate).unwrap();
        assert_eq!(attempt.check_source(&run, &suite).is_ok(), expected);
    }
    let pull = attempt.check_pull(&run).unwrap();
    let registry = || serde_json::from_value(fixture["registry"].clone()).unwrap();
    for verdict in ["proved", "disproved"] {
        let archive = archive(&fixture, verdict, b"original kernel result");
        assert_eq!(
            check_archive(
                &attempt,
                &run,
                pull,
                registry(),
                read_proof_entries(&archive).unwrap()
            )
            .unwrap()
            .1
            .as_str(),
            verdict
        );
    }
    let wrong_log = archive(&fixture, "proved", b"wrong kernel result");
    assert_eq!(
        check_archive(
            &attempt,
            &run,
            pull,
            registry(),
            read_proof_entries(&wrong_log).unwrap()
        )
        .err(),
        Some("receipt_evidence_mismatch")
    );
    let mut wrong_environment = fixture.clone();
    wrong_environment["registry"]["environment"]["lean_toolchain"] = json!("other");
    let wrong_environment = archive(&wrong_environment, "proved", b"original kernel result");
    assert_eq!(
        check_archive(
            &attempt,
            &run,
            pull,
            registry(),
            read_proof_entries(&wrong_environment).unwrap()
        )
        .err(),
        Some("target_binding_mismatch")
    );
}

#[test]
fn topic_source_uses_attempt_and_workflow_path_independent_of_pr_head_link() {
    let fixture = fork_fixture();
    let registration = registration();
    let attempt = attempt(&registration);
    let mut run = fixture["attempt"].clone();
    run["path"] = json!(PROOF_WORKFLOW);
    run["event"] = json!("pull_request_target");
    let run: Run = serde_json::from_value(run).unwrap();
    let mut source = fixture["source"]["data"]["node"].clone();
    source["workflowRun"]["event"] = json!("pull_request_target");
    source["workflowRun"]["workflow"]["resourcePath"] =
        json!(format!("/{SLUG}/actions/workflows/paper-proof.yml"));
    source["workflowRun"]["file"] = json!({
        "path": PROOF_WORKFLOW, "repositoryName": SLUG,
        "repositoryFileUrl": format!("https://github.com/{SLUG}/blob/{HEAD}/{PROOF_WORKFLOW}")
    });
    let source = serde_json::from_value(source).unwrap();
    assert_eq!(attempt.check_source(&run, &source), Ok(TOPIC_SOURCE));
    assert!(can_be_proof_workflow(
        Some(PROOF_WORKFLOW),
        Some("pull_request_target")
    ));
    assert!(!can_capture_source(
        Some(PROOF_WORKFLOW),
        Some("pull_request_target")
    ));
    assert!(!can_be_proof_workflow(
        Some(PROOF_WORKFLOW),
        Some("pull_request")
    ));
    assert!(!can_be_proof_workflow(Some(PROOF_WORKFLOW), Some("push")));
    assert!(!can_be_proof_workflow(
        Some(PATH),
        Some("pull_request_target")
    ));
}

#[test]
fn fork_precheck_upgrade_preserves_the_admitted_topic() {
    let publisher = crate::provisioning::SERIALIZED_PUBLISHER;
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let registration = registration();
    let attempt = attempt(&registration);
    let mut run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    run.path = PROOF_WORKFLOW.into();
    run.event = "pull_request_target".into();

    let publication_checker = "e23bd358a985e46c85333ec5d51cdba90b7c58e2";
    let cache_checker = "abebdce16014650a62b105edfc9566425543bd7f";
    let upgrades = [
        (UPDATE_CHECKER, FORK_CHECKER),
        (FORK_CHECKER, VERIFIED_FORK_CHECKER),
        (VERIFIED_FORK_CHECKER, SITE_REVIEW_CHECKER),
        (VERIFIED_FORK_CHECKER, RUN_UPSTREAM_CHECKER),
        (SITE_REVIEW_CHECKER, RUN_UPSTREAM_CHECKER),
        (RUN_UPSTREAM_CHECKER, MODULE_CACHE_CHECKER),
        (RUN_UPSTREAM_CHECKER, ORIGINAL_EVENT_CHECKER),
        (MODULE_CACHE_CHECKER, ORIGINAL_EVENT_CHECKER),
        (publication_checker, cache_checker),
        (cache_checker, INDEX_COVERAGE_CHECKER),
        (INDEX_COVERAGE_CHECKER, DIAGNOSTICS_CHECKER),
        (DIAGNOSTICS_CHECKER, SHARED_IMAGE_CHECKER),
        (SHARED_IMAGE_CHECKER, SIX_HOUR_PROOF_CHECKER),
        (RECEIPT_INDEX_CHECKER, SIX_HOUR_PROOF_CHECKER),
        (crate::provisioning::COMPILER_CHECKER, publisher),
    ];
    for (base, next) in upgrades {
        let mut original = fixture["registry"].clone();
        original["harness_revision"] = json!(base);
        original["allow_solution_updates"] = json!(true);
        let mut candidate = original.clone();
        candidate["harness_revision"] = json!(next);
        let check = |registry: &Value| {
            check_upgrade_registry(
                &serde_json::to_vec(&original).unwrap(),
                &serde_json::to_vec(registry).unwrap(),
                base,
            )
        };
        assert_eq!(check(&candidate), Ok(next));
        assert_eq!(check(&original), Err(INVALID_UPGRADE));
        for wrong in [
            CHECKER,
            UPDATE_CHECKER,
            FORK_CHECKER,
            VERIFIED_FORK_CHECKER,
            SITE_REVIEW_CHECKER,
            RUN_UPSTREAM_CHECKER,
            MODULE_CACHE_CHECKER,
            ORIGINAL_EVENT_CHECKER,
            publication_checker,
            cache_checker,
            RECEIPT_INDEX_CHECKER,
            INDEX_COVERAGE_CHECKER,
            DIAGNOSTICS_CHECKER,
            SHARED_IMAGE_CHECKER,
            SIX_HOUR_PROOF_CHECKER,
            crate::provisioning::COMPILER_CHECKER,
            publisher,
            crate::provisioning::SOLUTION_PAPER_CHECKER,
            crate::provisioning::POLYMORPHIC_PAPER_CHECKER,
        ] {
            if !upgrades.contains(&(base, wrong)) {
                let mut other = candidate.clone();
                other["harness_revision"] = json!(wrong);
                assert_eq!(check(&other), Err(INVALID_UPGRADE));
            }
        }
        candidate["targets"][TARGET]["target_digest"] = json!(hash(b"changed target"));
        assert_eq!(check(&candidate), Err(INVALID_UPGRADE));

        let mut identity = original_identity();
        identity["harness_revision"] = json!(base);
        let bytes = upgrade_archive(&fixture, identity);
        let registry = serde_json::from_value(original).unwrap();
        assert!(check_upgrade_archive(
            &attempt,
            &run,
            None,
            &registry,
            read_upgrade_entries(&bytes).unwrap()
        )
        .is_ok());
        let mut fork_run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
        fork_run.path = run.path.clone();
        fork_run.event = run.event.clone();
        fork_run.head_repository.id += 1;
        assert_eq!(
            check_upgrade_archive(
                &attempt,
                &fork_run,
                None,
                &registry,
                read_upgrade_entries(&bytes).unwrap()
            )
            .err(),
            Some(INVALID_UPGRADE)
        );
    }
}

#[test]
fn staging_doi_binds_the_original_proof_and_the_exact_supplement() {
    for (problem, id) in [
        ("L4H-20261201-101010-A0A0-FirstExample", 101),
        ("L4H-20261202-111111-B0B0-SecondExample", 202),
    ] {
        check_staging_edition(problem, id);
    }
}

fn check_staging_edition(problem: &str, id: u64) {
    let repo = format!("lean4human-staging/{problem}");
    let mut origin = PaperOrigin {
        problem,
        repository: &repo,
        id,
        target: DIGEST,
        proof: HEAD,
        commit: LATER_HEAD,
        manifest: "",
    };
    let work = origin.work().unwrap();
    assert_eq!(work, format!("lean4human-{}", hash(repo.as_bytes())));
    origin.id = 0;
    assert_eq!(origin.work(), None);
    origin.id = id;
    origin.target = HEAD;
    assert_eq!(origin.work(), None);
    origin.target = DIGEST;
    origin.repository = "lean4human-staging/L4H-Another";
    assert_eq!(origin.work(), None);
    origin.repository = "lean4human-staging/L4H-20261203-111111-CCCC-OtherExample";
    assert_eq!(origin.work(), None);
    origin.problem = "../other";
    origin.repository = "lean4human-staging/../other";
    assert_eq!(origin.work(), None);
    origin.problem = problem;
    let production = format!("lean4human/{problem}");
    origin.repository = &production;
    assert_ne!(origin.work().unwrap(), work);
    origin.repository = &repo;
    let pdf = hash(b"pdf");
    let source = hash(b"zip");
    let digest =
        crate::problems::solution_paper::manifest_digest(&origin, DIGEST, &pdf, &source).unwrap();
    origin.manifest = &digest;
    let doi = "10.5281/zenodo.51";
    let mut record = json!({
        "id":work, "revision":"1", "kind":"note", "license":"CC-BY-4.0",
        "published_on":"2026-12-25T00:00:00Z",
        "staging":{"repository_id":id.to_string(),"paper_commit":LATER_HEAD,"tex_sha256":DIGEST},
        "problems":[{"name":problem,"source":{"kind":"url",
            "locator":format!("https://just-for-staging.lean4human.org/api/v1/problems/{problem}")}}],
        "lean":{"url":format!("https://github.com/{repo}/blob/{HEAD}/lean/proofs/proposition/Solution.lean"),"revision":HEAD},
        "pdf":{"sha256":pdf},"source":{"sha256":source},
        "authors":[{"name":"Alex Example"}],
        "authorship":{"authors_approved":true,"platform":"Lean4Human","project":"The Omega Institute",
            "company":"ChronoAI Pte. Ltd.","track":"individual","archive_doi":doi,
            "contributions":["Checked the proof."],"corresponding_author":0,"ai_use":"Lean verification"},
        "archive":{"doi":doi,"concept_doi":"10.5281/zenodo.50"}
    });
    let read = |r: &Value| archived_note(r, &work, &pdf, &source, Some(&origin)).map(str::to_owned);
    assert_eq!(read(&record).as_deref(), Some(doi));
    for (field, value) in [
        (
            "/id",
            json!(format!("lean4human-{}", hash(problem.as_bytes()))),
        ),
        (
            "/problems/0/name",
            json!("L4H-20261203-111111-CCCC-OtherExample"),
        ),
        ("/staging/repository_id", json!("42")),
        ("/staging/paper_commit", json!(HEAD)),
        ("/staging/tex_sha256", json!(pdf)),
        ("/lean/revision", json!(LATER_HEAD)),
        (
            "/lean/url",
            json!(format!(
                "https://github.com/{production}/blob/{HEAD}/lean/proofs/proposition/Solution.lean"
            )),
        ),
        (
            "/problems/0/source/locator",
            json!(format!("https://lean4human.org/api/v1/problems/{problem}")),
        ),
        ("/archive/concept_doi", json!(doi)),
        ("/authorship/authors_approved", json!(false)),
        ("/authors", json!([])),
        ("/authors/0/name", json!("The Omega Institute")),
        ("/authorship/contributions", json!([])),
        ("/authorship/corresponding_author", json!(1)),
    ] {
        let mut wrong = record.clone();
        *wrong.pointer_mut(field).unwrap() = value;
        assert_eq!(read(&wrong), None, "{field}");
    }
    let mut extra = record.clone();
    extra["staging"]["host"] = json!("example.org");
    assert_eq!(read(&extra), None);
    record["authorship"]
        .as_object_mut()
        .unwrap()
        .remove("archive_doi");
    record["authorship"]["track"] = json!("joint");
    record["authorship"]["company_approval"] = json!(BASE);
    record["resolution_archive"] = json!({"marker":"lean4human-staging-zenodo-v1",
        "version":1,"authorized_at":record["published_on"],"pdf_sha256":pdf,"source_sha256":source});
    assert_eq!(read(&record), None);
    record["authors"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"The Omega Institute",
        "affiliation":"A project of ChronoAI Pte. Ltd., Singapore"}));
    record["authorship"]["contributions"]
        .as_array_mut()
        .unwrap()
        .push(json!("Derived the bound."));
    assert_eq!(read(&record).as_deref(), Some(doi));
    for (field, value) in [
        ("/authors/1/affiliation", json!("Another organization")),
        ("/authorship/corresponding_author", json!(1)),
        (
            "/authors/1",
            json!({"name":"The Omega Institute",
            "affiliation":"A project of ChronoAI Pte. Ltd., Singapore","orcid":"0000-0002-1825-0097"}),
        ),
    ] {
        let mut wrong = record.clone();
        *wrong.pointer_mut(field).unwrap() = value;
        assert_eq!(read(&wrong), None, "{field}");
    }
    let mut pending = record.clone();
    pending.as_object_mut().unwrap().remove("archive");
    assert_eq!(read(&pending), None);
    let mut legacy = record.clone();
    legacy.as_object_mut().unwrap().remove("authorship");
    assert_eq!(read(&legacy), None);
    record["resolution_archive"]["marker"] = json!("lean4human-zenodo-v1");
    assert_eq!(read(&record), None);
}

#[test]
fn only_show_the_verified_mathesis_version_of_this_release() {
    let work = "lean4human-53aeabca04060aed8341b5e6c2580b012472435f6d4f5eba6bd7ae13b3646ea0";
    let pdf = hash(b"verified PDF");
    let source = hash(b"verified ZIP");
    let doi = "10.5281/zenodo.25522058";
    let record = json!({
        "id": work, "revision":"1", "kind":"note", "license":"CC-BY-4.0",
        "published_on":"2026-12-22T08:18:52Z",
        "pdf":{"sha256": pdf}, "source":{"sha256": source},
        "archive":{"doi":doi,"concept_doi":"10.5281/zenodo.25522057"},
        "resolution_archive":{"marker":"lean4human-zenodo-v1", "version":1,
            "authorized_at":"2026-12-22T08:18:52Z","pdf_sha256":pdf,"source_sha256":source}
    });
    assert_eq!(archived_note(&record, work, &pdf, &source, None), Some(doi));
    let mut individual = record.clone();
    individual
        .as_object_mut()
        .unwrap()
        .remove("resolution_archive");
    individual["authorship"] = json!({
        "track":"individual","platform":"Lean4Human","project":"The Omega Institute",
        "company":"ChronoAI Pte. Ltd.","archive_doi":doi,"authors_approved":true,
        "contributions":["Designed the study and reviewed the final proof."],
        "corresponding_author":0, "ai_use":"Agent selected a problem and wrote the first draft."
    });
    assert_eq!(
        archived_note(&individual, work, &pdf, &source, None),
        Some(doi)
    );
    let mut joint = record.clone();
    joint["authorship"] = individual["authorship"].clone();
    joint["authorship"]
        .as_object_mut()
        .unwrap()
        .remove("archive_doi");
    joint["authorship"]["track"] = json!("joint");
    joint["authorship"]["company_approval"] = json!("a".repeat(40));
    joint["authorship"]["contributions"] = json!([
        "Designed the study and reviewed the final proof.",
        "Team developed the reduction."
    ]);
    assert_eq!(archived_note(&joint, work, &pdf, &source, None), Some(doi));
    let mut mixed = joint.clone();
    mixed["staging"] = json!({"repository_id":"101","paper_commit":HEAD,"tex_sha256":DIGEST});
    assert_eq!(archived_note(&mixed, work, &pdf, &source, None), None);
    for (valid, field, replacement) in [
        (&individual, "track", json!("joint")),
        (&individual, "archive_doi", json!("10.5281/zenodo.777")),
        (&individual, "company_approval", json!("b".repeat(40))),
        (&joint, "track", json!("invalid")),
        (&joint, "company_approval", Value::Null),
        (&joint, "company_approval", json!("self-approved")),
        (&joint, "archive_doi", json!(doi)),
    ] {
        let mut wrong = valid.clone();
        wrong["authorship"][field] = replacement;
        assert_eq!(
            archived_note(&wrong, work, &pdf, &source, None),
            None,
            "{field}"
        );
    }
    for valid in [&individual, &joint] {
        for pointer in [
            "/authorship/authors_approved",
            "/authorship/company",
            "/published_on",
            "/pdf/sha256",
            "/source/sha256",
            "/license",
            "/authorship",
        ] {
            let mut wrong = valid.clone();
            *wrong.pointer_mut(pointer).unwrap() = Value::Null;
            assert_eq!(
                archived_note(&wrong, work, &pdf, &source, None),
                None,
                "{pointer}"
            );
        }
    }
    individual["resolution_archive"] = record["resolution_archive"].clone();
    assert_eq!(archived_note(&individual, work, &pdf, &source, None), None);
    for (field, replacement) in [
        ("/id", json!("another")),
        ("/kind", json!("article")),
        ("/revision", json!("2")),
        ("/license", Value::Null),
        ("/archive", Value::Null),
        ("/archive/doi", json!("10.5281/zenodo.25522057")),
        ("/archive/doi", json!("10.5281/zenodo.42?")),
        ("/resolution_archive/marker", Value::Null),
        ("/resolution_archive/version", json!(2)),
        ("/resolution_archive/authorized_at", Value::Null),
        ("/published_on", json!("2026-12-23T08:18:52Z")),
        ("/resolution_archive/pdf_sha256", json!(source)),
        ("/resolution_archive/source_sha256", json!(pdf)),
        ("/pdf/sha256", json!(source)),
        ("/source/sha256", json!(pdf)),
    ] {
        let mut wrong = record.clone();
        *wrong.pointer_mut(field).unwrap() = replacement;
        assert_eq!(
            archived_note(&wrong, work, &pdf, &source, None),
            None,
            "{field}"
        );
    }
}

#[test]
fn latest_official_overlay_preserves_the_topic_and_rejects_mixed_edits() {
    let tree = |rows: &[(&str, &str)]| {
        json!({"truncated":false,"tree":rows.iter().map(|(path,sha)|json!({
            "path":path, "type":"blob","mode":"100644","sha":sha
        })).collect::<Vec<_>>()})
    };
    let frozen = [
        ("paper/note.tex", BASE),
        ("lean/proofs/proposition/Solution.lean", BASE),
        ("lean/targets/proposition/Target.lean", BASE),
        ("lean/preparation/proposition/audit.json", BASE),
        ("README.md", BASE),
        (".chrono-harness/template-answers.yml", BASE),
        ("problem.json", BASE),
        ("docs/project/unrelated.md", BASE),
    ];
    let managed = [
        TARGET_REGISTRY,
        PROOF_WORKFLOW,
        PUBLISH_WORKFLOW,
        "tools/check",
        book_template::FILEMAP,
    ];
    let mut original = frozen.to_vec();
    original.extend(managed.map(|path| (path, BASE)));
    let mut candidate = frozen.to_vec();
    candidate.extend(managed.map(|path| (path, HEAD)));
    candidate.push((".github/problem-input.cjs", HEAD));
    let mut official = managed.map(|path| (path, HEAD)).to_vec();
    official.extend([
        ("paper/note.tex", HEAD),
        (".github/problem-input.cjs", HEAD),
        ("README.md", HEAD),
        (".chrono-harness/template-answers.yml", HEAD),
    ]);
    let check = |rows: &[(&str, &str)]| {
        book_template::latest_tree(&tree(&original), &tree(rows), &tree(&official))
    };
    assert!(check(&candidate).is_ok());
    let mut replaced = candidate.clone();
    replaced[0].1 = HEAD;
    assert!(
        check(&replaced).is_err(),
        "a template cannot replace an author's manuscript"
    );
    assert!(
        book_template::latest_tree(&tree(&original[1..]), &tree(&replaced), &tree(&official))
            .is_err(),
        "template maintenance cannot submit a manuscript"
    );
    for index in 0..candidate.len() {
        let mut tampered = candidate.clone();
        tampered[index].1 = LATER_HEAD;
        if tampered[index].0 != TARGET_REGISTRY && tampered[index].0 != book_template::FILEMAP {
            assert!(check(&tampered).is_err(), "{}", tampered[index].0);
        }
        tampered.remove(index);
        assert!(check(&tampered).is_err(), "removed {}", candidate[index].0);
    }
    candidate.push(("extra", HEAD));
    assert!(check(&candidate).is_err());
}

#[test]
fn latest_official_registry_keeps_historical_binding_and_approved_checker() {
    let slug = "lean4human/topic";
    let mut original = json!({"repository":slug,"branch":"main","schema":"mathesis.paper-targets.v1",
        "environment":{"mathlib_revision":BASE},"harness_revision":SIX_HOUR_PROOF_CHECKER,
        "auto_merge":false,"targets":{"add-zero":{"target_digest":HEAD}}});
    let mut official = original.clone();
    official["targets"] = json!({});
    official["repository"] = json!(SOURCE);
    official["allow_solution_updates"] = json!(true);
    let pin = "4b61356bc65d05ed90cee2f342db5cae1e8c2381";
    official["harness_revision"] = json!(pin);
    let mut candidate = original.clone();
    candidate["allow_solution_updates"] = json!(true);
    candidate["harness_revision"] = json!(pin);
    let map = b"lean/proofs/proposition/Solution.lean";
    let installed = b"lean/proofs/add-zero/Solution.lean";
    let check = |current: &Value, updated: &Value, mapped: &[u8], checker: Option<&str>| {
        book_template::latest_registry(
            slug,
            &serde_json::to_vec(&official).unwrap(),
            &serde_json::to_vec(current).unwrap(),
            &serde_json::to_vec(updated).unwrap(),
            map,
            mapped,
            checker,
        )
    };
    assert_eq!(check(&original, &candidate, installed, None), Ok(pin));
    assert_eq!(
        check(
            &original,
            &candidate,
            installed,
            Some(SIX_HOUR_PROOF_CHECKER)
        ),
        Ok(pin)
    );
    assert!(
        check(&original, &candidate, installed, Some(pin)).is_err(),
        "receipt must identify the installed checker"
    );
    assert!(check(&original, &candidate, map, None).is_err());
    for key in [
        "targets",
        "repository",
        "branch",
        "schema",
        "harness_revision",
        "environment",
        "allow_solution_updates",
        "auto_merge",
        "injected",
    ] {
        let mut altered = candidate.clone();
        altered[key] = json!("replacement");
        assert!(
            check(&original, &altered, installed, None).is_err(),
            "{key}"
        );
    }
    original["harness_revision"] = json!("unsupported");
    assert!(check(&original, &candidate, installed, None).is_err());
}

// Independent fixtures from the four original repository snapshots in #2410.
const GENERATED_REVISION: &str = "4b61356bc65d05ed90cee2f342db5cae1e8c2381";
const RECOVERY_334: &str = "f8074e8b3f4a194b45fe0caf16d781c6008d9d2b";
const GENERATED_RECOVERIES: [(u64, &str, &str, &str); 4] = [
    (
        1491525814,
        "lean4human/L4H-20261210-155723-70B8-oeis-a378252-running-sum-residue-zero",
        "9386e33bb076a5b92098bba1745d588b2d1e8a49",
        "cb774ea6ef5d053a6a0cde286feb1ba73ed80be4",
    ),
    (
        1491577075,
        "lean4human/L4H-20261210-164038-3ED5-oeis-a381670-compositional-square-dyadic-denominators",
        "a3d2229936a89f289d4364fc3d3cae5e83245f59",
        "d79fd18ea7a380f13fc3adc9f1adc2bbe2f534d9",
    ),
    (
        1491258450,
        "lean4human/L4H-20261210-121420-FB82-HannaOEISA396099PeriodFour",
        "5b565a8c9ce37cda57ca75b342fbb60f9a8dddde",
        "8fd3ee1281c4c5a7c902cda2601e210f71b7b00f",
    ),
    (
        1491259122,
        "lean4human/L4H-20261210-121459-4309-oeis-a396794-triple-iterate-product-mod-four",
        "7693658a2c2bfe17b2e0a73225aed10c8caf55b4",
        "c3468fe3da9b2a1cfd1bb143d6edb14f88187ee1",
    ),
];

#[test]
fn generated_recovery_archives_require_a_bound_later_checker() {
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let registration = registration();
    let original = SIX_HOUR_PROOF_CHECKER;
    let current = GENERATED_REVISION;
    let actor = RECOVERY_AUTHOR;
    let signed_input = "84009d86218d9cbd7ae39fa138402d8f2b212e07";
    assert!(paper_policy(signed_input).is_some());
    assert_eq!(recovery_checker(signed_input), policy::Checker::Unknown);
    let mut run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    run.path = PROOF_WORKFLOW.into();
    run.event = "pull_request_target".into();
    run.head_branch = Some("maintenance/archive".into());
    for (repo, slug, base, _) in GENERATED_RECOVERIES {
        let attempt = Attempt {
            slug,
            repository: repo,
            ..attempt(&registration)
        };
        run.head_repository.id = repo;
        let check = |parent: &str, author: u64, checker: &str, original: &str| {
            let mut registry: Registry =
                serde_json::from_value(fixture["registry"].clone()).unwrap();
            registry.repository = slug.into();
            registry.harness_revision = original.into();
            let mut identity = original_identity();
            identity["repository"] = json!(slug);
            identity["base"] = json!(parent);
            identity["contributor_id"] = json!(author);
            identity["harness_revision"] = json!(checker);
            let archive = upgrade_archive(&fixture, identity);
            check_upgrade_archive(
                &attempt,
                &run,
                None,
                &registry,
                read_upgrade_entries(&archive).unwrap(),
            )
            .err()
        };
        assert_eq!(check(base, actor, current, original), None, "{slug}");
        for (parent, author, revision, frozen) in [
            (base, actor + 1, current, original),
            (RECOVERY_BASE, actor, current, original),
            (
                base,
                actor,
                crate::provisioning::SOLUTION_PAPER_CHECKER,
                original,
            ),
            (base, actor, signed_input, original),
            (base, actor, HEAD, original),
            (base, actor, current, current),
            (base, actor, current, SHARED_IMAGE_CHECKER),
        ] {
            assert_eq!(
                check(parent, author, revision, frozen),
                Some(INVALID_UPGRADE),
                "{slug}"
            );
        }
    }
}

#[test]
fn generated_recovery_installation_never_grants_an_ordinary_edit_or_a_swapped_tree() {
    let installed = recovery_checker(GENERATED_REVISION);
    assert_eq!(installed, policy::Checker::GeneratedProof);
    assert_eq!(
        migration_checker(GENERATED_REVISION),
        policy::Checker::Unknown
    );
    assert!(!policy::upgrade_base(installed));
    assert_eq!(policy::migration(None, installed, Some(installed)), None);
    assert_eq!(policy::recovery_route(installed, true), Some(true));
    assert_eq!(policy::recovery_route(installed, false), None);
    assert_eq!(
        policy::recovery_route(policy::Checker::SixHourProof, false),
        Some(false)
    );
    let workflow = std::str::from_utf8(RECOVERY_BYTES)
        .unwrap()
        .replace(RECOVERY_PUBLISHER, RECOVERY_334);
    let oid = "4d0064a1f9a8c7ca17668f948d6bf587211263ee";
    let mut after = recovery_tree(true);
    let additions = after["tree"].as_array_mut().unwrap();
    additions
        .iter_mut()
        .find(|e| e["path"] == RECOVERY_WORKFLOW)
        .unwrap()["sha"] = json!(oid);
    for (repo, slug, base, tree) in GENERATED_RECOVERIES {
        let install = policy::recovery_install;
        let actor = RECOVERY_AUTHOR;
        assert!(install(repo, slug, base, installed, actor, true));
        assert!(!install(repo, slug, base, installed, actor + 1, true));
        assert!(!install(repo, slug, base, installed, actor, false));
        for revision in [
            HEAD,
            SIX_HOUR_PROOF_CHECKER,
            crate::provisioning::SOLUTION_PAPER_CHECKER,
        ] {
            assert!(!install(
                repo,
                slug,
                base,
                recovery_checker(revision),
                actor,
                true
            ));
        }
        let mut before = recovery_tree(false);
        before["sha"] = json!(base);
        let mut comparison = recovery_comparison();
        comparison["base_commit"]["sha"] = json!(base);
        comparison["merge_base_commit"]["sha"] = json!(base);
        comparison["commits"][0]["parents"][0]["sha"] = json!(base);
        comparison["commits"][0]["commit"]["tree"]["sha"] = json!(tree);
        let files = comparison["files"].as_array_mut().unwrap();
        files
            .iter_mut()
            .find(|e| e["filename"] == RECOVERY_WORKFLOW)
            .unwrap()["sha"] = json!(oid);
        let check = |changes: &Value, bytes: &[u8], filemap: &[u8]| {
            check_recovery_delta(changes, &before, &after, base, HEAD, bytes, filemap)
        };
        let valid = |changes: &Value| check(changes, workflow.as_bytes(), RECOVERY_FILEMAP_BYTES);
        assert_eq!(valid(&comparison), Ok(()), "{slug}");
        assert_eq!(
            check(&comparison, RECOVERY_BYTES, RECOVERY_FILEMAP_BYTES),
            Err(INVALID_UPGRADE)
        );
        assert_eq!(
            check(&comparison, workflow.as_bytes(), b"{}"),
            Err(INVALID_UPGRADE)
        );
        for index in 0..10 {
            let mut bad = comparison.clone();
            bad["files"][index]["sha"] = json!(HEAD);
            assert_eq!(valid(&bad), Err(INVALID_UPGRADE), "{slug} file {index}");
        }
        for (other, name, parent, root) in GENERATED_RECOVERIES {
            if repo == other {
                continue;
            }
            assert!(!install(other, slug, base, installed, actor, true));
            assert!(!install(repo, name, base, installed, actor, true));
            assert!(!install(repo, slug, parent, installed, actor, true));
            for (path, value) in [
                ("/commits/0/parents/0/sha", parent),
                ("/commits/0/commit/tree/sha", root),
            ] {
                let mut bad = comparison.clone();
                *bad.pointer_mut(path).unwrap() = json!(value);
                assert_eq!(valid(&bad), Err(INVALID_UPGRADE), "{slug} {path}");
            }
        }
    }
}

#[test]
fn generated_recovery_history_requires_the_original_publisher_and_unchanged_checker() {
    let registration = registration();
    for (repo, slug, base, _) in GENERATED_RECOVERIES {
        let attempt = Attempt {
            slug,
            repository: repo,
            ..attempt(&registration)
        };
        let evidence = doc! {
            "workflowKind": TOPIC_SOURCE, "workflowRevision": base,
            "checkerRevision": GENERATED_REVISION, "nextCheckerRevision": GENERATED_REVISION,
            "recoveryPublisherRevision": RECOVERY_334,
        };
        let citation = doc! {
            "verdict": POLICY_UPGRADE, "proofSha": HEAD,
            "runId": attempt.run.to_string(), "runAttempt": attempt.attempt,
            "pullRequestNumber": "7", "author": {"githubId": RECOVERY_AUTHOR.to_string()},
            "topicProof": {
                "pullId": "444", "headRepository": repo.to_string(), "baseSha": base,
                "headBranch": "maintenance/archive", "authorId": RECOVERY_AUTHOR.to_string(),
            },
            "receiptEvidence": evidence.clone(),
        };
        assert!(recovery_maintenance(&citation));
        assert!(attempt.merge_evidence(&citation).unwrap().recovery);
        assert_eq!(
            next_policy_upgrade(Some(GENERATED_REVISION), &evidence),
            Ok(GENERATED_REVISION)
        );
        assert_eq!(
            next_policy_upgrade(Some(SIX_HOUR_PROOF_CHECKER), &evidence),
            Err(OWNER_UNVERIFIED)
        );
        for (section, key, value) in [
            ("topicProof", "headRepository", "1"),
            ("topicProof", "baseSha", RECOVERY_BASE),
            ("author", "githubId", "1"),
            ("receiptEvidence", "workflowRevision", RECOVERY_BASE),
            ("receiptEvidence", "checkerRevision", HEAD),
            (
                "receiptEvidence",
                "nextCheckerRevision",
                SIX_HOUR_PROOF_CHECKER,
            ),
            ("receiptEvidence", "bookTemplateRevision", HEAD),
            (
                "receiptEvidence",
                "recoveryPublisherRevision",
                RECOVERY_PUBLISHER,
            ),
        ] {
            let mut bad = citation.clone();
            bad.get_document_mut(section).unwrap().insert(key, value);
            assert!(!recovery_maintenance(&bad), "{slug} {key}");
            assert_eq!(
                attempt.merge_evidence(&bad).err(),
                Some(INVALID_UPGRADE),
                "{slug} {key}"
            );
        }
    }
}

#[test]
fn maintenance_archives_require_an_admitted_checker_in_both_sources() {
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let registration = registration();
    let attempt = attempt(&registration);
    let mut run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    run.path = PROOF_WORKFLOW.into();
    run.event = "pull_request_target".into();

    let check = |plan_revision: &str, registered_revision: &str| {
        let mut identity = original_identity();
        // A later maintenance base can legitimately differ from the admitted baseline.
        identity["base"] = json!("1111111111111111111111111111111111111111");
        identity["harness_revision"] = json!(plan_revision);
        let archive = upgrade_archive(&fixture, identity);
        let mut registry: Registry = serde_json::from_value(fixture["registry"].clone()).unwrap();
        registry.harness_revision = registered_revision.to_owned();
        check_upgrade_archive(
            &attempt,
            &run,
            None,
            &registry,
            read_upgrade_entries(&archive).unwrap(),
        )
        .err()
    };
    assert_eq!(check(CHECKER, ORIGINAL_EVENT_CHECKER), None);
    assert_eq!(check(SIX_HOUR_PROOF_CHECKER, CHECKER), None);
    assert_eq!(check(SIX_HOUR_PROOF_CHECKER, SIX_HOUR_PROOF_CHECKER), None);
    assert_eq!(check(CHECKER, SIX_HOUR_PROOF_CHECKER), None);
    for revision in [
        "b8483ecf90939dddd5500b13a3a2fc55d423f7f0", // Staged publication
        "0000000000000000000000000000000000000000",
    ] {
        assert_eq!(check(revision, CHECKER), Some(INVALID_UPGRADE));
        assert_eq!(check(CHECKER, revision), Some(INVALID_UPGRADE));
    }
    let current = "4b61356bc65d05ed90cee2f342db5cae1e8c2381";
    assert_eq!(check(current, current), Some(INVALID_UPGRADE));
    run.head_branch = Some(format!("chore/template-{HEAD}"));
    let mut identity = original_identity();
    identity["harness_revision"] = json!(current);
    let mut registry: Registry = serde_json::from_value(fixture["registry"].clone()).unwrap();
    registry.harness_revision = current.into();
    let archive = upgrade_archive(&fixture, identity);
    assert!(check_upgrade_archive(
        &attempt,
        &run,
        None,
        &registry,
        read_upgrade_entries(&archive).unwrap()
    )
    .is_ok());
    registry.harness_revision = "0000000000000000000000000000000000000000".into();
    assert!(check_upgrade_archive(
        &attempt,
        &run,
        None,
        &registry,
        read_upgrade_entries(&archive).unwrap()
    )
    .is_err());
}

#[test]
fn staged_recovery_requires_its_current_checker_and_exact_original_topic() {
    const BASE_5C7C: &str = "f23c6d84963b152f2831f1ad78c9c0921defbaf1";
    const REPO_5C7C: u64 = 1494949400;
    const SLUG_5C7C: &str =
        "lean4human-staging/L4H-20261213-113405-5C7C-AdditiveDisplacementForSignedIntervals";
    const ORIGINAL_CHECKER: &str = "84009d86218d9cbd7ae39fa138402d8f2b212e07";
    let current_checker = crate::provisioning::SOLUTION_PAPER_CHECKER;
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let registration = registration();
    let attempt = Attempt {
        slug: SLUG_5C7C,
        repository: REPO_5C7C,
        ..attempt(&registration)
    };
    let mut run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    run.path = PROOF_WORKFLOW.into();
    run.event = "pull_request_target".into();
    run.head_branch = Some("maintenance/archive-5c7c".into());
    run.head_repository.id = REPO_5C7C;
    let mut registry: Registry = serde_json::from_value(fixture["registry"].clone()).unwrap();
    registry.repository = SLUG_5C7C.into();
    registry.harness_revision = ORIGINAL_CHECKER.into();

    let check = |base: &str, author, checker: &str| {
        let mut identity = original_identity();
        identity["repository"] = json!(SLUG_5C7C);
        identity["base"] = json!(base);
        identity["contributor_id"] = json!(author);
        identity["harness_revision"] = json!(checker);
        let archive = upgrade_archive(&fixture, identity);
        check_upgrade_archive(
            &attempt,
            &run,
            None,
            &registry,
            read_upgrade_entries(&archive).unwrap(),
        )
        .is_ok()
    };
    assert!(check(BASE_5C7C, RECOVERY_AUTHOR, current_checker));
    assert!(!check(RECOVERY_BASE, RECOVERY_AUTHOR, current_checker));
    assert!(!check(BASE_5C7C, RECOVERY_AUTHOR + 1, current_checker));
    assert!(!check(BASE_5C7C, RECOVERY_AUTHOR, SIX_HOUR_PROOF_CHECKER));
    let newer = crate::provisioning::POLYMORPHIC_PAPER_CHECKER;
    assert!(!check(BASE_5C7C, RECOVERY_AUTHOR, newer));
    assert!(!policy::recovery_install(
        REPO_5C7C,
        SLUG_5C7C,
        BASE_5C7C,
        migration_checker(newer),
        RECOVERY_AUTHOR,
        true
    ));

    let installed = migration_checker(current_checker);
    assert!(policy::recovery_install(
        REPO_5C7C,
        SLUG_5C7C,
        BASE_5C7C,
        installed,
        RECOVERY_AUTHOR,
        true
    ));
    assert!(!policy::recovery_install(
        RECOVERY_REPO,
        RECOVERY_SLUG,
        BASE_5C7C,
        installed,
        RECOVERY_AUTHOR,
        true
    ));

    const PUBLISHER_5C7C: &str = "f8074e8b3f4a194b45fe0caf16d781c6008d9d2b";
    const TREE_5C7C: &str = "940415dbf667564b83e3bb0b94c7eefb33b9a80f";
    let workflow = std::str::from_utf8(RECOVERY_BYTES)
        .unwrap()
        .replace(RECOVERY_PUBLISHER, PUBLISHER_5C7C);
    assert!(policy::recovery_workflow_digest(
        BASE_5C7C,
        &hash(workflow.as_bytes())
    ));
    assert!(!policy::recovery_workflow_digest(
        RECOVERY_BASE,
        &hash(workflow.as_bytes())
    ));
    assert!(policy::recovery_commit(BASE_5C7C, TREE_5C7C, true));
    assert!(!policy::recovery_commit(BASE_5C7C, TEST_TREE, true));
    assert!(!policy::recovery_commit(BASE_5C7C, TREE_5C7C, false));

    let evidence = doc! {
        "checkerRevision": current_checker,
        "nextCheckerRevision": current_checker,
        "recoveryPublisherRevision": PUBLISHER_5C7C,
        "workflowRevision": BASE_5C7C,
    };
    assert_eq!(
        next_policy_upgrade(Some(current_checker), &evidence),
        Ok(current_checker),
    );
    let mut substituted = evidence.clone();
    substituted.insert("checkerRevision", newer);
    substituted.insert("nextCheckerRevision", newer);
    assert_eq!(
        next_policy_upgrade(Some(newer), &substituted),
        Err(OWNER_UNVERIFIED)
    );
    let mut substituted = evidence.clone();
    substituted.insert("recoveryPublisherRevision", RECOVERY_PUBLISHER);
    assert_eq!(
        next_policy_upgrade(None, &substituted),
        Err(OWNER_UNVERIFIED),
    );
    assert_eq!(
        next_policy_upgrade(Some(ORIGINAL_CHECKER), &evidence),
        Err(OWNER_UNVERIFIED),
    );
}

#[test]
fn fork_precheck_upgrade_follows_the_verified_topic_history() {
    let compiled = crate::provisioning::COMPILER_CHECKER;
    let publisher = crate::provisioning::SERIALIZED_PUBLISHER;
    let paper = crate::provisioning::SOLUTION_PAPER_CHECKER;
    let same = doc! {"checkerRevision":paper,"nextCheckerRevision":paper,"bookTemplateRevision":"b".repeat(40)};
    assert_eq!(next_policy_upgrade(Some(paper), &same), Ok(paper));
    let newer = crate::provisioning::POLYMORPHIC_PAPER_CHECKER;
    let refresh = doc! {"checkerRevision":newer,"nextCheckerRevision":newer,"bookTemplateRevision":"c".repeat(40)};
    assert_eq!(next_policy_upgrade(Some(newer), &refresh), Ok(newer));
    assert_eq!(
        next_policy_upgrade(Some(paper), &refresh),
        Err(OWNER_UNVERIFIED)
    );
    let bare = doc! {"checkerRevision":paper, "nextCheckerRevision":newer};
    assert_eq!(next_policy_upgrade(None, &bare), Err(OWNER_UNVERIFIED));
    let legacy = doc! {"checkerRevision":publisher, "nextCheckerRevision":paper};
    assert_eq!(next_policy_upgrade(None, &legacy), Err(OWNER_UNVERIFIED));
    let template = doc! {"checkerRevision": compiled, "nextCheckerRevision": compiled, "bookTemplateRevision": "a".repeat(40)};
    assert_eq!(next_policy_upgrade(None, &template), Ok(compiled));
    let upgraded = doc! {"checkerRevision":compiled,"nextCheckerRevision":publisher};
    assert_eq!(
        next_policy_upgrade(Some(compiled), &upgraded),
        Ok(publisher)
    );
    assert_eq!(next_policy_upgrade(None, &upgraded), Ok(publisher));
    assert_eq!(
        next_policy_upgrade(Some(publisher), &upgraded),
        Err(OWNER_UNVERIFIED)
    );
    assert_eq!(
        next_policy_upgrade(Some(publisher), &template),
        Err(OWNER_UNVERIFIED)
    );
    let receipt_index = doc! {"checkerRevision": RECEIPT_INDEX_CHECKER, "nextCheckerRevision": SIX_HOUR_PROOF_CHECKER};
    assert_eq!(
        next_policy_upgrade(None, &receipt_index),
        Ok(SIX_HOUR_PROOF_CHECKER)
    );
    assert_eq!(
        next_policy_upgrade(Some(SHARED_IMAGE_CHECKER), &receipt_index),
        Err(OWNER_UNVERIFIED)
    );
    let first = doc! {"checkerRevision": CHECKER};
    let activate = doc! {"checkerRevision": UPDATE_CHECKER};
    let fork = doc! {"checkerRevision": UPDATE_CHECKER, "nextCheckerRevision": FORK_CHECKER};
    let pending = next_policy_upgrade(None, &first).unwrap();
    assert_eq!(
        next_policy_upgrade(Some(pending), &fork),
        Err(OWNER_UNVERIFIED)
    );
    let active = next_policy_upgrade(Some(pending), &activate).unwrap();
    assert_eq!(next_policy_upgrade(Some(active), &fork), Ok(FORK_CHECKER));
    assert_eq!(next_policy_upgrade(None, &fork), Ok(FORK_CHECKER));
    assert_eq!(
        next_policy_upgrade(Some(FORK_CHECKER), &fork),
        Err(OWNER_UNVERIFIED)
    );
    let verified =
        doc! {"checkerRevision": FORK_CHECKER, "nextCheckerRevision": VERIFIED_FORK_CHECKER};
    for prior in [None, Some(FORK_CHECKER)] {
        assert_eq!(
            next_policy_upgrade(prior, &verified),
            Ok(VERIFIED_FORK_CHECKER)
        );
    }
    for prior in [CHECKER, UPDATE_CHECKER, VERIFIED_FORK_CHECKER] {
        assert_eq!(
            next_policy_upgrade(Some(prior), &verified),
            Err(OWNER_UNVERIFIED)
        );
    }
    for next in [CHECKER, UPDATE_CHECKER, FORK_CHECKER] {
        let downgrade =
            doc! {"checkerRevision": VERIFIED_FORK_CHECKER, "nextCheckerRevision": next};
        assert_eq!(
            next_policy_upgrade(Some(VERIFIED_FORK_CHECKER), &downgrade),
            Err(OWNER_UNVERIFIED)
        );
    }
    let reviewed =
        doc! {"checkerRevision": VERIFIED_FORK_CHECKER, "nextCheckerRevision": SITE_REVIEW_CHECKER};
    for prior in [None, Some(VERIFIED_FORK_CHECKER)] {
        assert_eq!(
            next_policy_upgrade(prior, &reviewed),
            Ok(SITE_REVIEW_CHECKER)
        );
    }
    for prior in [CHECKER, UPDATE_CHECKER, FORK_CHECKER, SITE_REVIEW_CHECKER] {
        assert_eq!(
            next_policy_upgrade(Some(prior), &reviewed),
            Err(OWNER_UNVERIFIED)
        );
    }
    for checker in [VERIFIED_FORK_CHECKER, SITE_REVIEW_CHECKER] {
        let upstream =
            doc! {"checkerRevision": checker, "nextCheckerRevision": RUN_UPSTREAM_CHECKER};
        for prior in [None, Some(checker)] {
            assert_eq!(
                next_policy_upgrade(prior, &upstream),
                Ok(RUN_UPSTREAM_CHECKER)
            );
        }
    }
    let upstream =
        doc! {"checkerRevision": SITE_REVIEW_CHECKER, "nextCheckerRevision": RUN_UPSTREAM_CHECKER};
    for prior in [
        CHECKER,
        UPDATE_CHECKER,
        FORK_CHECKER,
        VERIFIED_FORK_CHECKER,
        RUN_UPSTREAM_CHECKER,
    ] {
        assert_eq!(
            next_policy_upgrade(Some(prior), &upstream),
            Err(OWNER_UNVERIFIED)
        );
    }
    let cache =
        doc! {"checkerRevision": RUN_UPSTREAM_CHECKER, "nextCheckerRevision": MODULE_CACHE_CHECKER};
    for prior in [None, Some(RUN_UPSTREAM_CHECKER)] {
        assert_eq!(next_policy_upgrade(prior, &cache), Ok(MODULE_CACHE_CHECKER));
    }
    for prior in [Some(SITE_REVIEW_CHECKER), Some(MODULE_CACHE_CHECKER)] {
        assert_eq!(next_policy_upgrade(prior, &cache), Err(OWNER_UNVERIFIED));
    }
    for base in [RUN_UPSTREAM_CHECKER, MODULE_CACHE_CHECKER] {
        let update = doc! {"checkerRevision": base, "nextCheckerRevision": ORIGINAL_EVENT_CHECKER};
        for prior in [None, Some(base)] {
            assert_eq!(
                next_policy_upgrade(prior, &update),
                Ok(ORIGINAL_EVENT_CHECKER)
            );
        }
        for other in [
            SITE_REVIEW_CHECKER,
            RUN_UPSTREAM_CHECKER,
            MODULE_CACHE_CHECKER,
            ORIGINAL_EVENT_CHECKER,
        ] {
            if other != base {
                assert_eq!(
                    next_policy_upgrade(Some(other), &update),
                    Err(OWNER_UNVERIFIED)
                );
            }
        }
    }
    let publication_checker = "e23bd358a985e46c85333ec5d51cdba90b7c58e2";
    let cache_checker = "abebdce16014650a62b105edfc9566425543bd7f";
    let release_cache =
        doc! {"checkerRevision": publication_checker, "nextCheckerRevision": cache_checker};
    assert_eq!(next_policy_upgrade(None, &release_cache), Ok(cache_checker));
    assert_eq!(
        next_policy_upgrade(Some(publication_checker), &release_cache),
        Ok(cache_checker)
    );
    for other in [ORIGINAL_EVENT_CHECKER, cache_checker] {
        assert_eq!(
            next_policy_upgrade(Some(other), &release_cache),
            Err(OWNER_UNVERIFIED)
        );
    }
    let rollback =
        doc! {"checkerRevision": cache_checker, "nextCheckerRevision": publication_checker};
    assert_eq!(next_policy_upgrade(None, &rollback), Err(OWNER_UNVERIFIED));
    let index_checker = "3c7feca4c5b3db77c2eb837228d8c3240ce17095";
    let coverage = doc! {"checkerRevision": cache_checker, "nextCheckerRevision": index_checker};
    assert_eq!(next_policy_upgrade(None, &coverage), Ok(index_checker));
    assert_eq!(
        next_policy_upgrade(Some(cache_checker), &coverage),
        Ok(index_checker)
    );
    assert_eq!(
        next_policy_upgrade(Some(publication_checker), &coverage),
        Err(OWNER_UNVERIFIED)
    );
    let diagnostics =
        doc! {"checkerRevision": index_checker, "nextCheckerRevision": DIAGNOSTICS_CHECKER};
    assert_eq!(
        next_policy_upgrade(Some(index_checker), &diagnostics),
        Ok(DIAGNOSTICS_CHECKER)
    );
    assert_eq!(
        next_policy_upgrade(Some(cache_checker), &diagnostics),
        Err(OWNER_UNVERIFIED)
    );
    let corrupt = doc! {"checkerRevision": CHECKER, "nextCheckerRevision": false};
    assert_eq!(next_policy_upgrade(None, &corrupt), Err(OWNER_UNVERIFIED));
}

#[test]
fn fork_precheck_cannot_issue_a_receipt_for_the_topic() {
    for event in ["push", "workflow_dispatch"] {
        assert!(!can_be_proof_workflow(Some(PROOF_WORKFLOW), Some(event)));
    }
    let fixture = fork_fixture();
    let registration = registration();
    let attempt = attempt(&registration);
    let mut run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    run.path = PROOF_WORKFLOW.into();
    for checker in [FORK_CHECKER, VERIFIED_FORK_CHECKER] {
        let mut registry = fixture["registry"].clone();
        registry["harness_revision"] = json!(checker);
        let mut identity = original_identity();
        identity["harness_revision"] = json!(checker);
        for verdict in ["proved", "disproved"] {
            let receipt = archive_with_identity(
                &fixture,
                verdict,
                b"original kernel result",
                identity.clone(),
            );
            let check = |run: &Run| {
                check_archive(
                    &attempt,
                    run,
                    None,
                    serde_json::from_value(registry.clone()).unwrap(),
                    read_proof_entries(&receipt)?,
                )
            };
            run.event = "pull_request_target".into();
            assert_eq!(check(&run).unwrap().1.as_str(), verdict);
            run.event = "push".into();
            assert_eq!(check(&run).err(), Some("receipt_identity_mismatch"));
        }
    }
}

#[test]
fn rejects_conflicting_pull_associations_and_wrong_original_commits() {
    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let registration = registration();
    let attempt = attempt(&registration);
    let associated = fixture["attempt"]["pull_requests"][0].clone();
    let mut run = fixture["attempt"].clone();
    run["pull_requests"] = json!([associated, associated]);
    let parsed = serde_json::from_value(run.clone()).unwrap();
    assert_eq!(
        attempt.check_pull(&parsed).err(),
        Some("original_pull_request_unavailable")
    );
    run["pull_requests"] = json!([associated]);
    run["pull_requests"][0]["head"]["sha"] = json!(BASE);
    let parsed = serde_json::from_value(run).unwrap();
    assert_eq!(
        attempt.check_pull(&parsed).err(),
        Some("original_pull_request_mismatch")
    );

    for fixture in [fixture, fork_fixture()] {
        let run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
        let pull = attempt.check_pull(&run).unwrap();
        for (field, invalid) in [
            ("base", json!(HEAD)),
            ("head", json!(BASE)),
            ("pull_request", json!(0)),
        ] {
            let mut identity = original_identity();
            identity[field] = invalid;
            let registry = serde_json::from_value(fixture["registry"].clone()).unwrap();
            let bytes =
                archive_with_identity(&fixture, "proved", b"original kernel result", identity);
            assert_eq!(
                check_archive(
                    &attempt,
                    &run,
                    pull,
                    registry,
                    read_proof_entries(&bytes).unwrap()
                )
                .err(),
                Some("receipt_identity_mismatch"),
                "{field}"
            );
        }
    }
}

#[test]
fn fork_attempt_accepts_an_empty_pull_request_association() {
    let fixture = fork_fixture();
    let run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    let registration = registration();
    let attempt = attempt(&registration);
    assert_ne!(run.head_repository.id, REPOSITORY);
    assert!(attempt.check_pull(&run).unwrap().is_none());
    let original = serde_json::from_value(original_identity()).unwrap();
    let pull = &fixture["fork"]["pull"];
    let canonical: CanonicalPull = serde_json::from_value(pull.clone()).unwrap();
    assert_ne!(canonical.pull.base.sha, BASE);
    assert_ne!(canonical.pull.head.sha, HEAD);
    assert!(attempt
        .check_canonical_pull(&run, &original, &canonical)
        .is_ok());

    for (field, invalid) in [
        ("/id", json!(0)),
        ("/number", json!(5)),
        ("/base/repo/id", json!(1480000234)),
        ("/base/ref", json!("other")),
        ("/head/repo/id", json!(REPOSITORY)),
        ("/head/ref", json!("other")),
        ("/user/id", json!(235)),
    ] {
        let mut changed = pull.clone();
        *changed.pointer_mut(field).unwrap() = invalid;
        let canonical = serde_json::from_value(changed).unwrap();
        assert_eq!(
            attempt.check_canonical_pull(&run, &original, &canonical),
            Err("canonical_pull_request_mismatch"),
            "{field}"
        );
    }
}

#[test]
fn selects_the_attempt_artifact_before_checking_its_name() {
    let fixture = fork_fixture();
    let run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
    let registration = registration();
    let fallback = attempt(&registration);
    let mut candidate = fixture["artifact"].clone();
    candidate["size_in_bytes"] = json!(1000);
    candidate["digest"] = json!(format!("sha256:{DIGEST}"));
    let mut decoy = candidate.clone();
    decoy["id"] = json!(123457);
    let upload = UploadWindow {
        number: 10,
        started: stamp(Some("2026-12-01T23:47:11Z")).unwrap(),
        completed: stamp(Some("2026-12-01T23:47:13Z")).unwrap(),
        policy_upgrade: false,
    };
    let artifacts = |items: Vec<Value>| -> Artifacts {
        serde_json::from_value(json!({"total_count": items.len(), "artifacts": items})).unwrap()
    };

    decoy["name"] = json!("other");
    let ambiguous = artifacts(vec![candidate.clone(), decoy.clone()]);
    assert_eq!(
        ambiguous.original(&fallback, &run, &upload).err(),
        Some("artifact_binding_mismatch")
    );

    decoy["name"] = candidate["name"].clone();
    decoy["workflow_run"]["head_repository_id"] = json!(REPOSITORY);
    let duplicate_name = artifacts(vec![candidate.clone(), decoy]);
    let original = duplicate_name.original(&fallback, &run, &upload).unwrap();
    assert_eq!(original.id, 123456);
    assert_eq!(
        duplicate_name.check_name(original, 4, 1, false),
        Err("artifact_binding_mismatch")
    );

    candidate["name"] = json!("mathesis-proof-decision-5-1");
    let wrong_name = artifacts(vec![candidate]);
    let original = wrong_name.original(&fallback, &run, &upload).unwrap();
    assert_eq!(
        wrong_name.check_name(original, 4, 1, false),
        Err("artifact_binding_mismatch")
    );
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn proof_reviewer_replays_a_missing_attempt_and_publishes_one_receipt() {
    retry_delivery(ReceiptScenario::MissingWebhook).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn signed_webhook_recovers_when_artifact_appears_without_redelivery() {
    retry_delivery(ReceiptScenario::TemporaryFailures).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn shared_quota_preserves_signed_proof_work_and_remaining_claims() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let settings = receipt_settings();
    let publishing_replica = receipt_app(&settings, &origin).await;
    let proof_replica = receipt_app(&settings, &origin).await;
    let reset = DateTime::now().timestamp_millis() / 1000 + 600;
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let routes = Router::new().route(
        "/app/installations/20/access_tokens",
        post(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async move {
                (
                    StatusCode::FORBIDDEN,
                    [
                        ("x-ratelimit-resource", "core".to_owned()),
                        ("x-ratelimit-remaining", "0".to_owned()),
                        ("x-ratelimit-reset", reset.to_string()),
                    ],
                    Json(json!({"message":"API rate limit exceeded"})),
                )
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await });
    assert!(publishing_replica
        .problem_provisioner
        .proof_access("20", REPOSITORY)
        .await
        .is_err());
    proof_replica
        .store
        .db
        .collection("proofProblems")
        .insert_one(registration_document())
        .await
        .unwrap();
    let response = router(proof_replica.clone())
        .await
        .unwrap()
        .oneshot(signed_request(&proof_replica, &completed_event(1)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let inbox = proof_replica.store.proof_attempts().await.unwrap();
    let key = doc! {"_id":attempt(&registration()).key()};
    inbox
        .update_one(
            key.clone(),
            doc! {"$set":{"receiptClaims":RECEIPT_MAX_RETRIES}},
        )
        .await
        .unwrap();
    assert_eq!(process_pending(&proof_replica).await.unwrap(), 1);
    let pending = inbox.find_one(key.clone()).await.unwrap().unwrap();
    assert_eq!(
        pending
            .get_datetime("receiptDueAt")
            .unwrap()
            .timestamp_millis(),
        reset * 1000
    );
    assert_eq!(
        pending.get_i32("receiptClaims").unwrap(),
        RECEIPT_MAX_RETRIES
    );
    assert_eq!(process_pending(&publishing_replica).await.unwrap(), 0);
    // A verified, archived result is already publishable when its merge hits the same gate.
    let bytes = b"archived policy upgrade";
    let archived = doc! {
        "archive":Binary {subtype:mongodb::bson::spec::BinarySubtype::Generic, bytes:bytes.to_vec()},
        "citation":{"runId":RUN.to_string(), "runAttempt":1i64, "verdict":POLICY_UPGRADE,
            "topicProof":{}, "receiptEvidence":{"artifactDigest":format!("sha256:{}",hash(bytes))}}
    };
    inbox.update_one(key.clone(), doc! {
        "$set":{"verifiedReceipt":&archived, "receiptDueAt":DateTime::now(), "mergeClaims":RECEIPT_MAX_RETRIES},
        "$unset":{"expiresAt":""},
    }).await.unwrap();
    assert_eq!(process_pending(&proof_replica).await.unwrap(), 1);
    let published = inbox.find_one(key).await.unwrap().unwrap();
    assert!(published.get_bool("receiptPublished").unwrap());
    assert_eq!(published.get_str("receiptStatus").unwrap(), POLICY_UPGRADE);
    assert_eq!(
        published.get_document("verifiedReceipt").unwrap(),
        &archived
    );
    assert_eq!(
        published.get_i32("mergeClaims").unwrap(),
        RECEIPT_MAX_RETRIES
    );
    assert!(!published.contains_key("mergeStatus"));
    assert_eq!(
        published
            .get_datetime("receiptDueAt")
            .unwrap()
            .timestamp_millis(),
        reset * 1000
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    proof_replica.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn signed_completion_stops_after_five_followups() {
    retry_delivery(ReceiptScenario::DeadlineBudget).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn elapsed_worker_deadline_cannot_schedule_past_inbox_expiry() {
    retry_delivery(ReceiptScenario::DeadlineExpiry).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn completion_captures_source_and_archived_receipt_resumes_offline() {
    retry_delivery(ReceiptScenario::ArchivedRecovery).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn signed_completion_recovers_when_the_exact_attempt_still_looks_in_progress() {
    retry_delivery(ReceiptScenario::RunCompletionLag).await;
}

#[test]
fn receipt_retry_budget_only_applies_to_temporary_failures_before_expiry() {
    let lease = DateTime::from_millis(RECEIPT_LEASE_MS);
    let mut saved = doc! {"expiresAt": DateTime::from_millis(RECEIPT_LEASE_MS + 1)};
    let unavailable = read_status(StatusCode::SERVICE_UNAVAILABLE, "github_unavailable");
    let retry =
        |saved: &Document, reason| retry_receipt(saved, lease, policy::pending_receipt(reason));
    for reason in [
        unavailable,
        "artifact_unavailable",
        "artifact_upload_pending",
        "workflow_source_pending",
        "run_completion_pending",
    ] {
        assert!(retry(&saved, reason), "{reason}");
    }
    for reason in [
        read_status(StatusCode::FORBIDDEN, "github_unavailable"),
        read_status(StatusCode::GONE, "artifact_download_failed"),
        "workflow_source_unavailable",
        "run_not_successful",
        "artifact_binding_mismatch",
        "artifact_digest_mismatch",
        "canonical_pull_request_mismatch",
    ] {
        assert!(!retry(&saved, reason), "{reason}");
    }
    saved.insert("receiptClaims", RECEIPT_MAX_RETRIES - 1);
    assert!(retry(&saved, unavailable));
    saved.insert("receiptClaims", RECEIPT_MAX_RETRIES);
    assert!(!retry(&saved, unavailable));
    saved.remove("receiptClaims");
    saved.insert("expiresAt", lease);
    assert!(!retry(&saved, unavailable));
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn delayed_first_success_requires_its_own_captured_source_after_second_attempt_fails() {
    receipt_delivery("proved").await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn verified_disproof_is_public_after_a_failed_rerun_and_inbox_replay() {
    receipt_delivery("disproved").await;
}

fn receipt_settings() -> Settings {
    let mut settings = crate::provisioning::tests::settings();
    settings.insert("GITHUB_WEBHOOK_SECRET".into(), "test-proof-app-hook".into());
    settings.insert("MONGODB_URI".into(), env::var("TEST_MONGODB_URI").unwrap());
    settings.insert(
        "MONGODB_DATABASE".into(),
        format!("proof_receipt_test_{}", ObjectId::new()),
    );
    settings
}

fn completed_event(run_attempt: i64) -> Value {
    json!({
        "action": "completed", "installation": {"id": 20}, "repository": {"id": REPOSITORY},
        "workflow_run": {"id": RUN, "run_attempt": run_attempt, "workflow_id": WORKFLOW,
            "repository": {"id": REPOSITORY}, "status": "completed", "conclusion": "success",
            "path": PATH, "event": "pull_request"}
    })
}

fn progress_event(run_attempt: i64) -> Value {
    let mut event = completed_event(run_attempt);
    event["action"] = json!("in_progress");
    event["workflow_run"]["status"] = json!("in_progress");
    event["workflow_run"]["conclusion"] = Value::Null;
    event
}

fn awaiting_registration() -> Document {
    let mut problem = registration_document();
    problem.remove("target");
    problem.insert("stage", "provisioning");
    problem.insert(
        "provisioning",
        doc! {"step": "awaiting_target", "workflowHookId": "43"},
    );
    problem
        .get_document_mut("repository")
        .unwrap()
        .insert("publicationCommitSha", BASE);
    problem
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn early_topic_receipt_waits_for_the_original_publication() {
    let mut settings = receipt_settings();
    settings.insert(
        "GITHUB_REPOSITORY_WEBHOOK_SECRET".into(),
        "test-proof-repository-hook".into(),
    );
    let app = receipt_app(&settings, "http://127.0.0.1:1/").await;
    // A new index cannot be part of the shared catalog startup barrier.
    // Reserve its name on a different path to force any such build to fail.
    app.store
        .db
        .run_command(doc! {"createIndexes":"proofProblems", "indexes":[
            {"key":{"fixture":1}, "name":"pendingProofRuns.runId_1"}
        ]})
        .await
        .unwrap();
    app.store.initialize_catalog_indexes().await.unwrap();
    let problems = app.store.problems().await.unwrap();
    let inbox = app.store.proof_attempts().await.unwrap();
    let mut event = completed_event(1);
    event["workflow_run"]["path"] = json!(PROOF_WORKFLOW);
    event["workflow_run"]["event"] = json!("pull_request_target");
    event["workflow_run"]["id"] = json!(50917721881_u64);
    event["workflow_run"]["head_sha"] = json!("02064f0c562d7f00d6974400d9dc8c8bca95cf52");
    event["workflow_run"]["head_branch"] = json!("feat/lean-proof");
    let send = async |e: Value| {
        let key = if e.get("installation").is_some() {
            app.github_webhook_key.as_ref().unwrap()
        } else {
            app.github_repository_webhook_key.as_ref().unwrap()
        };
        router(app.clone())
            .await
            .unwrap()
            .oneshot(signed_by(key, &e))
            .await
            .unwrap()
            .status()
    };
    assert_eq!(send(event.clone()).await, StatusCode::NO_CONTENT);
    problems.insert_one(awaiting_registration()).await.unwrap();
    let mut wrong = event.clone();
    wrong["installation"]["id"] = json!(21);
    assert_eq!(send(wrong).await, StatusCode::NO_CONTENT);
    let mut unrelated = event.clone();
    unrelated["workflow_run"]["event"] = json!("push");
    assert_eq!(send(unrelated).await, StatusCode::NO_CONTENT);
    let mut hook = event.clone();
    hook.as_object_mut().unwrap().remove("installation");
    hook["workflow_run"]["head_repository"] = json!({"id": REPOSITORY + 1});
    hook["workflow_run"]["head_branch"] = json!("feat/source-review-proof");
    let (first, second) = tokio::join!(send(event.clone()), send(hook));
    assert_eq!(
        (first, second),
        (StatusCode::ACCEPTED, StatusCode::ACCEPTED)
    );
    let saved = problems.find_one(doc! {}).await.unwrap().unwrap();
    assert_eq!(saved.get_array("pendingProofRuns").unwrap().len(), 1);
    assert!(!saved.contains_key("target"));
    assert_eq!(process_pending(&app).await.unwrap(), 0);
    let locator = doc! {"_id":saved.get("_id"), "earlyPublication":true};
    assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 1);
    assert_eq!(
        inbox.find_one(doc! {}).await.unwrap(),
        Some(locator.clone())
    );
    problems
        .update_one(
            doc! {},
            doc! {"$set": {
                "stage":"ready", "target":registration_document().get("target").unwrap(),
                "repository.publicationCommitSha": LATER_HEAD
            }},
        )
        .await
        .unwrap();
    let restarted = receipt_app(&settings, "http://127.0.0.1:1/").await;
    assert_eq!(process_pending(&restarted).await.unwrap(), 0);
    assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 0);
    let rejected = problems.find_one(doc! {}).await.unwrap().unwrap();
    assert!(rejected.get_array("pendingProofRuns").unwrap().is_empty());
    let first = saved.get_array("pendingProofRuns").unwrap()[0]
        .as_document()
        .unwrap();
    assert_eq!(
        rejected.get_array("rejectedProofRuns").unwrap()[0]
            .as_document()
            .unwrap()
            .get_document("attempt")
            .unwrap(),
        first
    );

    // A changed attempt ahead of a valid one cannot starve the next handoff.
    let mut valid = first.clone();
    valid.insert("publicationCommitSha", LATER_HEAD);
    valid.insert("runId", "50918588202");
    inbox.insert_one(locator.clone()).await.unwrap();
    problems
        .update_one(doc! {}, doc! {"$set":{"pendingProofRuns":[first, &valid]}})
        .await
        .unwrap();
    // Simulate interruption after the inbox write but before the acknowledgement.
    let ready = problems.find_one(doc! {}).await.unwrap().unwrap();
    assert!(handoff_early_run(&app, &ready, &valid).await.unwrap());
    let initial = inbox
        .find_one(doc! {"runId":"50918588202"})
        .await
        .unwrap()
        .unwrap();
    let (a, b) = tokio::join!(handoff_early_runs(&restarted), handoff_early_runs(&app));
    a.unwrap();
    b.unwrap();
    assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 1);
    assert_eq!(initial, inbox.find_one(doc! {}).await.unwrap().unwrap());
    assert_eq!(initial.get_str("runId").unwrap(), "50918588202");
    assert!(!initial.contains_key("receiptClaims"));
    let settled = problems.find_one(doc! {}).await.unwrap().unwrap();
    assert!(settled.get_array("pendingProofRuns").unwrap().is_empty());
    assert_eq!(settled.get_array("rejectedProofRuns").unwrap().len(), 1);
    // A notification racing the ready transition can leave only a locator.
    inbox
        .insert_many((0..10_000).map(|i| doc! {"_id":format!("20:42:{i}:1")}))
        .await
        .unwrap();
    app.store
        .db
        .run_command(doc! {"profile":2,"filter":{"command.aggregate":"proofWorkflowAttempts"}})
        .await
        .unwrap();
    inbox.insert_one(locator.clone()).await.unwrap();
    handoff_early_runs(&restarted).await.unwrap();
    assert!(inbox.find_one(locator).await.unwrap().is_none());
    assert_eq!(
        initial,
        inbox
            .find_one(doc! {"_id":initial.get("_id")})
            .await
            .unwrap()
            .unwrap()
    );
    let stats = app
        .store
        .db
        .collection::<Document>("system.profile")
        .find_one(doc! {"command.aggregate":"proofWorkflowAttempts"})
        .projection(doc! {"_id":0,"keysExamined":1,"docsExamined":1,"millis":1,"planSummary":1})
        .await
        .unwrap()
        .unwrap();
    eprintln!("early handoff with 10001 attempts: {stats}");
    for field in ["keysExamined", "docsExamined"] {
        let count = stats
            .get_i64(field)
            .or_else(|_| stats.get_i32(field).map(i64::from))
            .unwrap();
        assert!(count <= 4, "{stats}");
    }
    app.store.db.drop().await.unwrap();
}

fn signed_request(app: &App, event: &Value) -> Request<Body> {
    signed_by(app.github_webhook_key.as_ref().unwrap(), event)
}

fn signed_by(key: &hmac::Key, event: &Value) -> Request<Body> {
    let body = event.to_string();
    let signature = hmac::sign(key, body.as_bytes());
    let signature: String = signature
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Request::post("/api/github/webhook")
        .header("x-github-event", "workflow_run")
        .header("x-hub-signature-256", format!("sha256={signature}"))
        .body(Body::from(body))
        .unwrap()
}

fn artifact_metadata(mut item: Value, bytes: &[u8]) -> Value {
    item["size_in_bytes"] = json!(bytes.len());
    item["digest"] = json!(format!("sha256:{}", hash(bytes)));
    item
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProviderState {
    RunInProgress,
    InstallationUnavailable,
    GraphqlUnavailable,
    GraphqlGated,
    MissingFile,
    ExactFile,
    EarlierArtifact,
    CurrentArtifact,
    LaterSourceWithArtifact,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiptScenario {
    MissingWebhook,
    TemporaryFailures,
    DeadlineBudget,
    DeadlineExpiry,
    ArchivedRecovery,
    RunCompletionLag,
}

async fn receipt_app(settings: &Settings, origin: &str) -> App {
    let mut app = Application::new(
        json!({"name":"Lean4Human", "permissionNamespace":"lean4human", "layout":"focus", "theme":"nyx"}),
        settings,
    )
    .await
    .unwrap();
    Arc::get_mut(&mut app)
        .unwrap()
        .problem_provisioner
        .set_test_origin(origin.parse().unwrap());
    app
}

async fn receipt_get(app: &App, path: &str) -> axum::response::Response {
    router(app.clone())
        .await
        .unwrap()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn receipt_json(app: &App, path: &str) -> Value {
    let response = receipt_get(app, path).await;
    assert_eq!(response.status(), StatusCode::OK, "{path}");
    serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await.unwrap()).unwrap()
}

fn receipt_reviewer_routes() -> Router {
    Router::new()
        .route(
            "/oauth/userinfo",
            get(|headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], "Bearer test-reviewer-token");
                Json(json!({"sub":"receipt-reviewer"}))
            }),
        )
        .route(
            "/api/v1/orgs/publisher/authorization",
            get(|headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], "Bearer test-reviewer-token");
                Json(json!({"id":"publisher", "your_role":"admin"}))
            }),
        )
}

async fn retry_delivery(scenario: ReceiptScenario) {
    use ProviderState::*;

    let fixture: Value = serde_json::from_str(MOCK).unwrap();
    let mut run = fixture["attempt"].clone();
    run["run_attempt"] = json!(2);
    let mut source = fixture["source"].clone();
    source["data"]["node"]["workflowRun"]["runAttempt"] = json!(2);
    let mut jobs = fixture["jobs"].clone();
    jobs["jobs"][0]["run_attempt"] = json!(2);
    let upload = &mut jobs["jobs"][0]["steps"][0];
    upload["started_at"] = json!("2026-12-01T23:49:11Z");
    upload["completed_at"] = json!("2026-12-01T23:49:13Z");
    let bytes = archive(&fixture, "proved", b"original kernel result");
    let artifact_digest = format!("sha256:{}", hash(&bytes));
    let earlier = artifact_metadata(fixture["artifact"].clone(), &bytes);
    let mut current = earlier.clone();
    current["id"] = json!(ARTIFACT + 1);
    current["name"] = json!("mathesis-proof-decision-4-2");
    current["created_at"] = json!("2026-12-01T23:49:12Z");

    let mut settings = receipt_settings();
    if scenario == ReceiptScenario::MissingWebhook {
        settings.extend(crate::auth::tests::settings());
        settings.insert("L4H_PUBLISHER_ORG_ID".into(), "publisher".into());
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let mut app = receipt_app(&settings, &origin).await;
    Arc::get_mut(&mut app).unwrap().org_base = origin.parse().unwrap();

    let provider = Arc::new(Mutex::new(match scenario {
        ReceiptScenario::RunCompletionLag => RunInProgress,
        ReceiptScenario::TemporaryFailures => InstallationUnavailable,
        ReceiptScenario::DeadlineBudget | ReceiptScenario::DeadlineExpiry => GraphqlGated,
        ReceiptScenario::MissingWebhook | ReceiptScenario::ArchivedRecovery => ExactFile,
    }));
    let graphql_gate = Arc::new(Semaphore::new(0));
    let installation_calls = Arc::new(AtomicUsize::new(0));
    let graphql_calls = Arc::new(AtomicUsize::new(0));
    let registry_requests = Arc::new(AtomicUsize::new(0));
    let second_revision_requests = Arc::new(AtomicUsize::new(0));
    let archive_requests = Arc::new(AtomicUsize::new(0));
    let set_provider = |state| *provider.lock().unwrap() = state;
    let routes = receipt_reviewer_routes()
        .route(
            "/app/installations/20/access_tokens",
            post({
                let provider = provider.clone();
                let installation_calls = installation_calls.clone();
                move || async move {
                    installation_calls.fetch_add(1, Ordering::Relaxed);
                    if *provider.lock().unwrap() == InstallationUnavailable {
                        return StatusCode::SERVICE_UNAVAILABLE.into_response();
                    }
                    (
                        StatusCode::CREATED,
                        Json(json!({"token": "mock-read-token"})),
                    )
                        .into_response()
                }
            }),
        )
        .route(
            "/graphql",
            post({
                let provider = provider.clone();
                let graphql_gate = graphql_gate.clone();
                let graphql_calls = graphql_calls.clone();
                let mut missing_file = source.clone();
                missing_file["data"]["node"]["workflowRun"]["file"] = Value::Null;
                let mut later_source = source.clone();
                later_source["data"]["node"]["workflowRun"]["runAttempt"] = json!(3);
                later_source["data"]["node"]["workflowRun"]["file"]["repositoryFileUrl"] =
                    json!(format!("https://github.com/{SOURCE}/blob/main/{PATH}"));
                let suite_id = run["check_suite_node_id"].clone();
                move |headers: HeaderMap, Json(body): Json<Value>| async move {
                    assert_eq!(headers["authorization"], "Bearer mock-read-token");
                    assert_eq!(body["variables"]["suite"], suite_id);
                    let state = *provider.lock().unwrap();
                    graphql_calls.fetch_add(1, Ordering::Relaxed);
                    match state {
                        GraphqlUnavailable => StatusCode::SERVICE_UNAVAILABLE.into_response(),
                        GraphqlGated => {
                            assert!(graphql_gate.acquire().await.is_err());
                            StatusCode::SERVICE_UNAVAILABLE.into_response()
                        }
                        ExactFile => Json(source).into_response(),
                        LaterSourceWithArtifact => Json(later_source).into_response(),
                        _ => Json(missing_file).into_response(),
                    }
                }
            }),
        )
        .route(
            &format!("/repos/{SLUG}/actions/runs/{RUN}"),
            get({
                let run = run.clone();
                move || async move { Json(run) }
            }),
        )
        .route(
            &format!("/repos/{SLUG}/actions/runs/{RUN}/attempts/2"),
            get({
                let provider = provider.clone();
                move || async move {
                    let mut response = run;
                    if *provider.lock().unwrap() == RunInProgress {
                        response["status"] = json!("in_progress");
                        response["conclusion"] = Value::Null;
                    }
                    Json(response)
                }
            }),
        )
        .route(
            &format!("/repos/{SLUG}/actions/runs/{RUN}/attempts/2/jobs"),
            get(move || async move { Json(jobs) }),
        )
        .route(
            &format!("/repos/{SLUG}/actions/runs/{RUN}/artifacts"),
            get({
                let provider = provider.clone();
                move || async move {
                    let artifacts = match *provider.lock().unwrap() {
                        ExactFile if matches!(scenario, ReceiptScenario::MissingWebhook | ReceiptScenario::RunCompletionLag) => {
                            vec![earlier, current]
                        }
                        EarlierArtifact => vec![earlier],
                        CurrentArtifact | LaterSourceWithArtifact => vec![earlier, current],
                        _ => vec![],
                    };
                    Json(json!({"total_count": artifacts.len(), "artifacts": artifacts}))
                }
            }),
        )
        .route(
            &format!("/repositories/{REPOSITORY}/contents/lean/targets.json"),
            get({
                let registry_requests = registry_requests.clone();
                let second_revision_requests = second_revision_requests.clone();
                let registry = fixture["registry"].clone();
                move |headers: HeaderMap, Query(query): Query<BTreeMap<String, String>>| async move {
                    assert_eq!(headers["accept"], "application/vnd.github.raw+json");
                    match query["ref"].as_str() {
                        BASE => { registry_requests.fetch_add(1, Ordering::Relaxed); }
                        HEAD => {
                            if second_revision_requests.fetch_add(1, Ordering::Relaxed) == 0 {
                                return Json(json!({"unexpected":"registry"}));
                            }
                        }
                        other => panic!("unexpected registry ref {other}"),
                    }
                    Json(registry)
                }
            }),
        )
        .route(
            &format!("/repos/{SLUG}/actions/artifacts/{{id}}/zip"),
            get({
                let archive_requests = archive_requests.clone();
                let blob = format!("{origin}blob");
                move |axum::extract::Path(id): axum::extract::Path<u64>| async move {
                    archive_requests.fetch_add(1, Ordering::Relaxed);
                    assert_eq!(id, ARTIFACT + 1, "earlier attempt's archive was selected");
                    (StatusCode::FOUND, [("location", blob)])
                }
            }),
        )
        .route("/blob", get(move || async move { bytes }));
    let (stop, shutdown) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, routes)
            .with_graceful_shutdown(async { shutdown.await.unwrap() })
            .await
            .unwrap();
    });

    let mut problem = registration_document();
    if scenario == ReceiptScenario::ArchivedRecovery {
        problem.insert("number", 1_i64);
    }
    app.store
        .db
        .collection("proofProblems")
        .insert_one(problem)
        .await
        .unwrap();
    let binding = registration();
    let key = doc! {"_id": Attempt { attempt: 2, ..attempt(&binding) }.key()};
    let inbox = app.store.proof_attempts().await.unwrap();
    let proofs = app.store.proof_records().await.unwrap();
    let read_attempt = || async { inbox.find_one(key.clone()).await.unwrap().unwrap() };
    let deliver = async |event: &Value| {
        router(app.clone())
            .await
            .unwrap()
            .oneshot(signed_request(&app, event))
            .await
            .unwrap()
            .status()
    };
    let work = || crate::proofs::process_pending(&app);
    let timed_work = || async {
        let deadline = Duration::from_secs(2);
        let started = Instant::now();
        let calls = graphql_calls.load(Ordering::Relaxed);
        assert_eq!(
            crate::proofs::process_pending_with_timeout(&app, deadline)
                .await
                .unwrap(),
            1
        );
        assert!(started.elapsed() >= deadline);
        assert_eq!(graphql_calls.load(Ordering::Relaxed), calls + 1);
    };
    let unverified = async |reason: &str, scheduled: i32| {
        let saved = read_attempt().await;
        assert_eq!(saved.get_str("receiptStatus").unwrap(), "unverified");
        assert_eq!(saved.get_str("receiptReason").unwrap(), reason);
        assert_eq!(
            saved.get_i32("receiptClaims").unwrap_or_default(),
            scheduled
        );
        assert!(!saved.contains_key("verifiedReceipt"));
        assert_eq!(proofs.count_documents(doc! {}).await.unwrap(), 0);
        saved
    };
    let release_backoff = async |saved: &Document| {
        let due = *saved.get_datetime("receiptDueAt").unwrap();
        assert!(due > DateTime::now());
        assert!(due < *saved.get_datetime("expiresAt").unwrap());
        assert_eq!(work().await.unwrap(), 0);
        let mut lease = key.clone();
        lease.insert("receiptDueAt", due);
        let advanced = inbox
            .update_one(lease, doc! {"$set": {"receiptDueAt": DateTime::now()}})
            .await
            .unwrap();
        assert_eq!(advanced.modified_count, 1);
    };

    if scenario == ReceiptScenario::MissingWebhook {
        let reviewer = crate::auth::tests::proof_reviewer(&app).await;
        let detail = format!("/api/v1/problems/{PROBLEM_ID}");
        let path = format!("{detail}/proofs");
        let replay = format!("/api/v1/admin/problems/{PROBLEM_ID}/proof-attempts/{RUN}/2/replay");
        assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 0);
        assert_eq!(proofs.count_documents(doc! {}).await.unwrap(), 0);
        assert_eq!(receipt_json(&app, &path).await["proofs"], json!([]));
        for _ in 0..2 {
            let status = crate::test_http::expect(
                &app,
                axum::http::Method::POST,
                &replay,
                &reviewer,
                Value::Null,
                200,
            )
            .await;
            assert_eq!(status["status"], "proved", "{status}");
            assert_eq!(receipt_json(&app, &detail).await["problemId"], PROBLEM_ID);
            let history = receipt_json(&app, &path).await;
            assert_eq!(history["status"], "proved");
            let proof = history["proofs"].as_array().unwrap();
            assert_eq!(proof.len(), 1);
            assert_eq!(proof[0]["runId"], RUN.to_string());
            assert_eq!(proof[0]["runAttempt"], 2);
            assert_eq!(proof[0]["verdict"], "proved");
            assert_eq!(proof[0]["proofSha"], HEAD);
            assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 1);
            assert_eq!(proofs.count_documents(doc! {}).await.unwrap(), 1);
            assert_eq!(archive_requests.load(Ordering::Relaxed), 1);
        }
        stop.send(()).unwrap();
        server.await.unwrap();
        app.store.db.drop().await.unwrap();
        return;
    }
    let completed = completed_event(2);
    assert_eq!(deliver(&completed).await, StatusCode::ACCEPTED);
    assert_eq!(graphql_calls.load(Ordering::Relaxed), 0);
    let detail_path = format!("/api/v1/problems/{PROBLEM_ID}");
    let history_path = format!("{detail_path}/proofs");
    let unproved = json!({"status": "unproved", "proofs": [], "nextCursor": null});
    if scenario == ReceiptScenario::RunCompletionLag {
        assert_eq!(work().await.unwrap(), 1);
        let saved = unverified("run_completion_pending", 1).await;
        assert_eq!(graphql_calls.load(Ordering::Relaxed), 0);
        release_backoff(&saved).await;
        set_provider(ExactFile);
        assert_eq!(work().await.unwrap(), 1);
        assert_eq!(receipt_json(&app, &history_path).await["status"], "proved");
        assert_eq!(proofs.count_documents(doc! {}).await.unwrap(), 1);
        assert_eq!(archive_requests.load(Ordering::Relaxed), 1);
        assert_eq!(work().await.unwrap(), 0);
        stop.send(()).unwrap();
        server.await.unwrap();
        app.store.db.drop().await.unwrap();
        return;
    }
    if scenario == ReceiptScenario::DeadlineBudget {
        for followups in 0..=5 {
            timed_work().await;
            assert_eq!(graphql_calls.load(Ordering::Relaxed), followups + 1);
            let saved = unverified("verification_timed_out", followups as i32 + 1).await;
            if followups < 5 {
                release_backoff(&saved).await;
            } else {
                assert!(!saved.contains_key("receiptDueAt"));
            }
        }
        assert_eq!(work().await.unwrap(), 0);
        assert_eq!(installation_calls.load(Ordering::Relaxed), 6);
        assert_eq!(graphql_calls.load(Ordering::Relaxed), 6);
        assert_eq!(archive_requests.load(Ordering::Relaxed), 0);
        assert_eq!(receipt_json(&app, &history_path).await, unproved);
    } else if scenario == ReceiptScenario::DeadlineExpiry {
        // Intake is still valid, but the next lease would extend past expiry.
        let expires =
            DateTime::from_millis(DateTime::now().timestamp_millis() + RECEIPT_LEASE_MS / 2);
        assert_eq!(
            inbox
                .update_one(key.clone(), doc! {"$set": {"expiresAt": expires}})
                .await
                .unwrap()
                .modified_count,
            1
        );
        timed_work().await;
        let saved = unverified("verification_timed_out", 1).await;
        assert!(!saved.contains_key("receiptDueAt"));
        assert_eq!(*saved.get_datetime("expiresAt").unwrap(), expires);

        // A stale due row may still exist before the TTL monitor removes it.
        let past = DateTime::from_millis(DateTime::now().timestamp_millis() - 1);
        assert_eq!(
            inbox
                .update_one(
                    key.clone(),
                    doc! {"$set": {"expiresAt": past, "receiptDueAt": past}}
                )
                .await
                .unwrap()
                .modified_count,
            1
        );
        assert_eq!(work().await.unwrap(), 0);
        assert_eq!(installation_calls.load(Ordering::Relaxed), 1);
        assert_eq!(graphql_calls.load(Ordering::Relaxed), 1);
        assert_eq!(archive_requests.load(Ordering::Relaxed), 0);
        assert_eq!(receipt_json(&app, &history_path).await, unproved);
    } else if scenario == ReceiptScenario::ArchivedRecovery {
        assert_eq!(work().await.unwrap(), 1);
        let pending = unverified("artifact_unavailable", 1).await;
        let captured = pending.get_document("workflowSource").unwrap();
        let workflow = captured.get_document("workflowRun").unwrap();
        assert_eq!(workflow.get_i64("runAttempt").unwrap(), 2);
        assert_eq!(workflow.get_i64("databaseId").unwrap(), RUN as i64);
        assert_eq!(
            workflow
                .get_document("file")
                .unwrap()
                .get_str("repositoryFileUrl")
                .unwrap(),
            format!("https://github.com/{SOURCE}/blob/{REVISION}/{PATH}")
        );
        assert_eq!(archive_requests.load(Ordering::Relaxed), 0);
        assert_eq!(receipt_json(&app, &history_path).await, unproved);
        release_backoff(&pending).await;

        // Reject the public insert after the worker verifies and saves the archive.
        let publication_validation = async |level: &str| {
            app.store
                .db
                .run_command(doc! {
                    "collMod": proofs.name(), "validator": {"verdict": {"$ne": "proved"}},
                    "validationLevel": level
                })
                .await
                .unwrap();
        };
        publication_validation("strict").await;
        set_provider(LaterSourceWithArtifact);
        let error = work().await.unwrap_err();
        assert_eq!(error.1, "database_unavailable");
        assert_eq!(graphql_calls.load(Ordering::Relaxed), 2);
        assert_eq!(archive_requests.load(Ordering::Relaxed), 1);
        let saved = read_attempt().await;
        assert_eq!(saved.get_document("workflowSource").unwrap(), captured);
        assert_eq!(
            saved.get_str("repositoryId").unwrap(),
            REPOSITORY.to_string()
        );
        assert_ne!(saved.get_bool("receiptPublished").ok(), Some(true));
        assert!(!saved.contains_key("expiresAt"));
        let archived = saved.get_document("verifiedReceipt").unwrap();
        let evidence = archived
            .get_document("citation")
            .unwrap()
            .get_document("receiptEvidence")
            .unwrap();
        assert_eq!(
            evidence.get_str("artifactId").unwrap(),
            (ARTIFACT + 1).to_string()
        );
        assert_eq!(evidence.get_str("artifactDigest").unwrap(), artifact_digest);
        assert_eq!(
            format!(
                "sha256:{}",
                hash(archived.get_binary_generic("archive").unwrap())
            ),
            artifact_digest
        );
        assert_eq!(proofs.count_documents(doc! {}).await.unwrap(), 0);
        assert_eq!(receipt_json(&app, &history_path).await, unproved);
        assert_eq!(work().await.unwrap(), 0);
        publication_validation("off").await;

        // Both inbox claims used fresh authorized sessions, but the frozen registry was fetched once.
        assert_eq!(registry_requests.load(Ordering::Relaxed), 1);

        let access = app
            .problem_provisioner
            .proof_access("20", REPOSITORY)
            .await
            .unwrap();
        let wrong_repo = Attempt {
            repository: REPOSITORY + 1,
            ..attempt(&binding)
        };
        assert_eq!(
            wrong_repo.frozen_registry(&access).await.err(),
            Some("github_unavailable")
        );
        let mut changed = registration();
        changed.baseline_sha = "main".into();
        assert_eq!(
            attempt(&changed).frozen_registry(&access).await.err(),
            Some("github_unavailable")
        );
        changed.baseline_sha = HEAD.into();
        let other_revision = attempt(&changed);
        assert_eq!(
            other_revision.frozen_registry(&access).await.err(),
            Some("invalid_github_response")
        );
        assert!(other_revision.frozen_registry(&access).await.is_ok());
        assert!(other_revision.frozen_registry(&access).await.is_ok());
        assert_eq!(second_revision_requests.load(Ordering::Relaxed), 2);
        assert_eq!(registry_requests.load(Ordering::Relaxed), 1);
        drop(access);

        // Advance the persisted lease as if it elapsed while the service was down.
        assert_eq!(
            inbox
                .update_one(
                    key.clone(),
                    doc! {"$set": {
                        "receiptDueAt": DateTime::now(), "receiptClaims": RECEIPT_MAX_CLAIMS
                    }}
                )
                .await
                .unwrap()
                .modified_count,
            1
        );
        stop.send(()).unwrap();
        server.await.unwrap();
        drop(app);

        let restarted = receipt_app(&settings, &origin).await;
        assert_eq!(crate::proofs::process_pending(&restarted).await.unwrap(), 1);
        assert_eq!(crate::proofs::process_pending(&restarted).await.unwrap(), 0);
        let published = restarted
            .store
            .proof_attempts()
            .await
            .unwrap()
            .find_one(key)
            .await
            .unwrap()
            .unwrap();
        assert!(published.get_bool("receiptPublished").unwrap());
        assert!(!published.contains_key("receiptDueAt"));
        assert_eq!(published.get_document("verifiedReceipt").unwrap(), archived);

        let repo_url = format!("https://github.com/{SLUG}");
        let detail = receipt_json(&restarted, &detail_path).await;
        assert_eq!(detail["problemId"], PROBLEM_ID);
        assert_eq!(detail["status"], "proved");
        assert_eq!(detail["repository"]["id"], REPOSITORY.to_string());
        assert_eq!(detail["repository"]["url"], repo_url);
        let history = receipt_json(&restarted, &history_path).await;
        assert_eq!(history["status"], "proved");
        assert_eq!(history["proofs"].as_array().unwrap().len(), 1);
        let proof = &history["proofs"][0];
        assert_eq!(proof["verdict"], "proved");
        assert_eq!(proof["proofSha"], HEAD);
        assert_eq!(proof["proofUrl"], format!("{repo_url}/commit/{HEAD}"));
        assert_eq!(proof["runId"], RUN.to_string());
        assert_eq!(proof["runAttempt"], 2);
        assert_eq!(
            proof["runUrl"],
            format!("{repo_url}/actions/runs/{RUN}/attempts/2")
        );
        assert_eq!(proof["pullRequestNumber"], "4");
        assert_eq!(
            proof["author"],
            json!({"githubId": "234", "login": "fixture-author"})
        );
        for path in ["/api/v1/problems/1", "/api/v1/problems/1/proofs"] {
            assert_eq!(
                receipt_get(&restarted, path).await.status(),
                StatusCode::NOT_FOUND
            );
        }
        restarted.store.db.drop().await.unwrap();
        return;
    } else {
        for (index, (reason, next)) in [
            (
                "installation_read_temporarily_unavailable",
                GraphqlUnavailable,
            ),
            ("github_temporarily_unavailable", MissingFile),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(work().await.unwrap(), 1);
            release_backoff(&unverified(reason, index as i32 + 1).await).await;
            set_provider(next);
        }
        assert_eq!(work().await.unwrap(), 1);
        let pending_file = unverified("workflow_source_pending", 3).await;
        assert!(!pending_file.contains_key("workflowSource"));
        release_backoff(&pending_file).await;

        set_provider(ExactFile);
        assert_eq!(deliver(&progress_event(2)).await, StatusCode::ACCEPTED);
        let capture = read_attempt().await;
        let workflow = capture
            .get_document("workflowSource")
            .unwrap()
            .get_document("workflowRun")
            .unwrap();
        assert_eq!(workflow.get_i64("runAttempt").unwrap(), 2);
        assert_eq!(
            workflow
                .get_document("file")
                .unwrap()
                .get_str("repositoryFileUrl")
                .unwrap(),
            fixture["source"]["data"]["node"]["workflowRun"]["file"]["repositoryFileUrl"]
                .as_str()
                .unwrap()
        );

        // The same null live file now has a verified capture for this attempt.
        set_provider(MissingFile);
        assert_eq!(work().await.unwrap(), 1);
        release_backoff(&unverified("artifact_unavailable", 4).await).await;
        set_provider(EarlierArtifact);
        assert_eq!(work().await.unwrap(), 1);
        release_backoff(&unverified("artifact_unavailable", 5).await).await;
        assert_eq!(archive_requests.load(Ordering::Relaxed), 0);

        set_provider(CurrentArtifact);
        assert_eq!(work().await.unwrap(), 1);
        let published = read_attempt().await;
        let citation = published
            .get_document("verifiedReceipt")
            .unwrap()
            .get_document("citation")
            .unwrap();
        assert_eq!(citation.get_i64("runAttempt").unwrap(), 2);
        assert_eq!(citation.get_str("verdict").unwrap(), "proved");
        let evidence = citation.get_document("receiptEvidence").unwrap();
        assert_eq!(
            evidence.get_str("artifactId").unwrap(),
            (ARTIFACT + 1).to_string()
        );
        assert_eq!(proofs.count_documents(doc! {}).await.unwrap(), 1);
        let history = receipt_json(&app, &history_path).await;
        assert_eq!(history["status"], "proved");
        assert_eq!(history["proofs"].as_array().unwrap().len(), 1);
        assert_eq!(history["proofs"][0]["runAttempt"], 2);
        assert!(!published.contains_key("receiptDueAt"));
        assert_eq!(work().await.unwrap(), 0);
        assert_eq!(archive_requests.load(Ordering::Relaxed), 1);
    }
    graphql_gate.close();
    stop.send(()).unwrap();
    server.await.unwrap();
    app.store.db.drop().await.unwrap();
}

async fn receipt_delivery(verdict: &str) {
    let settings = receipt_settings();
    let mut app = Application::new(
        json!({"name":"Lean4Human", "permissionNamespace":"lean4human", "layout":"focus", "theme":"nyx"}),
        &settings,
    )
    .await
    .unwrap();
    let fixture = fork_fixture();
    let opposite_verdict = if verdict == "proved" {
        "disproved"
    } else {
        "proved"
    };
    let mut later = fixture.clone();
    later["attempt"]["id"] = json!(LATER_RUN);
    later["attempt"]["node_id"] = json!(LATER_NODE);
    later["attempt"]["check_suite_node_id"] = json!(LATER_SUITE);
    later["attempt"]["head_sha"] = json!(LATER_HEAD);
    let node = &mut later["source"]["data"]["node"];
    node["id"] = json!(LATER_SUITE);
    node["commit"]["oid"] = json!(LATER_HEAD);
    node["workflowRun"]["id"] = json!(LATER_NODE);
    node["workflowRun"]["databaseId"] = json!(LATER_RUN);
    later["jobs"]["jobs"][0]["run_id"] = json!(LATER_RUN);
    later["jobs"]["jobs"][0]["head_sha"] = json!(LATER_HEAD);
    later["artifact"]["id"] = json!(LATER_ARTIFACT);
    later["artifact"]["workflow_run"]["id"] = json!(LATER_RUN);
    later["artifact"]["workflow_run"]["head_sha"] = json!(LATER_HEAD);
    let mut identity = original_identity();
    identity["head"] = json!(LATER_HEAD);
    let later_archive = archive_with_identity(
        &later,
        opposite_verdict,
        b"original kernel result",
        identity,
    );
    let archive = archive(&fixture, verdict, b"original kernel result");
    let listing = |fixture: &Value, bytes: &[u8]| json!({"total_count": 1, "artifacts": [artifact_metadata(fixture["artifact"].clone(), bytes)]});
    let later_metadata = listing(&later, &later_archive);
    let metadata = listing(&fixture, &archive);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    Arc::get_mut(&mut app)
        .unwrap()
        .problem_provisioner
        .set_test_origin(origin.parse().unwrap());
    let (stop, shutdown) = tokio::sync::oneshot::channel();
    let blob = format!("{origin}blob");
    let later_blob = format!("{origin}later-blob");
    let canonical_author_available = Arc::new(AtomicBool::new(false));
    let wrong_archive = Arc::new(AtomicBool::new(false));
    let current_attempt = Arc::new(AtomicI64::new(1));
    // Counters follow the provider sequence: installation token, current run REST, check suite GraphQL.
    let capture_requests = Arc::new([
        AtomicUsize::new(0),
        AtomicUsize::new(0),
        AtomicUsize::new(0),
    ]);
    let take_capture_requests = || {
        capture_requests
            .each_ref()
            .map(|counter| counter.swap(0, Ordering::AcqRel))
    };
    let delay_token = Arc::new(AtomicBool::new(false));
    let token_requested = Arc::new(tokio::sync::Notify::new());
    let release_token = Arc::new(tokio::sync::Notify::new());
    let delay_current = Arc::new(AtomicBool::new(false));
    let current_requested = Arc::new(tokio::sync::Notify::new());
    let release_current = Arc::new(tokio::sync::Notify::new());
    let routes = Router::new()
        .route("/app/installations/20/access_tokens", post({
            let calls = capture_requests.clone();
            let delay = delay_token.clone();
            let requested = token_requested.clone();
            let release = release_token.clone();
            move |Json(body): Json<Value>| {
                calls[0].fetch_add(1, Ordering::Relaxed);
                let gate = delay.swap(false, Ordering::AcqRel).then(|| (requested.clone(), release.clone()));
                async move {
                    assert_eq!(body, json!({
                        "repository_ids": [REPOSITORY],
                        "permissions": {"actions": "read", "checks": "read", "contents": "read", "pull_requests": "read"}
                    }));
                    if let Some((requested, release)) = gate {
                        requested.notify_one();
                        release.notified().await;
                    }
                    (StatusCode::CREATED, Json(json!({"token": "mock-read-token"})))
                }
            }
        }))
        .route("/graphql", post({
            let response = fixture["source"].clone();
            let calls = capture_requests.clone();
            let later_source = later["source"].clone();
            let current_attempt = current_attempt.clone();
            move |headers: HeaderMap, Json(body): Json<Value>| {
                calls[2].fetch_add(1, Ordering::Relaxed);
                assert_eq!(headers["authorization"], "Bearer mock-read-token");
                let response = match body["variables"]["suite"].as_str().unwrap() {
                    LATER_SUITE => later_source.clone(),
                    "CS_kwDOWDb1jc8AAAAdc_cekQ" => {
                        let mut response = response.clone();
                        let attempt = current_attempt.load(Ordering::Acquire);
                        response["data"]["node"]["workflowRun"]["runAttempt"] = json!(attempt);
                        if attempt == 2 {
                            response["data"]["node"]["workflowRun"]["file"]["repositoryFileUrl"] =
                                json!(format!("https://github.com/{SOURCE}/blob/main/{PATH}"));
                        }
                        response
                    }
                    suite => panic!("unexpected check suite {suite}"),
                };
                async { Json(response) }
            }
        }))
        .route(&format!("/repos/{SLUG}/actions/runs/{RUN}/attempts/1"), get({
            let response = fixture["attempt"].clone();
            move || async move { Json(response) }
        }))
        .route(&format!("/repos/{SLUG}/actions/runs/{RUN}/attempts/2"), get({
            let mut response = fixture["attempt"].clone();
            response["run_attempt"] = json!(2);
            response["conclusion"] = json!("failure");
            move || async move { Json(response) }
        }))
        .route(&format!("/repos/{SLUG}/actions/runs/{RUN}"), get({
            let response = fixture["attempt"].clone();
            let current_attempt = current_attempt.clone();
            let calls = capture_requests.clone();
            let delay = delay_current.clone();
            let requested = current_requested.clone();
            let release = release_current.clone();
            move || async move {
                calls[1].fetch_add(1, Ordering::Relaxed);
                if delay.swap(false, Ordering::AcqRel) {
                    requested.notify_one();
                    release.notified().await;
                }
                let mut response = response;
                let attempt = current_attempt.load(Ordering::Acquire);
                response["run_attempt"] = json!(attempt);
                if attempt == 1 {
                    response["status"] = json!("in_progress");
                    response["conclusion"] = Value::Null;
                } else {
                    response["conclusion"] = json!("failure");
                }
                Json(response)
            }
        }))
        .route(&format!("/repos/{SLUG}/actions/runs/{RUN}/attempts/1/jobs"), get({
            let response = fixture["jobs"].clone();
            move || async move { Json(response) }
        }))
        .route(&format!("/repos/{SLUG}/actions/runs/{RUN}/artifacts"), get(move || async move {
            Json(metadata)
        }))
        .route(&format!("/repos/{SLUG}/actions/runs/{LATER_RUN}/attempts/1"), get({
            let response = later["attempt"].clone();
            move || async move { Json(response) }
        }))
        .route(&format!("/repos/{SLUG}/actions/runs/{LATER_RUN}/attempts/1/jobs"), get({
            let response = later["jobs"].clone();
            move || async move { Json(response) }
        }))
        .route(&format!("/repos/{SLUG}/actions/runs/{LATER_RUN}/artifacts"), get(move || async move {
            Json(later_metadata)
        }))
        .route(&format!("/repositories/{REPOSITORY}/contents/lean/targets.json"), get({
            let response = fixture["registry"].clone();
            move |headers: HeaderMap, Query(query): Query<BTreeMap<String, String>>| async move {
                assert_eq!(headers["accept"], "application/vnd.github.raw+json");
                assert_eq!(query["ref"], BASE);
                Json(response)
            }
        }))
        .route(&format!("/repos/{SLUG}/actions/artifacts/{ARTIFACT}/zip"), get(move || async move {
            (StatusCode::FOUND, [("location", blob)])
        }))
        .route(&format!("/repos/{SLUG}/actions/artifacts/{LATER_ARTIFACT}/zip"), get(move || async move {
            (StatusCode::FOUND, [("location", later_blob)])
        }))
        .route(&format!("/repos/{SLUG}/pulls/4"), get({
            let response = fixture["fork"]["pull"].clone();
            let canonical_author_available = canonical_author_available.clone();
            move |headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], "Bearer mock-read-token");
                let mut response = response;
                if !canonical_author_available.load(Ordering::Acquire) {
                    response["user"]["id"] = json!(235);
                }
                Json(response)
            }
        }))
        .route("/blob", get({
            let wrong_archive = wrong_archive.clone();
            move |headers: HeaderMap| async move {
                assert!(!headers.contains_key("authorization"));
                let mut bytes = archive;
                if wrong_archive.load(Ordering::Acquire) {
                    bytes[0] ^= 1;
                }
                bytes
            }
        }))
        .route("/later-blob", get(move |headers: HeaderMap| async move {
            assert!(!headers.contains_key("authorization"));
            later_archive
        }));
    let server = tokio::spawn(async move {
        axum::serve(listener, routes)
            .with_graceful_shutdown(async {
                let _ = shutdown.await;
            })
            .await
            .unwrap();
    });
    let binding = registration();
    app.store
        .db
        .collection("proofProblems")
        .insert_one(registration_document())
        .await
        .unwrap();
    let completed = completed_event(1);
    let service = router(app.clone()).await.unwrap();
    let send_event = |event: &Value| service.clone().oneshot(signed_request(&app, event));
    let deliver_and_verify = || async {
        let response = send_event(&completed).await.unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        crate::proofs::process_pending(&app).await.unwrap();
    };
    let get = async |path: String| {
        let response = router(app.clone())
            .await
            .unwrap()
            .oneshot(Request::get(&path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        serde_json::from_slice::<Value>(&to_bytes(response.into_body(), 64 * 1024).await.unwrap())
            .unwrap()
    };
    let list = "/api/v1/problems";
    let detail_path = format!("{list}/{PROBLEM_ID}");
    let history_path = format!("{detail_path}/proofs");
    let history = || get(history_path.clone());
    let check_verdict = async |expected: &str| {
        let all = get(format!("{list}?status=all")).await;
        assert_eq!(all["problems"].as_array().unwrap().len(), 1);
        assert_eq!(all["problems"][0]["problemId"], PROBLEM_ID);
        assert_eq!(all["problems"][0]["status"], expected);
        for filter in ["unproved", "proved", "disproved"] {
            let filtered = get(format!("{list}?status={filter}")).await;
            assert_eq!(
                filtered["problems"],
                if expected == filter {
                    all["problems"].clone()
                } else {
                    json!([])
                }
            );
        }
        assert_eq!(get(detail_path.clone()).await["status"], expected);
        assert_eq!(history().await["status"], expected);
    };
    check_verdict("unproved").await;
    let inbox = app.store.proof_attempts().await.unwrap();
    let key = doc! {"_id": attempt(&binding).key()};
    let assert_uncredited = async |reason: &str| {
        let terminal = inbox.find_one(key.clone()).await.unwrap().unwrap();
        assert_eq!(terminal.get_str("receiptStatus").unwrap(), "unverified");
        assert_eq!(terminal.get_str("receiptReason").unwrap(), reason);
        assert!(!terminal.contains_key("receiptDueAt"));
        assert!(!terminal.contains_key("verifiedReceipt"));
        assert_eq!(crate::proofs::process_pending(&app).await.unwrap(), 0);
        let public = history().await;
        assert_eq!(public["status"], "unproved");
        assert_eq!(public["proofs"], json!([]));
    };
    let progress = progress_event(1);
    let mut unrelated = progress.clone();
    unrelated["workflow_run"]["path"] = json!(".github/workflows/build.yml");
    assert_eq!(
        send_event(&unrelated).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert!(inbox.find_one(key.clone()).await.unwrap().is_none());
    assert_eq!(
        send_event(&progress).await.unwrap().status(),
        StatusCode::ACCEPTED
    );
    assert_eq!(take_capture_requests(), [1, 1, 1]);
    assert_eq!(
        send_event(&progress).await.unwrap().status(),
        StatusCode::ACCEPTED
    );
    assert_eq!(take_capture_requests(), [0, 0, 0]);

    let mut wrong_workflow = progress.clone();
    wrong_workflow["workflow_run"]["workflow_id"] = json!(WORKFLOW + 1);
    assert_eq!(
        send_event(&wrong_workflow).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(take_capture_requests(), [1, 1, 0]);
    assert_eq!(
        send_event(&progress_event(2)).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(take_capture_requests(), [1, 1, 0]);

    inbox
        .update_one(key.clone(), doc! {"$set": {"baselineSha": LATER_HEAD}})
        .await
        .unwrap();
    assert_eq!(
        send_event(&progress).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(take_capture_requests(), [1, 1, 1]);
    inbox
        .update_one(key.clone(), doc! {"$set": {"baselineSha": BASE}})
        .await
        .unwrap();

    // Two deliveries can both miss before the first confirmation is committed.
    // Removing only the confirmation also exercises pre-upgrade snapshots.
    inbox
        .update_one(
            key.clone(),
            doc! {"$unset": {"workflowSourceConfirmation": ""}},
        )
        .await
        .unwrap();
    delay_current.store(true, Ordering::Release);
    let concurrent = async {
        tokio::time::timeout(Duration::from_secs(5), current_requested.notified())
            .await
            .unwrap();
        let result = send_event(&progress).await.unwrap().status();
        release_current.notify_one();
        result
    };
    let (first, second) = tokio::join!(send_event(&progress), concurrent);
    assert_eq!(first.unwrap().status(), StatusCode::ACCEPTED);
    assert_eq!(second, StatusCode::ACCEPTED);
    assert_eq!(take_capture_requests(), [2, 2, 2]);
    let saved = inbox.find_one(key.clone()).await.unwrap().unwrap();
    let source = saved.get_document("workflowSource").unwrap().clone();
    assert!(!saved.contains_key("receiptStatus"));
    assert_eq!(history().await["status"], "unproved");

    current_attempt.store(2, Ordering::Release);
    let mut failed = completed.clone();
    failed["workflow_run"]["run_attempt"] = json!(2);
    failed["workflow_run"]["conclusion"] = json!("failure");
    assert_eq!(
        send_event(&failed).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    let mut second_attempt = attempt(&binding);
    second_attempt.attempt = 2;
    assert_eq!(
        process(&app, &second_attempt, None).await.unwrap().reason,
        Some("run_not_successful")
    );
    assert_eq!(history().await["status"], "unproved");

    inbox
        .update_one(key.clone(), doc! {"$unset": {"workflowSource": ""}})
        .await
        .unwrap();
    assert_eq!(
        send_event(&progress).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    deliver_and_verify().await;
    assert_uncredited("workflow_source_unavailable").await;
    let mut conflicting = source.clone();
    conflicting
        .get_document_mut("workflowRun")
        .unwrap()
        .get_document_mut("file")
        .unwrap()
        .insert("repositoryFileUrl", "invalid");
    inbox
        .update_one(key.clone(), doc! {"$set": {"workflowSource": conflicting}})
        .await
        .unwrap();
    take_capture_requests();
    assert_eq!(
        send_event(&progress).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(take_capture_requests(), [1, 1, 0]);
    deliver_and_verify().await;
    assert_uncredited("workflow_source_mismatch").await;
    inbox
        .update_one(key.clone(), doc! {"$set": {"workflowSource": source}})
        .await
        .unwrap();
    deliver_and_verify().await;
    assert_uncredited("canonical_pull_request_mismatch").await;

    canonical_author_available.store(true, Ordering::Release);
    wrong_archive.store(true, Ordering::Release);
    deliver_and_verify().await;
    assert_uncredited("artifact_digest_mismatch").await;
    wrong_archive.store(false, Ordering::Release);

    if verdict == "disproved" {
        // Old deployments cached a verified negative receipt without a public record.
        inbox
            .update_one(key.clone(), doc! {"$set": {"receiptStatus": "disproved"}})
            .await
            .unwrap();
        assert_eq!(history().await["status"], "unproved");
    }
    // The HTTP response precedes provider I/O. A fresh application can finish
    // the accepted attempt from MongoDB even when the installation API is slow.
    delay_token.store(true, Ordering::Release);
    tokio::select! {
        response = send_event(&completed) => assert_eq!(response.unwrap().status(), StatusCode::ACCEPTED),
        _ = token_requested.notified() => panic!("webhook waited for GitHub before acknowledging"),
    }
    assert_eq!(history().await["status"], "unproved");
    let mut reopened = Application::new(
        json!({"name":"Lean4Human", "permissionNamespace":"lean4human", "layout":"focus", "theme":"nyx"}),
        &settings,
    )
    .await
    .unwrap();
    Arc::get_mut(&mut reopened)
        .unwrap()
        .problem_provisioner
        .set_test_origin(origin.parse().unwrap());
    let verify = crate::proofs::process_pending(&reopened);
    let unblock = async {
        tokio::time::timeout(Duration::from_secs(5), token_requested.notified())
            .await
            .expect("reopened application did not resume the receipt");
        assert_eq!(history().await["status"], "unproved");
        release_token.notify_one();
    };
    let (processed, ()) = tokio::join!(verify, unblock);
    assert_eq!(processed.unwrap(), 1);
    check_verdict(verdict).await;
    take_capture_requests();
    assert_eq!(
        send_event(&progress).await.unwrap().status(),
        StatusCode::ACCEPTED
    );
    assert_eq!(take_capture_requests(), [0, 0, 0]);
    let public = history().await;
    assert_eq!(public["status"], verdict);
    assert_eq!(public["proofs"][0]["verdict"], verdict);
    assert_eq!(public["proofs"][0]["proofSha"], HEAD);
    assert!(public["proofs"][0]["runUrl"]
        .as_str()
        .unwrap()
        .ends_with(&format!("/actions/runs/{RUN}/attempts/1")));
    assert_eq!(public["proofs"][0]["pullRequestNumber"], "4");
    assert_eq!(
        public["proofs"][0]["pullRequestCreatedAt"],
        "2026-11-27T04:05:06Z"
    );
    assert_eq!(public["proofs"][0]["author"]["githubId"], "234");
    assert_eq!(public["proofs"][0]["author"]["login"], "fixture-author");
    assert_eq!(public["proofs"].as_array().unwrap().len(), 1);
    assert_eq!(
        app.store
            .proof_records()
            .await
            .unwrap()
            .count_documents(doc! {})
            .await
            .unwrap(),
        1
    );
    deliver_and_verify().await;
    assert_eq!(history().await, public);

    let mut failed = completed.clone();
    failed["workflow_run"]["run_attempt"] = json!(2);
    failed["workflow_run"]["conclusion"] = json!("failure");
    assert_eq!(
        send_event(&failed).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    failed["workflow_run"]["conclusion"] = json!("success");
    assert_eq!(
        send_event(&failed).await.unwrap().status(),
        StatusCode::ACCEPTED
    );
    crate::proofs::process_pending(&app).await.unwrap();
    assert_eq!(history().await, public);

    let mut opposite = completed.clone();
    opposite["workflow_run"]["id"] = json!(LATER_RUN);
    for _ in 0..2 {
        assert_eq!(
            send_event(&opposite).await.unwrap().status(),
            StatusCode::ACCEPTED
        );
        crate::proofs::process_pending(&app).await.unwrap();
    }
    check_verdict(verdict).await;
    let settled = history().await;
    assert_eq!(settled["proofs"].as_array().unwrap().len(), 2);
    assert_eq!(settled["proofs"][1], public["proofs"][0]);
    let later = &settled["proofs"][0];
    assert_eq!(later["proofSha"], LATER_HEAD);
    assert_eq!(later["verdict"], opposite_verdict);
    assert_eq!(later["runId"], LATER_RUN.to_string());
    assert_eq!(later["runAttempt"], 1);
    let attempts = inbox
        .find_one(doc! {"runId": LATER_RUN.to_string(), "runAttempt": 1_i64})
        .await
        .unwrap()
        .unwrap();
    let verified = attempts.get_document("verifiedReceipt").unwrap();
    let citation = verified.get_document("citation").unwrap();
    assert_eq!(citation.get_str("verdict").unwrap(), opposite_verdict);
    assert_eq!(citation.get_str("proofSha").unwrap(), LATER_HEAD);
    assert_eq!(citation.get_str("runId").unwrap(), LATER_RUN.to_string());
    assert_eq!(citation.get_i64("runAttempt").unwrap(), 1);
    let empty = get(format!("{history_path}?after={HEAD}")).await;
    assert_eq!(
        empty,
        json!({"status":verdict,"proofs":[],"nextCursor":null})
    );

    // Recreate a pre-archive publication for the same commit from a later run.
    let mut duplicate = attempt(&binding);
    duplicate.run = LATER_RUN + 1;
    let mut duplicate_citation = citation.clone();
    duplicate_citation.insert("runId", duplicate.run.to_string());
    let duplicate_key = doc! {"_id": duplicate.key()};
    store_attempt(&app, &duplicate, WORKFLOW, false)
        .await
        .unwrap();
    let outcome = publish_receipt(&app, &duplicate, duplicate_citation)
        .await
        .unwrap();
    save_receipt_status(inbox, duplicate_key.clone(), outcome, false)
        .await
        .unwrap();
    assert_eq!(history().await, settled);

    stop.send(()).unwrap();
    server.await.unwrap();
    let replayed = process(&app, &duplicate, None).await.unwrap();
    assert_eq!(replayed.status, opposite_verdict);
    assert_eq!(replayed.reason, None);

    inbox
        .update_one(duplicate_key, doc! {"$unset": {"receiptPublished": ""}})
        .await
        .unwrap();
    let unverified = process(&app, &duplicate, None).await.unwrap();
    assert_eq!(unverified.status, "unverified");
    assert_eq!(
        unverified.reason,
        Some("installation_read_temporarily_unavailable")
    );

    app.store.db.drop().await.unwrap();
}

#[test]
fn paper_only_requires_the_exact_base_and_a_single_added_or_modified_manuscript() {
    let diff = |files: Value| json!({"base_commit":{"sha":BASE}, "merge_base_commit":{"sha":BASE}, "files":files});
    let note = json!({"filename":"paper/note.tex", "status":"added"});
    let lean = json!({"filename":"lean/proofs/proposition/Solution.lean", "status":"added"});
    let actual = diff(json!([note]));
    assert_eq!(paper_only_change(&actual, BASE), Ok(true));
    assert_eq!(
        paper_only_change(
            &diff(json!([{"filename":"paper/note.tex","status":"modified"}])),
            BASE
        ),
        Ok(true)
    );
    assert_eq!(
        paper_only_change(&diff(json!([lean, note])), BASE),
        Ok(false)
    );
    assert_eq!(paper_only_change(&diff(json!([lean])), BASE), Ok(false));
    for invalid in [
        Value::Null,
        json!([]),
        json!([{}]),
        json!([{"filename":"paper/note.tex","status":"removed"}]),
    ] {
        assert!(paper_only_change(&diff(invalid), BASE).is_err());
    }
    for field in ["base_commit", "merge_base_commit"] {
        let mut stale = actual.clone();
        stale[field]["sha"] = json!(HEAD);
        assert!(paper_only_change(&stale, BASE).is_err());
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn paper_only_rechecks_never_credit_another_proof_even_on_replay() {
    let app = receipt_app(&receipt_settings(), "http://127.0.0.1:1/").await;
    let problems = app.store.problems().await.unwrap();
    problems.insert_one(registration_document()).await.unwrap();
    let binding = registration();
    let candidate = attempt(&binding);
    let mut citation = doc! {
        "verdict":"proved", "proofSha":HEAD, "runId":RUN.to_string(), "runAttempt":1_i64,
        "pullRequestNumber":"4", "author":{"githubId":"234","login":"fixture-author"},
        "topicProof":{"baseSha":BASE},
        "receiptEvidence":{
            "workflowRevision":BASE,"checkerRevision":UPDATE_CHECKER,"workflowKind":TOPIC_SOURCE,
            "checkSuiteNodeId":"test","artifactId":"123","artifactDigest":format!("sha256:{DIGEST}"),
            "inputDigest":DIGEST,"kernelLogSha256":DIGEST,
        }
    };
    let records = app.store.proof_records().await.unwrap();
    assert!(
        publish_receipt(&app, &candidate, citation.clone())
            .await
            .unwrap()
            .merge_pending
    );
    let before = problems.find_one(doc! {}).await.unwrap().unwrap();
    assert_eq!(records.count_documents(doc! {}).await.unwrap(), 1);
    citation.insert("pullRequestNumber", "5");
    citation.insert("proofSha", LATER_HEAD);
    citation.insert("author", doc! {"githubId":"999","login":"writer"});
    citation.insert("topicProof", doc! {"baseSha":HEAD,"paperOnly":true});
    citation
        .get_document_mut("receiptEvidence")
        .unwrap()
        .insert(
            "checkerRevision",
            crate::provisioning::POLYMORPHIC_PAPER_CHECKER,
        );
    citation.insert("runId", LATER_RUN.to_string());
    let recheck = Attempt {
        run: LATER_RUN,
        ..candidate
    };
    for verdict in ["proved", "proved", "disproved"] {
        citation.insert("verdict", verdict);
        let result = publish_receipt(&app, &recheck, citation.clone())
            .await
            .unwrap();
        assert_eq!(result.status, verdict);
        assert!(result.merge_pending);
        assert_eq!(records.count_documents(doc! {}).await.unwrap(), 1);
        assert_eq!(
            records
                .count_documents(doc! {"author.githubId":"999"})
                .await
                .unwrap(),
            0
        );
    }
    let after = problems.find_one(doc! {}).await.unwrap().unwrap();
    assert_eq!(after.get("proofDecision"), before.get("proofDecision"));
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn stock_receipts_publish_only_the_current_candidate_and_retry_from_archive() {
    use axum::extract::Request as HttpRequest;

    const MERGE: &str = "3333333333333333333333333333333333333333";
    const REFRESHED_MERGE: &str = "cccccccccccccccccccccccccccccccccccccccc";
    const TREE: &str = "4444444444444444444444444444444444444444";
    const FIRST_MERGE: &str = "5555555555555555555555555555555555555555";
    const FIRST_HEAD: &str = "6666666666666666666666666666666666666666";
    const NEW_BASE: &str = "7777777777777777777777777777777777777777";
    let fixture = fork_fixture();
    let mut run = fixture["attempt"].clone();
    run["event"] = json!("pull_request_target");
    run["path"] = json!(PROOF_WORKFLOW);
    run["created_at"] = json!("2026-12-01T23:40:00Z");
    let mut source = fixture["source"].clone();
    let workflow = &mut source["data"]["node"]["workflowRun"];
    workflow["event"] = json!("pull_request_target");
    workflow["workflow"]["resourcePath"] =
        json!(format!("/{SLUG}/actions/workflows/paper-proof.yml"));
    workflow["file"]["repositoryFileUrl"] = json!(format!(
        "https://github.com/{SLUG}/blob/{HEAD}/{PROOF_WORKFLOW}"
    ));
    let mut job = fixture["jobs"]["jobs"][0].clone();
    job["name"] = json!("Paper contribution checks");
    job["steps"][0]["name"] = json!("Preserve actual inputs and receipts");
    job["steps"][0]["number"] = json!(19);
    job["steps"].as_array_mut().unwrap().push(json!({
        "number":17, "name":"Check the exact proof in the offline sandbox", "conclusion":"success"
    }));
    let mut other_job = job.clone();
    other_job["name"] = json!("Additional check");
    let mut canonical = fixture["fork"]["pull"].clone();
    canonical["head"]["sha"] = json!(HEAD);
    canonical["merge_commit_sha"] = json!(MERGE);
    canonical["state"] = json!("open");
    canonical["mergeable"] = json!(true);

    for scenario in [
        "retry",
        "stale_base",
        "stale_head",
        "advanced_head",
        "maintenance",
        "late_activity",
        "wrong_tree",
        "wrong_ancestor",
        "permission_repaired",
        "unmerged_prior_proof",
        "owner_update",
        "write_update",
        "write_revoked",
        "maintain_update",
        "admin_update",
        "triage_update",
        "no_permission_update",
        "unknown_permission",
        "permission_wrong_user",
        "permission_lookup_denied",
        "owner_failed_lean",
        "outsider_update",
        "unverified_first_merge",
        "association_pending",
        "association_conflict",
        "policy_upgrade",
        "site_review_upgrade",
        "policy_upgrade_with_unknown_field",
        "policy_upgrade_extra_change",
        "policy_upgrade_enable_updates",
        "proof_during_policy_upgrade",
        "first_proof_after_upgrade",
    ] {
        let permission = match scenario {
            "write_update"
            | "write_revoked"
            | "permission_wrong_user"
            | "permission_lookup_denied" => Some("write"),
            "maintain_update" => Some("maintain"),
            "admin_update" => Some("admin"),
            "triage_update" => Some("triage"),
            "no_permission_update" => Some("none"),
            "outsider_update" | "association_pending" | "association_conflict" => Some("read"),
            "unknown_permission" => Some("unexpected"),
            _ => None,
        };
        let should_close = matches!(
            scenario,
            "triage_update" | "no_permission_update" | "outsider_update" | "association_pending"
        );
        let unknown_permission = matches!(
            scenario,
            "unknown_permission" | "permission_wrong_user" | "permission_lookup_denied"
        );
        let base = match scenario {
            _ if permission.is_some() => NEW_BASE,
            "owner_update" | "owner_failed_lean" | "unverified_first_merge" => NEW_BASE,
            "policy_upgrade_enable_updates" | "proof_during_policy_upgrade" => FIRST_MERGE,
            "first_proof_after_upgrade" => NEW_BASE,
            _ => BASE,
        };
        let enable_updates = scenario == "policy_upgrade_enable_updates";
        let site_review = scenario == "site_review_upgrade";
        let both_upgrades_landed = scenario == "first_proof_after_upgrade";
        let first_upgrade_landed =
            enable_updates || both_upgrades_landed || scenario == "proof_during_policy_upgrade";
        let upgrade = enable_updates
            || site_review
            || matches!(
                scenario,
                "policy_upgrade"
                    | "policy_upgrade_with_unknown_field"
                    | "policy_upgrade_extra_change"
            );
        let contributor = if permission.is_some() || scenario == "unmerged_prior_proof" {
            999
        } else {
            234
        };
        let mut identity = original_identity();
        identity["base"] = json!(base);
        identity["contributor_id"] = json!(contributor);
        let checker = if site_review {
            VERIFIED_FORK_CHECKER
        } else if base != BASE {
            provisioning::UPDATE_CHECKER
        } else {
            CHECKER
        };
        identity["harness_revision"] = json!(checker);
        let bytes = if upgrade {
            upgrade_archive(&fixture, identity)
        } else {
            archive_with_identity(&fixture, "proved", b"original kernel result", identity)
        };
        let mut artifact = artifact_metadata(fixture["artifact"].clone(), &bytes);
        artifact["name"] = json!("paper-proof-4-1");
        let mut canonical = canonical.clone();
        canonical["base"]["sha"] = json!(base);
        canonical["user"]["id"] = json!(contributor);
        let mut run = run.clone();
        if upgrade || scenario == "admin_update" {
            canonical["head"]["repo"]["id"] = json!(REPOSITORY);
            run["head_repository"]["id"] = json!(REPOSITORY);
            artifact["workflow_run"]["head_repository_id"] = json!(REPOSITORY);
        }
        if scenario == "owner_failed_lean" {
            run["conclusion"] = json!("failure");
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let app = receipt_app(&receipt_settings(), &origin).await;
        let posts = Arc::new(AtomicUsize::new(0));
        let downloads = Arc::new(AtomicUsize::new(0));
        let stale = Arc::new(AtomicBool::new(false));
        let regenerated = Arc::new(AtomicBool::new(false));
        let closed = Arc::new(AtomicUsize::new(0));
        let arrival = Arc::new(AtomicBool::new(false));
        let provider_requests = Arc::new(AtomicUsize::new(0));
        let provider = Router::new().fallback({
            let arrival = arrival.clone();
            let worker = app.clone();
            let provider_requests = provider_requests.clone();
            let closed = closed.clone();
            let (posts, downloads, stale) = (posts.clone(), downloads.clone(), stale.clone());
            let regenerated = regenerated.clone();
            let (run, source, job, other_job, artifact, bytes, canonical, registry) = (
                run.clone(), source.clone(), job.clone(), other_job.clone(), artifact.clone(),
                bytes.clone(), canonical.clone(), fixture["registry"].clone(),
            );
            let blob = format!("{origin}blob");
            move |request: HttpRequest| async move {
                provider_requests.fetch_add(1, Ordering::Relaxed);
                let path = request.uri().path().to_owned();
                let current_merge = if regenerated.load(Ordering::Relaxed) {
                    REFRESHED_MERGE
                } else {
                    MERGE
                };
                let query = request.uri().query().map(str::to_owned);
                let auth = request.headers().get("authorization").map(|value| value.to_str().unwrap().to_owned());
                if path == "/app/installations/20/access_tokens" {
                    let input: Value = serde_json::from_slice(&to_bytes(request.into_body(), 4096).await.unwrap()).unwrap();
                    assert_eq!(input["repository_ids"], json!([REPOSITORY]));
                    let token = if input["permissions"] == json!({"statuses": "write"}) {
                        "status-token"
                    } else if input["permissions"] == json!({"pull_requests":"write"}) {
                        "close-token"
                    } else {
                        assert_eq!(input["permissions"], json!({"actions":"read","checks":"read","contents":"read","pull_requests":"read"}));
                        "read-token"
                    };
                    return (StatusCode::CREATED, Json(json!({"token":token}))).into_response();
                }
                if path == "/blob" {
                    assert!(auth.is_none());
                    return bytes.into_response();
                }
                if path == format!("/repos/{SLUG}/statuses/{current_merge}") {
                    assert_eq!(request.method(), "POST");
                    assert_eq!(auth.as_deref(), Some("Bearer status-token"));
                    let input: Value = serde_json::from_slice(&to_bytes(request.into_body(), 4096).await.unwrap()).unwrap();
                    assert_eq!(input["state"], "success");
                    assert_eq!(input["context"], provisioning::PROOF_GATE_CONTEXT);
                    assert_eq!(input["target_url"], format!("https://github.com/{SLUG}/actions/runs/{RUN}/attempts/1"));
                    let prior = posts.fetch_add(1, Ordering::Relaxed);
                    if prior == 0 && scenario == "permission_repaired" { return StatusCode::FORBIDDEN.into_response(); }
                    return if prior == 0 { StatusCode::BAD_GATEWAY } else { StatusCode::CREATED }.into_response();
                }
                if request.method() == "PATCH" && path == format!("/repos/{SLUG}/pulls/4") {
                    assert_eq!(auth.as_deref(), Some("Bearer close-token"));
                    assert!(should_close || scenario == "write_revoked");
                    let input: Value = serde_json::from_slice(&to_bytes(request.into_body(),4096).await.unwrap()).unwrap();
                    assert_eq!(input,json!({"state":"closed"}));
                    closed.fetch_add(1, Ordering::Relaxed);
                    return Json(json!({"number":4, "state":"closed","base":{"repo":{"id":REPOSITORY}}})).into_response();
                }
                assert_eq!(auth.as_deref(), Some("Bearer read-token"));
                if path == "/graphql" {
                    assert_eq!(request.method(), "POST");
                    return Json(source).into_response();
                }
                assert_eq!(request.method(), "GET");
                let prefix = format!("/repos/{SLUG}");
                let relative = path.strip_prefix(&prefix)
                    .or_else(|| path.strip_prefix(&format!("/repositories/{REPOSITORY}")))
                    .unwrap();
                let json = match relative {
                    "" => json!({"id":REPOSITORY,"full_name":SLUG,"default_branch":"main","private":false}),
                    "/branches/main" => json!({"name":"main","protected":true,
                        "commit":{"sha":if stale.load(Ordering::Relaxed) && scenario == "stale_base" { FIRST_MERGE } else { base }}}),
                    "/activity" => {
                        assert_eq!(query.as_deref(), Some("ref=refs%2Fheads%2Fmain&direction=desc&per_page=100"));
                        json!([{"ref":MAIN_REF,"before":if base == NEW_BASE { FIRST_MERGE } else { TREE },"after":base,"timestamp":
                            if scenario == "late_activity" { "2026-12-01T23:41:00Z" } else { "2026-12-01T23:39:00Z" }}])
                    }
                    "/collaborators/renamed-author/permission" => {
                        if scenario == "permission_lookup_denied" { return StatusCode::FORBIDDEN.into_response(); }
                        let id = if scenario == "permission_wrong_user" { 567 } else { contributor };
                        let current_permission = if scenario == "write_revoked" && stale.load(Ordering::Relaxed) {
                            "read"
                        } else {
                            permission.expect("only non-owner updates read permission")
                        };
                        json!({"user":{"id":id}, "permission":current_permission})
                    }
                    "/pulls" => json!([{"number":4}]),
                    "/pulls/4" => {
                        let mut pull = canonical;
                        if closed.load(Ordering::Relaxed) > 0 { pull["state"] = json!("closed"); }
                        pull["merge_commit_sha"] = json!(current_merge);
                        if stale.load(Ordering::Relaxed)
                            && matches!(scenario, "stale_head" | "advanced_head")
                        {
                            pull["head"]["sha"] = json!(LATER_HEAD);
                        }
                        pull
                    }
                    path if path == format!("/git/commits/{current_merge}") => json!({"sha":current_merge,
                        "tree":{"sha":if scenario == "wrong_tree" { LATER_HEAD } else { TREE }},
                        "parents":[{"sha":base},{"sha":HEAD}]}),
                    path if path == format!("/git/commits/{HEAD}") => json!({"sha":HEAD,"tree":{"sha":TREE}}),
                    path if upgrade && path == format!("/git/trees/{HEAD}") => {
                        assert_eq!(query.as_deref(), Some("recursive=1"));
                        let entries = [TARGET_REGISTRY, PROOF_WORKFLOW, PUBLISH_WORKFLOW]
                            .map(|path| json!({"path":path,"mode":"100644","type":"blob"}));
                        json!({"truncated":false,"tree":entries})
                    }
                    path if upgrade && path == format!("/compare/{base}...{HEAD}") => {
                        let mut files = vec![json!({"filename":TARGET_REGISTRY,"status":"modified"})];
                        if !enable_updates {
                            files.extend([PROOF_WORKFLOW, PUBLISH_WORKFLOW]
                                .map(|path| json!({"filename":path,"status":"modified"})));
                        }
                        if scenario == "policy_upgrade_extra_change" {
                            files.push(json!({"filename":"lean/environment/lean-toolchain","status":"modified"}));
                        }
                        json!({"base_commit":{"sha":base},"merge_base_commit":{"sha":base},"files":files})
                    }
                    path if path == format!("/compare/{base}...{HEAD}") =>
                        json!({"base_commit":{"sha":base},"merge_base_commit":{"sha":if scenario == "wrong_ancestor" { LATER_HEAD } else { base }}}),
                    path if base == NEW_BASE && path == format!("/compare/{BASE}...{NEW_BASE}") => {
                        assert_eq!(query.as_deref(), Some("per_page=100&page=1"));
                        json!({
                            "base_commit":{"sha":BASE},
                            "merge_base_commit":{"sha":BASE},
                            "total_commits":4,
                            "commits":[
                                {"sha":FIRST_HEAD,"parents":[{"sha":BASE}]},
                                {"sha":FIRST_MERGE,"parents":[{"sha":BASE},{"sha":FIRST_HEAD}]},
                                {"sha":LATER_HEAD,"parents":[{"sha":FIRST_MERGE}]},
                                {"sha":NEW_BASE,"parents":[{"sha":FIRST_MERGE},{"sha":LATER_HEAD}]}
                            ]
                        })
                    }
                    path if first_upgrade_landed && path == format!("/compare/{BASE}...{FIRST_MERGE}") => {
                        assert_eq!(query.as_deref(), Some("per_page=100&page=1"));
                        json!({
                            "base_commit":{"sha":BASE},
                            "merge_base_commit":{"sha":BASE},
                            "total_commits":2,
                            "commits":[
                                {"sha":FIRST_HEAD,"parents":[{"sha":BASE}]},
                                {"sha":FIRST_MERGE,"parents":[{"sha":BASE},{"sha":FIRST_HEAD}]}
                            ]
                        })
                    }
                    "/pulls/3" if scenario.starts_with("association_") => {
                        if arrival.swap(false, Ordering::Relaxed) {
                            pull_work::enqueue(&worker, &registration(), Some(4)).await.unwrap();
                        }
                        json!({
                            "number":3, "state":"closed", "merged":true,
                            "base":{"ref":"main","repo":{"id":REPOSITORY},"sha":BASE},
                            "head":{"sha":if scenario == "association_conflict" { LATER_HEAD } else { FIRST_HEAD }},
                            "user":{"id":234}, "merged_at":"2026-12-01T23:33:00Z",
                            "merge_commit_sha":FIRST_MERGE
                        })
                    }
                    path if scenario.starts_with("association_") && path == format!("/commits/{FIRST_MERGE}/pulls") => json!([]),
                    path if base != BASE && path == format!("/commits/{FIRST_MERGE}/pulls") => {
                        assert_eq!(query.as_deref(), Some("per_page=100"));
                        json!([
                            {
                                "id":5596777802_u64,"number":3,"state":"closed",
                                "base":{"ref":"main","repo":{"id":REPOSITORY},"sha":BASE},
                                "head":{"ref":"first-proof","repo":{"id":1480000234},"sha":FIRST_HEAD},
                                "user":{"id":if first_upgrade_landed { 999 } else { 234 },"login":"first-proof-author"},
                                "merged_at":"2026-12-01T23:33:00Z","merge_commit_sha":FIRST_MERGE
                            },
                            {
                                "id":5596777801_u64,"number":2,"state":"closed",
                                "base":{"ref":"main","repo":{"id":REPOSITORY},"sha":BASE},
                                "head":{"ref":"competing-proof","repo":{"id":1480000235},"sha":LATER_HEAD},
                                "user":{"id":999,"login":"other-author"},
                                "merged_at":null,"merge_commit_sha":FIRST_MERGE
                            }
                        ])
                    }
                    path if both_upgrades_landed && path == format!("/commits/{NEW_BASE}/pulls") => {
                        assert_eq!(query.as_deref(), Some("per_page=100"));
                        json!([{
                            "id":5596777804_u64,"number":5,"state":"closed",
                            "base":{"ref":"main","repo":{"id":REPOSITORY},"sha":FIRST_MERGE},
                            "head":{"ref":"enable-updates","repo":{"id":REPOSITORY},"sha":LATER_HEAD},
                            "user":{"id":999,"login":"upgrade-author"},
                            "merged_at":"2026-12-01T23:36:00Z","merge_commit_sha":NEW_BASE
                        }])
                    }
                    path if path == format!("/contents/{PROOF_WORKFLOW}") => {
                        let revision = query.as_deref().and_then(|value| value.strip_prefix("ref="));
                        assert!(revision == Some(base) || upgrade && revision == Some(HEAD));
                        if site_review {
                            let version = if revision == Some(HEAD) { SITE_REVIEW_CHECKER } else { checker };
                            return include_str!("fixtures/mathesis/review-paper-proof.yml").replace(SITE_REVIEW_CHECKER, version).into_response();
                        }
                        return include_str!("fixtures/mathesis/paper-proof.yml")
                            .replace(CHECKER, if upgrade && revision == Some(HEAD) { UPDATE_CHECKER } else { checker })
                            .into_response();
                    }
                    path if upgrade && path == format!("/contents/{PUBLISH_WORKFLOW}") => {
                        assert_eq!(query, Some(format!("ref={HEAD}")));
                        if site_review {
                            return include_str!("fixtures/mathesis/review-paper-publish.yml").into_response();
                        }
                        return include_str!("fixtures/mathesis/paper-publish.yml")
                            .replace(CHECKER, UPDATE_CHECKER)
                            .into_response();
                    }
                    "/contents/lean/targets.json" => {
                        if site_review {
                            assert!(query == Some(format!("ref={BASE}")) || query == Some(format!("ref={HEAD}")));
                            let mut registry = registry;
                            registry["allow_solution_updates"] = json!(true);
                            registry["harness_revision"] = json!(if query == Some(format!("ref={HEAD}")) { SITE_REVIEW_CHECKER } else { checker });
                            registry
                        } else if upgrade && query == Some(format!("ref={HEAD}")) {
                            let mut candidate = registry;
                            candidate["harness_revision"] = json!(UPDATE_CHECKER);
                            if enable_updates || scenario == "policy_upgrade_with_unknown_field" {
                                candidate["allow_solution_updates"] = json!(true);
                            }
                            candidate
                        } else if enable_updates && query == Some(format!("ref={FIRST_MERGE}")) {
                            let mut original = registry;
                            original["harness_revision"] = json!(UPDATE_CHECKER);
                            original
                        } else {
                            assert_eq!(query, Some(format!("ref={BASE}")));
                            registry
                        }
                    }
                    path if path == format!("/actions/runs/{RUN}/attempts/1") => run,
                    path if path == format!("/actions/runs/{RUN}/attempts/1/jobs") => {
                        let mut contribution = job;
                        if scenario == "maintenance" || upgrade {
                            contribution["steps"][1]["conclusion"] = json!("skipped");
                        }
                        if upgrade {
                            contribution["steps"].as_array_mut().unwrap().push(json!({
                                "number":18, "name":"Extract target statements for maintenance validation",
                                "conclusion":"success"
                            }));
                        }
                        json!({"total_count":2,"jobs":[other_job,contribution]})
                    }
                    path if path == format!("/actions/runs/{RUN}/artifacts") => {
                        if scenario == "maintenance" { json!({"total_count":0,"artifacts":[]}) }
                        else { json!({"total_count":1,"artifacts":[artifact]}) }
                    }
                    path if path == format!("/actions/artifacts/{ARTIFACT}/zip") => {
                        downloads.fetch_add(1, Ordering::Relaxed);
                        return (StatusCode::FOUND, [("location", blob)]).into_response();
                    }
                    _ => panic!("Unexpected GitHub mock endpoint {relative}"),
                };
                Json(json).into_response()
            }
        });
        let (stop, shutdown) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, provider)
                .with_graceful_shutdown(async { shutdown.await.unwrap() })
                .await
                .unwrap();
        });
        app.store
            .db
            .collection("proofProblems")
            .insert_one(if scenario == "retry" {
                awaiting_registration()
            } else {
                registration_document()
            })
            .await
            .unwrap();
        let key = doc! {"_id": attempt(&registration()).key()};
        let inbox = app.store.proof_attempts().await.unwrap();
        if base != BASE || scenario == "unmerged_prior_proof" {
            let binding = registration();
            let prior = Attempt {
                run: LATER_RUN,
                ..attempt(&binding)
            };
            let mut archived = prior.inbox_binding();
            let mut first_identity = original_identity();
            first_identity["pull_request"] = json!(3);
            first_identity["head"] = json!(FIRST_HEAD);
            let first_author = if first_upgrade_landed { "999" } else { "234" };
            let original = if first_upgrade_landed {
                first_identity["contributor_id"] = json!(999);
                upgrade_archive(&fixture, first_identity)
            } else {
                archive_with_identity(
                    &fixture,
                    "proved",
                    b"original kernel result",
                    first_identity,
                )
            };
            archived.extend(doc! {
                "_id": prior.key(),
                "mergeStatus": "success",
                "verifiedReceipt": {
                    "citation": {
                        "verdict": if first_upgrade_landed { POLICY_UPGRADE } else { "proved" },
                        "proofSha": if scenario == "unverified_first_merge" { LATER_HEAD } else { FIRST_HEAD },
                        "pullRequestNumber": "3",
                        "author": {"githubId": first_author, "login": "first-proof-author"},
                        "receiptEvidence": {
                            "artifactDigest": format!("sha256:{}", hash(&original)),
                            "workflowKind": TOPIC_SOURCE,
                            "workflowRevision": BASE,
                            "checkerRevision": CHECKER,
                        },
                        "topicProof": {
                            "pullId": "5596777802",
                            "headRepository": "1480000234",
                            "headBranch": "first-proof",
                            "authorId": first_author,
                        }
                    },
                    "archive": Binary {
                        subtype: mongodb::bson::spec::BinarySubtype::Generic,
                        bytes: original,
                    }
                }
            });
            if both_upgrades_landed {
                let mut second = archived.clone();
                let second_attempt = Attempt {
                    run: LATER_RUN + 1,
                    ..prior
                };
                second.insert("_id", second_attempt.key());
                second.insert("runId", second_attempt.run.to_string());
                let data = second.get_document_mut("verifiedReceipt").unwrap();
                let citation = data.get_document_mut("citation").unwrap();
                citation.insert("proofSha", LATER_HEAD);
                citation.insert("pullRequestNumber", "5");
                let evidence = citation.get_document_mut("receiptEvidence").unwrap();
                evidence.insert("workflowRevision", FIRST_MERGE);
                evidence.insert("checkerRevision", UPDATE_CHECKER);
                let mut identity = original_identity();
                identity["base"] = json!(FIRST_MERGE);
                identity["head"] = json!(LATER_HEAD);
                identity["pull_request"] = json!(5);
                identity["contributor_id"] = json!(999);
                identity["harness_revision"] = json!(UPDATE_CHECKER);
                let bytes = upgrade_archive(&fixture, identity);
                evidence.insert("artifactDigest", format!("sha256:{}", hash(&bytes)));
                data.insert(
                    "archive",
                    Binary {
                        subtype: mongodb::bson::spec::BinarySubtype::Generic,
                        bytes,
                    },
                );
                inbox.insert_one(second).await.unwrap();
            }
            inbox.insert_one(archived).await.unwrap();
        }
        if scenario == "advanced_head" {
            stale.store(true, Ordering::Relaxed);
        }
        let mut event = completed_event(1);
        event["workflow_run"]["path"] = json!(PROOF_WORKFLOW);
        event["workflow_run"]["event"] = json!("pull_request_target");
        if scenario == "owner_failed_lean" {
            let mut failed = event.clone();
            failed["workflow_run"]["conclusion"] = json!("failure");
            let response = router(app.clone())
                .await
                .unwrap()
                .oneshot(signed_request(&app, &failed))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
            assert!(inbox.find_one(key.clone()).await.unwrap().is_none());
        }
        let deliver = || async {
            router(app.clone())
                .await
                .unwrap()
                .oneshot(signed_request(&app, &event))
                .await
                .unwrap()
                .status()
        };
        assert_eq!(deliver().await, StatusCode::ACCEPTED);
        if scenario == "retry" {
            assert_eq!(process_pending(&app).await.unwrap(), 0);
            assert!(inbox.find_one(key.clone()).await.unwrap().is_none());
            app.store
                .problems()
                .await
                .unwrap()
                .update_one(
                    doc! {},
                    doc! {"$set":{
                        "stage":"ready", "target":registration_document().get("target").unwrap(),
                    }},
                )
                .await
                .unwrap();
        }
        assert_eq!(process_pending(&app).await.unwrap(), 1, "{scenario}");
        if scenario == "retry" {
            let saved = app
                .store
                .problems()
                .await
                .unwrap()
                .find_one(doc! {})
                .await
                .unwrap()
                .unwrap();
            assert!(saved.get_array("pendingProofRuns").unwrap().is_empty());
            assert_eq!(inbox.count_documents(key.clone()).await.unwrap(), 1);
        }
        let initial = inbox.find_one(key.clone()).await.unwrap().unwrap();
        // Reuse the exact checked provider history and permissions. An
        // archived recheck cannot become a first solution or bypass access.
        if matches!(
            scenario,
            "retry"
                | "owner_update"
                | "write_update"
                | "outsider_update"
                | "unverified_first_merge"
        ) {
            let binding = registration();
            let attempt = attempt(&binding);
            let mut citation = initial
                .get_document("verifiedReceipt")
                .unwrap()
                .get_document("citation")
                .unwrap()
                .clone();
            citation
                .get_document_mut("topicProof")
                .unwrap()
                .insert("paperOnly", true);
            let evidence = attempt.merge_evidence(&citation).unwrap();
            let access = app
                .problem_provisioner
                .proof_access("20", REPOSITORY)
                .await
                .unwrap();
            let current = attempt.fetch_pull(&access, 4).await.unwrap();
            assert_eq!(
                attempt
                    .check_proof_author(&app, &access, &evidence, false, &current)
                    .await,
                match scenario {
                    "retry" => Err("accepted_solution_required"),
                    "outsider_update" => Err("proof_author_or_write_access_required"),
                    "unverified_first_merge" => Err(OWNER_UNVERIFIED),
                    _ => Ok(()),
                },
                "{scenario}"
            );
        }
        if scenario == "owner_update" {
            let citation = initial
                .get_document("verifiedReceipt")
                .unwrap()
                .get_document("citation")
                .unwrap();
            let topic = citation.get_document("topicProof").unwrap();
            assert_eq!(topic.get_str("baseSha").unwrap(), NEW_BASE);
            assert_eq!(topic.get_str("authorId").unwrap(), "234");
            assert_eq!(
                citation
                    .get_document("receiptEvidence")
                    .unwrap()
                    .get_str("checkerRevision")
                    .unwrap(),
                provisioning::UPDATE_CHECKER
            );
        }
        match scenario {
            "maintenance" | "owner_failed_lean" | "late_activity" => {
                let reason = match scenario {
                    "maintenance" => "stock_proof_step_not_successful",
                    "owner_failed_lean" => "run_not_successful",
                    _ => "main_activity_mismatch",
                };
                assert_eq!(
                    initial.get_str("receiptReason").unwrap(),
                    reason,
                    "{scenario}"
                );
                assert_eq!(posts.load(Ordering::Relaxed), 0);
                assert!(!initial.contains_key("verifiedReceipt"));
            }
            _ if should_close
                || unknown_permission
                || matches!(
                    scenario,
                    "unverified_first_merge"
                        | "proof_during_policy_upgrade"
                        | "association_conflict"
                ) =>
            {
                assert_eq!(
                    initial.get_str("mergeStatus").unwrap(),
                    if should_close {
                        "proof_author_or_write_access_required"
                    } else if unknown_permission {
                        "repository_permission_unverified"
                    } else if scenario == "proof_during_policy_upgrade" {
                        "topic_policy_upgrade_pending"
                    } else {
                        "repository_owner_unverified"
                    }
                );
                assert_eq!(initial.get_str("receiptStatus").unwrap(), "proved");
                assert!(initial.contains_key("verifiedReceipt"));
                assert_eq!(posts.load(Ordering::Relaxed), 0);
                let history =
                    receipt_json(&app, &format!("/api/v1/problems/{PROBLEM_ID}/proofs")).await;
                assert_eq!(history["status"], "proved");
                assert_eq!(history["proofs"].as_array().unwrap().len(), 1);
                assert_eq!(
                    history["proofs"][0]["author"]["githubId"],
                    contributor.to_string()
                );
                assert_eq!(history["proofs"][0]["pullRequestNumber"], "4");
                assert_eq!(
                    history["proofs"][0]["pullRequestCreatedAt"],
                    "2026-11-27T04:05:06Z"
                );
            }
            "policy_upgrade_extra_change" | "policy_upgrade_with_unknown_field" => {
                assert_eq!(initial.get_str("receiptReason").unwrap(), INVALID_UPGRADE);
                assert!(!initial.contains_key("verifiedReceipt"));
                assert_eq!(posts.load(Ordering::Relaxed), 0);
            }
            "wrong_tree" | "wrong_ancestor" => {
                assert!(initial.contains_key("verifiedReceipt"));
                assert_eq!(
                    initial.get_str("mergeStatus").unwrap(),
                    if scenario == "wrong_ancestor" {
                        "merge_head_behind_base"
                    } else {
                        "merge_candidate_mismatch"
                    }
                );
                assert_eq!(posts.load(Ordering::Relaxed), 0);
            }
            "permission_repaired" => {
                assert_eq!(
                    initial.get_str("mergeStatus").unwrap(),
                    "merge_status_unavailable"
                );
                let binding = registration();
                let original = attempt(&binding);
                queue_archived_merge_replay(&app, &original).await.unwrap();
                queue_archived_merge_replay(&app, &original).await.unwrap();
                assert_eq!(process_pending(&app).await.unwrap(), 1);
                let repaired = inbox.find_one(key.clone()).await.unwrap().unwrap();
                assert_eq!(repaired.get_str("mergeStatus").unwrap(), "success");
                assert_eq!(posts.load(Ordering::Relaxed), 2);
                assert_eq!(downloads.load(Ordering::Relaxed), 1);
            }
            "advanced_head" => {
                assert!(initial.contains_key("verifiedReceipt"));
                assert_eq!(
                    initial.get_str("mergeStatus").unwrap(),
                    "merge_candidate_stale"
                );
                assert_eq!(initial.get_str("receiptStatus").unwrap(), "proved");
                assert_eq!(posts.load(Ordering::Relaxed), 0);
                let history =
                    receipt_json(&app, &format!("/api/v1/problems/{PROBLEM_ID}/proofs")).await;
                assert_eq!(history["status"], "proved");
                assert_eq!(history["proofs"].as_array().unwrap().len(), 1);
            }
            _ => {
                if site_review {
                    let evidence = initial
                        .get_document("verifiedReceipt")
                        .unwrap()
                        .get_document("citation")
                        .unwrap()
                        .get_document("receiptEvidence")
                        .unwrap();
                    assert_eq!(
                        evidence.get_str("checkerRevision").unwrap(),
                        VERIFIED_FORK_CHECKER
                    );
                    assert_eq!(
                        evidence.get_str("nextCheckerRevision").unwrap(),
                        SITE_REVIEW_CHECKER
                    );
                }
                let receipt_status = if upgrade { POLICY_UPGRADE } else { "proved" };
                assert!(initial.contains_key("verifiedReceipt"), "{scenario}");
                assert_eq!(
                    initial.get_str("receiptStatus").ok(),
                    Some(receipt_status),
                    "{scenario}"
                );
                assert!(!initial.contains_key("mergeStatus"), "{scenario}");
                assert_eq!(posts.load(Ordering::Relaxed), 1, "{scenario}");
                stale.store(true, Ordering::Relaxed);
                inbox
                    .update_one(key.clone(), doc! {"$set":{"receiptDueAt":DateTime::now()}})
                    .await
                    .unwrap();
                assert_eq!(process_pending(&app).await.unwrap(), 1);
                let saved = inbox.find_one(key.clone()).await.unwrap().unwrap();
                let (expected, writes) = match scenario {
                    "stale_base" => ("topic_main_mismatch", 1),
                    "stale_head" => ("merge_candidate_stale", 1),
                    "write_revoked" => ("proof_author_or_write_access_required", 1),
                    _ => ("success", 2),
                };
                assert_eq!(saved.get_str("mergeStatus").unwrap(), expected);
                if expected == "success" {
                    assert_eq!(saved.get_str("mergeCommitSha").unwrap(), MERGE);
                }
                assert_eq!(saved.get_str("receiptStatus").unwrap(), receipt_status);
                assert_eq!(posts.load(Ordering::Relaxed), writes);
                assert_eq!(downloads.load(Ordering::Relaxed), 1);
                assert_eq!(deliver().await, StatusCode::ACCEPTED);
                assert_eq!(process_pending(&app).await.unwrap(), 0);
                if scenario == "retry" {
                    let binding = registration();
                    let original = attempt(&binding);
                    queue_archived_merge_replay(&app, &original).await.unwrap();
                    assert_eq!(process_pending(&app).await.unwrap(), 1);
                    assert_eq!(posts.load(Ordering::Relaxed), 2);
                    regenerated.store(true, Ordering::Relaxed);
                    queue_archived_merge_replay(&app, &original).await.unwrap();
                    assert_eq!(process_pending(&app).await.unwrap(), 1);
                    let refreshed = inbox.find_one(key.clone()).await.unwrap().unwrap();
                    assert_eq!(
                        refreshed.get_str("mergeCommitSha").unwrap(),
                        REFRESHED_MERGE
                    );
                    assert_eq!(posts.load(Ordering::Relaxed), 3);
                    assert_eq!(downloads.load(Ordering::Relaxed), 1);
                }
                let history =
                    receipt_json(&app, &format!("/api/v1/problems/{PROBLEM_ID}/proofs")).await;
                assert_eq!(
                    history["status"],
                    if upgrade { "unproved" } else { "proved" }
                );
                assert_eq!(
                    history["proofs"].as_array().unwrap().len(),
                    usize::from(!upgrade)
                );
            }
        }
        if permission.is_some() || matches!(scenario, "owner_update" | "unmerged_prior_proof") {
            for action in ["closed", "opened", "reopened"] {
                // For the sweep an outsider already has an open PR. For each
                // single-PR event GitHub has just opened or reopened it.
                closed.store(0, Ordering::Relaxed);
                let event = json!({"action": action, "number": 4, "installation":{"id":20},
                    "repository":{"id":REPOSITORY}, "pull_request":{"merged":action=="closed"}});
                let post = |event: Value| {
                    let mut request = signed_request(&app, &event);
                    request
                        .headers_mut()
                        .insert("x-github-event", "pull_request".parse().unwrap());
                    let app = app.clone();
                    async move {
                        router(app)
                            .await
                            .unwrap()
                            .oneshot(request)
                            .await
                            .unwrap()
                            .status()
                    }
                };
                let calls_before = provider_requests.load(Ordering::Relaxed);
                let mut text_only = event.clone();
                text_only["action"] = json!("edited");
                text_only["changes"] = json!({"body":{"from":"old body"}});
                assert_eq!(post(text_only).await, StatusCode::NO_CONTENT);
                let (first, second) = tokio::join!(post(event.clone()), post(event.clone()));
                assert_eq!(
                    (first, second),
                    (StatusCode::ACCEPTED, StatusCode::ACCEPTED)
                );
                let queue = app.store.pull_work().await.unwrap();
                assert_eq!(queue.count_documents(doc! {}).await.unwrap(), 1);
                assert_eq!(closed.load(Ordering::Relaxed), 0);
                assert_eq!(provider_requests.load(Ordering::Relaxed), calls_before);
                let pending = queue.find_one(doc! {}).await.unwrap().unwrap();
                let scope = if action == "closed" { "*" } else { "4" };
                assert_eq!(
                    pending.get_array("pending").unwrap(),
                    &[Bson::String(scope.to_owned())]
                );
                // A prior worker may have stopped after claiming this repo. An
                // expired lease must combine its work with new signed events.
                if action == "closed" {
                    let key = doc! {"_id":pending.get("_id")};
                    queue
                        .update_one(
                            key,
                            doc! {"$set":{"active":["4"],"claim":ObjectId::new(),
                            "dueAt":DateTime::from_millis(0)}},
                        )
                        .await
                        .unwrap();
                }
                if scenario == "association_pending" && action == "reopened" {
                    arrival.store(true, Ordering::Relaxed);
                    assert!(pull_work::process_one(&app).await.unwrap());
                    let newer = queue.find_one(doc! {}).await.unwrap().unwrap();
                    assert_eq!(
                        newer.get_array("pending").unwrap(),
                        &[Bson::String("4".into())]
                    );
                    assert!(pull_work::process_one(&app).await.unwrap());
                } else {
                    let (a, b) =
                        tokio::join!(pull_work::process_one(&app), pull_work::process_one(&app));
                    assert_ne!(a.unwrap(), b.unwrap());
                }
                if unknown_permission || scenario == "association_conflict" {
                    let retry = queue.find_one(doc! {}).await.unwrap().unwrap();
                    assert!(retry.get_datetime("dueAt").unwrap() > &DateTime::now());
                    // Trigger this same pending job at its retry deadline before
                    // exercising the next event in the independent scenario.
                    queue
                        .update_one(
                            doc! {"_id":retry.get("_id")},
                            doc! {"$set":{"dueAt":DateTime::from_millis(0)}},
                        )
                        .await
                        .unwrap();
                } else {
                    assert_eq!(queue.count_documents(doc! {}).await.unwrap(), 0);
                }
                assert_eq!(
                    closed.load(Ordering::Relaxed),
                    usize::from(should_close || scenario == "write_revoked"),
                    "{scenario} {action}"
                );
            }
        }
        if scenario == "owner_update" {
            // The candidate PR is still open. Only the original PR in protected main's
            // first-parent history can receive credit, including after archive migration.
            let records = app.store.db.collection::<Document>(store::PROOF_RECORDS);
            let first_id = ObjectId::new();
            let mut first = records
                .find_one(doc! {"proofSha": HEAD})
                .await
                .unwrap()
                .unwrap();
            first.extend(doc! {
                "_id": first_id, "proofSha": FIRST_HEAD, "pullRequestNumber": "3",
                "runId": LATER_RUN.to_string(), "runAttempt": 1_i64,
                "author": {"githubId": "234", "login": "first-proof-author"}
            });
            first
                .get_document_mut("receiptEvidence")
                .unwrap()
                .insert("workflowRevision", BASE);
            records.insert_one(first).await.unwrap();
            let problems = app.store.db.collection::<Document>("proofProblems");
            let target = doc! {"problemId": PROBLEM_ID};
            let expected = doc! {"proofId": first_id, "mergeSha": FIRST_MERGE};
            recover_accepted_solutions(&app).await.unwrap();
            let saved = problems.find_one(target.clone()).await.unwrap().unwrap();
            assert_eq!(saved.get_document("acceptedSolution").unwrap(), &expected);

            // A report cannot supply a replacement author. Only the protected history
            // and an independent matching receipt can replace the observed pointer.
            let wrong = doc! {"proofId": ObjectId::new(), "mergeSha": MERGE};
            let observed = problems
                .find_one_and_update(target.clone(), doc! {"$set":{"acceptedSolution": &wrong}})
                .return_document(ReturnDocument::After)
                .await
                .unwrap()
                .unwrap();
            let result = acceptance::reconcile_observed(&app, &observed)
                .await
                .unwrap();
            assert_eq!(result["githubId"], "234");
            assert_eq!(result["mergeSha"], FIRST_MERGE);
            assert_eq!(result["pullRequestNumber"], "3");
            let fixed = problems.find_one(target.clone()).await.unwrap().unwrap();
            assert_eq!(fixed.get_document("acceptedSolution").unwrap(), &expected);
            let public = problems
                .aggregate([
                    doc! {"$match": target.clone()},
                    crate::proofs::with_accepted_solution(),
                    doc! {"$unwind": "$acceptedSolutionReceipt"},
                    doc! {"$project": {"author": "$acceptedSolutionReceipt.author.githubId"}},
                ])
                .await
                .unwrap()
                .try_next()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(public.get_str("author").unwrap(), "234");
            // A request already in flight may only compare against the old pointer.
            assert_eq!(
                acceptance::reconcile_observed(&app, &observed)
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::CONFLICT
            );
            assert_eq!(
                acceptance::reconcile_observed(&app, &fixed).await.unwrap(),
                result
            );

            problems
                .update_one(target.clone(), doc! {"$unset":{"acceptedSolution":""}})
                .await
                .unwrap();
            inbox
                .delete_one(doc! {"runId": LATER_RUN.to_string()})
                .await
                .unwrap();
            records
                .update_one(doc! {"_id": first_id}, doc! {"$unset":{"problemId":""}})
                .await
                .unwrap();
            recover_accepted_solutions(&app).await.unwrap();
            let saved = problems.find_one(target).await.unwrap().unwrap();
            assert_eq!(saved.get_document("acceptedSolution").unwrap(), &expected);
        } else if scenario == "unmerged_prior_proof" {
            recover_accepted_solutions(&app).await.unwrap();
            let row = app
                .store
                .db
                .collection::<Document>("proofProblems")
                .find_one(doc! {"problemId": PROBLEM_ID})
                .await
                .unwrap()
                .unwrap();
            assert!(!row.contains_key("acceptedSolution"));
            // An unmerged PR provides no basis for replacing a disputed attribution.
            let prior = doc! {"proofId": ObjectId::new(), "mergeSha": FIRST_MERGE};
            let collection = app.store.db.collection::<Document>("proofProblems");
            let key = doc! {"problemId": PROBLEM_ID};
            let observed = collection
                .find_one_and_update(key.clone(), doc! {"$set": {"acceptedSolution": &prior}})
                .return_document(ReturnDocument::After)
                .await
                .unwrap()
                .unwrap();
            assert!(acceptance::reconcile_observed(&app, &observed)
                .await
                .is_err());
            let unchanged = collection.find_one(key).await.unwrap().unwrap();
            assert_eq!(unchanged.get_document("acceptedSolution").unwrap(), &prior);
        }
        stop.send(()).unwrap();
        server.await.unwrap();
        app.store.db.drop().await.unwrap();
    }
}

#[test]
fn book_template_updates_require_the_complete_official_delta_and_preserve_host_files() {
    use super::book_template::{self, MANAGED};

    let manifest = |files: Value| {
        serde_json::to_vec(&json!({
            "schema":"trureturing-books.template-manifest.v1",
            "template":"trureturing-books-template", "version":"1.38.13",
            "files":files
        }))
        .unwrap()
    };
    let original_config = b"[template]\nversion = \"1.38.12\"\n[managed]\npaths = []\n";
    let new_config = b"[template]\nversion = \"1.38.13\"\n[managed]\npaths = []\n";
    assert!(book_template::version_edit(original_config, new_config, "1.38.12", "1.38.13").is_ok());
    assert!(book_template::version_edit(
        original_config,
        b"[template]\nversion = \"1.38.13\"\n",
        "1.38.12",
        "1.38.13"
    )
    .is_err());
    let old_manifest = manifest(json!({".github/workflows/ci.yml":"old"}));
    let official = manifest(json!({".github/workflows/ci.yml":"new"}));
    assert!(book_template::manifest_delta(&old_manifest, &official, false).is_ok());
    let mixed = manifest(
        json!({".github/workflows/ci.yml":"new","lean/targets/proposition/Target.lean":"unexpected"}),
    );
    assert!(book_template::manifest_delta(&old_manifest, &mixed, false).is_err());

    let before = "a".repeat(40);
    let after = "b".repeat(40);
    let host = "c".repeat(40);
    let mut base = json!({"truncated": false, "tree": []});
    let leaf =
        |path: &str, oid: &str| json!({"path": path, "type": "blob", "mode": "100644", "sha": oid});
    for path in MANAGED {
        base["tree"]
            .as_array_mut()
            .unwrap()
            .push(leaf(path, &before));
    }
    let mut release = base.clone();
    for entry in release["tree"].as_array_mut().unwrap() {
        entry["sha"] = json!(after);
    }
    let mut topic = base.clone();
    topic["tree"]
        .as_array_mut()
        .unwrap()
        .push(leaf("lean/targets/proposition/Target.lean", &host));
    let mut candidate = release.clone();
    candidate["tree"]
        .as_array_mut()
        .unwrap()
        .push(leaf("lean/targets/proposition/Target.lean", &host));
    let verify = |original: &Value, proposed: &Value| {
        book_template::verify(
            policy::Checker::OriginalEvent,
            original,
            proposed,
            &base,
            &release,
            false,
        )
    };
    assert!(verify(&topic, &candidate).is_ok());
    assert!(verify(&topic, &topic).is_err());

    let mut corrupt = candidate.clone();
    corrupt["tree"][0]["sha"] = json!(host);
    assert!(verify(&topic, &corrupt).is_err());
    corrupt["tree"][0]["sha"] = json!(before);
    assert!(verify(&topic, &corrupt).is_err());

    let mut host_override = topic.clone();
    host_override["tree"][0]["sha"] = json!(host);
    assert!(verify(&host_override, &candidate).is_err());

    corrupt = candidate.clone();
    corrupt["tree"][MANAGED.len()]["sha"] = json!(after);
    assert!(verify(&topic, &corrupt).is_err());
    corrupt = candidate.clone();
    corrupt["tree"][0]["mode"] = json!("100755");
    assert!(verify(&topic, &corrupt).is_err());
    corrupt = candidate.clone();
    corrupt["tree"]
        .as_array_mut()
        .unwrap()
        .push(leaf("lean/proofs/proposition/Solution.lean", &host));
    assert!(verify(&topic, &corrupt).is_err());
    corrupt = candidate.clone();
    corrupt["tree"].as_array_mut().unwrap().pop();
    assert!(verify(&topic, &corrupt).is_err());
    corrupt = candidate.clone();
    corrupt["truncated"] = json!(true);
    assert!(verify(&topic, &corrupt).is_err());

    let evidence = doc! {"checkerRevision": ORIGINAL_EVENT_CHECKER, "nextCheckerRevision": ORIGINAL_EVENT_CHECKER, "bookTemplateRevision": &after};
    assert_eq!(
        next_policy_upgrade(None, &evidence),
        Ok(ORIGINAL_EVENT_CHECKER)
    );
    assert_eq!(
        next_policy_upgrade(Some(ORIGINAL_EVENT_CHECKER), &evidence),
        Ok(ORIGINAL_EVENT_CHECKER)
    );
    assert_eq!(
        next_policy_upgrade(Some(SITE_REVIEW_CHECKER), &evidence),
        Err(OWNER_UNVERIFIED)
    );
}

#[test]
fn installed_verifier_recovery_uses_the_release_for_the_actual_workflows() {
    use super::book_template;
    let old = "1".repeat(40);
    let current = "2".repeat(40);
    let wrong = "3".repeat(40);
    let tree = |verifier: &str, workflow: &str, target: &str| {
        json!({
            "truncated": false,
            "tree": [
                {"path":"lean/engineering/paper_workflows.py","type":"blob","mode":"100644","sha":verifier},
                {"path":PROOF_WORKFLOW,"type":"blob","mode":"100644","sha":workflow},
                {"path":PUBLISH_WORKFLOW,"type":"blob","mode":"100644","sha":workflow},
                {"path":"lean/targets/proposition/Target.lean","type":"blob","mode":"100644","sha":target}
            ]
        })
    };
    let release = tree(&current, &current, &old);
    for checker in [
        policy::Checker::OriginalEvent,
        policy::Checker::SixHourProof,
    ] {
        let verify = |base: &Value, head: &Value| {
            book_template::verify(checker, base, head, &release, &release, false)
        };
        let base = tree(&old, &current, &wrong);
        let corrected = tree(&current, &current, &wrong);
        assert!(verify(&base, &corrected).is_ok());
        assert!(verify(&base, &tree(&wrong, &current, &wrong)).is_err());
        assert!(verify(&base, &tree(&current, &current, &old)).is_err());
        assert!(verify(&tree(&old, &old, &old), &tree(&current, &old, &old)).is_err());
        assert!(verify(&tree(&old, &old, &wrong), &corrected).is_err());
        let mut mixed = corrected.clone();
        mixed["tree"].as_array_mut().unwrap().push(json!({
            "path":"lean/proofs/proposition/Solution.lean","type":"blob","mode":"100644","sha":current
        }));
        assert!(verify(&base, &mixed).is_err());
        assert!(verify(&base, &base).is_err());
    }
}

const RECOVERY_SLUG: &str =
    "lean4human/L4H-20261211-061833-6285-TwoMoveZeroSumScoresEqualAntagonisticPayoffDifferences";
const RECOVERY_REPO: u64 = 1492273152;
const RECOVERY_BASE: &str = "953ab7ac4c304fe4e72b87cd803cca2fc208d415";
const RECOVERY_AUTHOR: u64 = 1593871;
const RECOVERY_PUBLISHER: &str = "d832787af26e4f2ea4a262b93ab60abdcec4e8cf";
const RECOVERY_BYTES: &[u8] = include_bytes!("fixtures/mathesis/paper-proof-recovery.yml");
const RECOVERY_FILEMAP_BYTES: &[u8] = include_bytes!("fixtures/mathesis/filemap.project.json");
// Git objects from the registered 6285 upgrade, independently of the production allowlist.
const TEST_TREE: &str = "22621fa9233a6e80dfdb02633e6245e688d5a79b";
const TWO_FILE_TREE: &str = "daa23bd7247e56c06f3c69e0bd5e3fd27049a6a9";
const TEST_ADDITIONS: [(&str, &str); 2] = [
    (RECOVERY_FILEMAP, "f63790b189aff6603fe6f039f30674f065b6f4f6"),
    (
        RECOVERY_WORKFLOW,
        "0e3722d58b76f207a591c71560b18f37a191ba22",
    ),
];
const TEST_LAYER_UPDATES: [(&str, &str, &str); 8] = [
    (
        "docs/layer-mathesis/CHANGELOG.md",
        "9d4006f1a4dc79eb159baf52995f4e85a76b28a2",
        "9c34f25cb54ea22b9cb81069c0234f1c831ab612",
    ),
    (
        "docs/layer-mathesis/LAYOUT.md",
        "04ca8803624f4f948f8fc5b67ff8d6cb54e4bdec",
        "3003af67321aaf9986f2e30c5fc3aac14978564d",
    ),
    (
        "docs/layer-mathesis/native/Cargo.lock",
        "0f6d882c3f15965384509a83a35e978655ebd339",
        "335faaa7717d726401f3efbe036e32721c9f5e53",
    ),
    (
        "docs/layer-mathesis/native/Cargo.toml",
        "348131f050cc546d451f38859aa5bd3e5eb0d500",
        "23ee2608ca3946dea34e7c98ab62bf3628b3aa11",
    ),
    (
        "docs/layer-mathesis/native/src/layout.rs",
        "bd838754d80872b943c9e6aaf7af9ee94544b139",
        "bf632e1d73ec52d787b8bd05b91f0fe559897867",
    ),
    (
        "docs/layer-mathesis/native/tests/paper_policy.rs",
        "0ec51d3135cecb16bae0623b9b2760458217177b",
        "8d73bc14d94b911fd61e7471b4b159153017e2c5",
    ),
    (
        "template.d/mathesis.manifest.json",
        "2d148b4fcac16378459cbfc0a626b4f3afee2921",
        "9e28eff23041cb361cf023ef132c6e72e402148e",
    ),
    (
        "template.d/mathesis.toml",
        "0b942a3f23366d74dbf8040d697f8744a38de2af",
        "b3214fc1db989756da5cbefeab9907c33d77556e",
    ),
];
const TEST_CHANGED_DIRS: [(&str, &str, &str); 9] = [
    (
        ".chrono-harness",
        "6c018102f2cc470cf5aa310effecba58c7b6f709",
        "b48a4ffe23b6a7d8c962dbf16ecc6ad00b255377",
    ),
    (
        ".github",
        "93fc8925e5db2b48242f1983a531ed36f9685af4",
        "e28bd152b7d46de0ce771495cf950c95731db8d4",
    ),
    (
        ".github/workflows",
        "d2fed1ae18e92e65006eebe9c22fd51e048afb8d",
        "380b8014699d09ba5107a32c06b7d3ac0558a63e",
    ),
    (
        "docs",
        "bc9e325d15fbf4e37711b962c9adf58f5f34f77d",
        "3b2865a4c04a4ca1afc6163ef63f691abe9dda24",
    ),
    (
        "docs/layer-mathesis",
        "bfc838df4d0e25bb7c705259c25dd5df2750c946",
        "c4b310e00321978e3f6a59bc826dedc353aa447d",
    ),
    (
        "docs/layer-mathesis/native",
        "7471edcee3b4e46260b716d96cc791147dfa2d76",
        "92aba029531e8e918841257a33f467f2c0dfb3bf",
    ),
    (
        "docs/layer-mathesis/native/src",
        "e7e7ffcf6ba50869bbca7fe0b0206f7cf76f0b16",
        "f1aa6e9c14c38482639f7546944c901950b91915",
    ),
    (
        "docs/layer-mathesis/native/tests",
        "035b528802d4343438bd426573cf2603e72e176c",
        "827082e576c77ecf1b140fe335c1a809fc2dc5bd",
    ),
    (
        "template.d",
        "edcced8636386d309689b2e8bb099836d3455371",
        "88db4de50a026127a1df121a973a298d083e0b48",
    ),
];

#[test]
fn recovery_replay_binds_each_installed_tree_and_publisher_to_its_original_merge() {
    let installations = [
        (RECOVERY_BASE, TEST_TREE),
        (
            "f580907b7b6c0f99ab4b30c501011fc65fe881ee",
            "74b92f3d296f20bda385433d01b703433dc64b59",
        ),
        (
            "45caa845f56a1bf91a4830b17d07c472bcb5a07f",
            "06b8dd71ef14cc2afe282d1162220ff8c516e8d2",
        ),
        (
            "7a3e35db4270409ce3f1cd8b341b83df72b7d067",
            "20743e102522bce5bfe0054950750292363009fb",
        ),
        (
            "feb81d19c27c3a2cddab9ec8aab2f6ab5a11370c",
            "d8d81ff60c1219c3716ad48180fee4d5cf5af82a",
        ),
    ];
    let revision = "5d4edd9bc6e87e891e758a93c079aec93b2d19ad";
    let workflow = std::str::from_utf8(RECOVERY_BYTES)
        .unwrap()
        .replace(RECOVERY_PUBLISHER, revision);
    for (base, _) in installations {
        for (tree_base, tree) in installations {
            let parents = json!([{"sha":base}]);
            assert_eq!(
                recovery_head(&parents, &json!({"sha":tree}), base),
                base == tree_base
            );
        }
        for (publisher, bytes) in [
            (RECOVERY_PUBLISHER, RECOVERY_BYTES),
            (revision, workflow.as_bytes()),
        ] {
            let expected = (publisher == RECOVERY_PUBLISHER) == (base == RECOVERY_BASE);
            assert_eq!(
                policy::recovery_workflow_digest(base, &hash(bytes)),
                expected
            );
            let evidence = doc! {
                "workflowRevision":base, "checkerRevision": SIX_HOUR_PROOF_CHECKER,
                "nextCheckerRevision": SIX_HOUR_PROOF_CHECKER, "recoveryPublisherRevision":publisher,
            };
            assert_eq!(
                next_policy_upgrade(None, &evidence),
                if expected {
                    Ok(SIX_HOUR_PROOF_CHECKER)
                } else {
                    Err(OWNER_UNVERIFIED)
                }
            );
        }
    }
}

#[test]
fn recovery_installation_never_mixes_registered_repositories_and_bases() {
    let topics = [
        (RECOVERY_REPO, RECOVERY_SLUG, RECOVERY_BASE),
        (
            1493350753,
            "lean4human/L4H-20261212-005423-BDE6-GenericKirkwoodDiracMarginalEntropyGap",
            "f580907b7b6c0f99ab4b30c501011fc65fe881ee",
        ),
        (
            1493305551,
            "lean4human/L4H-20261211-234511-EC25-BeamSplitterUnitaryDesignAtVarianceScale",
            "45caa845f56a1bf91a4830b17d07c472bcb5a07f",
        ),
        (
            1493306235,
            "lean4human/L4H-20261211-234612-AFE0-PolynomialRepetitionsForBeamSplitterUnitaryDesign",
            "7a3e35db4270409ce3f1cd8b341b83df72b7d067",
        ),
        (
            1493304759,
            "lean4human/L4H-20261211-234406-3660-HaarMomentAndStochasticGapEquivalence",
            "feb81d19c27c3a2cddab9ec8aab2f6ab5a11370c",
        ),
    ];
    for (repository, _, _) in topics {
        for (name_id, name, _) in topics {
            for (base_id, _, base) in topics {
                assert_eq!(
                    policy::recovery_install(
                        repository,
                        name,
                        base,
                        migration_checker(SIX_HOUR_PROOF_CHECKER),
                        RECOVERY_AUTHOR,
                        true
                    ),
                    repository == name_id && repository == base_id,
                    "{repository} {name} {base}"
                );
            }
        }
    }
}

#[test]
fn recovery_installation_is_limited_to_the_registered_topic_and_checker() {
    let (repo, slug, base, author) = (RECOVERY_REPO, RECOVERY_SLUG, RECOVERY_BASE, RECOVERY_AUTHOR);
    let checker = SIX_HOUR_PROOF_CHECKER;
    let admits = |id, name: &str, revision: &str, pin: &str, actor, unchanged| {
        policy::recovery_install(id, name, revision, migration_checker(pin), actor, unchanged)
    };
    assert!(admits(repo, slug, base, checker, author, true));
    for (id, name, revision, pin, actor, unchanged) in [
        (repo + 1, slug, base, checker, author, true),
        (repo, SLUG, base, checker, author, true),
        (repo, slug, BASE, checker, author, true),
        (repo, slug, base, SHARED_IMAGE_CHECKER, author, true),
        (repo, slug, base, checker, author + 1, true),
        (repo, slug, base, checker, author, false),
        (
            1490286082,
            "lean4human/L4H-20261209-181838-768B-ZhangQubitIncompatibilityProbability",
            "b1ee45d43505759c1f39535599ea7571e402cad1",
            SHARED_IMAGE_CHECKER,
            author,
            true,
        ),
        (
            1489909462,
            "lean4human/L4H-20261209-130900-16B6-TaHoangNguyenFerrersStability",
            "b8055628fe67b645a262595f353565d67fd97cba",
            INDEX_COVERAGE_CHECKER,
            author,
            true,
        ),
    ] {
        assert!(
            !admits(id, name, revision, pin, actor, unchanged),
            "{name} {revision} {actor}"
        );
    }
    assert_eq!(
        RECOVERY_WORKFLOW,
        ".github/workflows/paper-proof-recovery.yml"
    );
    assert_eq!(RECOVERY_FILEMAP, ".chrono-harness/filemap.project.json");
    assert!(policy::recovery_workflow_digest(
        RECOVERY_BASE,
        &hash(RECOVERY_BYTES)
    ));
    assert!(policy::recovery_filemap_digest(&hash(
        RECOVERY_FILEMAP_BYTES
    )));
    assert!(std::str::from_utf8(RECOVERY_BYTES)
        .unwrap()
        .lines()
        .any(|line| line.trim() == format!("ref: {RECOVERY_PUBLISHER}")));
}

fn recovery_comparison() -> Value {
    let mut files = Vec::new();
    for (path, oid) in TEST_ADDITIONS {
        files.push(json!({"filename":path,"status":"added","sha":oid}));
    }
    for (path, _, oid) in TEST_LAYER_UPDATES {
        files.push(json!({"filename":path,"status":"modified","sha":oid}));
    }
    json!({
        "base_commit":{"sha":RECOVERY_BASE}, "merge_base_commit":{"sha":RECOVERY_BASE},
        "total_commits":1, "commits":[{
            "sha":HEAD, "parents":[{"sha":RECOVERY_BASE}], "commit":{"tree":{"sha":TEST_TREE}}
        }],
        "files":files
    })
}

fn recovery_tree(candidate: bool) -> Value {
    let mut entries = Vec::new();
    for (path, old, new) in TEST_CHANGED_DIRS {
        entries.push(
            json!({"path":path,"mode":"040000","type":"tree","sha":if candidate {new} else {old}}),
        );
    }
    for (path, old, new) in TEST_LAYER_UPDATES {
        entries.push(
            json!({"path":path,"mode":"100644","type":"blob","sha":if candidate {new} else {old}}),
        );
    }
    // Include unchanged siblings under the affected directories and the original solution.
    for (path, oid) in [
        (
            ".chrono-harness/FILEMAP.json",
            "c1fed916735c998030f7a2a09c2bd9c778a34047",
        ),
        (TARGET_REGISTRY, "c22b2c5585262a00f92a279b4807471090c18768"),
        (PROOF_WORKFLOW, "4e5ee4ddcc74915ca8e162a2b2d38586ed038d1c"),
        (PUBLISH_WORKFLOW, "9cd746b97b66658b7b50466753d54cd5b8c647f7"),
        (
            "docs/layer-mathesis/native/src/lib.rs",
            "4bab710e528813e7f6f5636f31dc7fab67f0041a",
        ),
        (
            "lean/proofs/proposition/Solution.lean",
            "dce0b0ed1174574451d433dd5bc089298dccc2de",
        ),
    ] {
        entries.push(json!({"path":path,"mode":"100644","type":"blob","sha":oid}));
    }
    entries.push(
        json!({"path":"docs/layer-mathesis/harness","type":"tree","mode":"040000",
        "sha":"f2c9d690cabb205deba48ddd682fb665eb4db55b"}),
    );
    if candidate {
        for (path, oid) in TEST_ADDITIONS {
            entries.push(json!({"path":path,"mode":"100644","type":"blob","sha":oid}));
        }
    }
    // GitHub returns the requested commit here. Only compare's nested commit identifies its tree.
    json!({"sha":if candidate {HEAD} else {RECOVERY_BASE}, "truncated":false, "tree":entries})
}

fn restore_two_file_tree(tree: &mut Value) {
    let layer_dirs = TEST_CHANGED_DIRS.into_iter().filter(|(path, _, _)| {
        *path == "template.d" || *path == "docs" || path.starts_with("docs/")
    });
    let rows = tree["tree"].as_array_mut().unwrap();
    for (path, old, _) in TEST_LAYER_UPDATES.into_iter().chain(layer_dirs) {
        let row = rows.iter_mut().find(|row| row["path"] == path).unwrap();
        row["sha"] = json!(old);
    }
}

#[test]
fn recovery_requires_a_direct_commit_with_the_exact_workflow_and_filemap() {
    let delta = json!({"compare":recovery_comparison(),"old":recovery_tree(false),"new":recovery_tree(true)});
    let verify = |data: &Value, workflow: &[u8], filemap: &[u8]| {
        check_recovery_delta(
            &data["compare"],
            &data["old"],
            &data["new"],
            RECOVERY_BASE,
            HEAD,
            workflow,
            filemap,
        )
    };
    let check = |data: &Value| verify(data, RECOVERY_BYTES, RECOVERY_FILEMAP_BYTES);
    assert_eq!(check(&delta), Ok(()));
    let mut ordinary = recovery_comparison();
    ordinary["files"]
        .as_array_mut()
        .unwrap()
        .retain(|file| file["status"] == "modified");
    assert!(matches!(recovery_additions(&ordinary), Ok(None)));

    let mut reordered = delta.clone();
    reordered["compare"]["files"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(check(&reordered), Ok(()));
    reordered["new"]["tree"].as_array_mut().unwrap().reverse();
    assert_eq!(check(&reordered), Ok(()));
    // Keep all the expected blob IDs but attach the first two to the opposite paths.
    let files = &mut reordered["compare"]["files"];
    let left = files[0]["sha"].take();
    let right = files[1]["sha"].take();
    files[0]["sha"] = right;
    files[1]["sha"] = left;
    assert_eq!(check(&reordered), Err(INVALID_UPGRADE));

    let mut missing_tree_oid = delta.clone();
    missing_tree_oid["compare"]["commits"][0]["commit"]
        .as_object_mut()
        .unwrap()
        .remove("tree");
    missing_tree_oid["new"]["sha"] = json!(TEST_TREE);
    assert_eq!(check(&missing_tree_oid), Err(INVALID_UPGRADE));

    let mut workflow = RECOVERY_BYTES.to_vec();
    workflow.push(b'\n');
    let mut filemap = RECOVERY_FILEMAP_BYTES.to_vec();
    filemap.push(b'\n');
    assert_eq!(
        verify(&delta, &workflow, RECOVERY_FILEMAP_BYTES),
        Err(INVALID_UPGRADE)
    );
    assert_eq!(
        verify(&delta, RECOVERY_BYTES, &filemap),
        Err(INVALID_UPGRADE)
    );

    for (field, wrong) in [
        ("/compare/base_commit/sha", json!(BASE)),
        ("/compare/merge_base_commit/sha", json!(BASE)),
        ("/compare/total_commits", json!(2)),
        ("/compare/commits", json!([])),
        ("/compare/commits/0/sha", json!(LATER_HEAD)),
        ("/compare/commits/0/commit/tree/sha", json!(TWO_FILE_TREE)),
        ("/compare/commits/0/commit/tree/sha", json!(HEAD)),
        ("/compare/commits/0/parents/0/sha", json!(BASE)),
        (
            "/compare/commits/0/parents",
            json!([{"sha":RECOVERY_BASE},{"sha":BASE}]),
        ),
        ("/compare/files", Value::Null),
        ("/old/truncated", json!(true)),
        ("/new/truncated", json!(true)),
    ] {
        let mut mutated = delta.clone();
        *mutated.pointer_mut(field).unwrap() = wrong;
        assert_eq!(check(&mutated), Err(INVALID_UPGRADE), "{field}");
    }
    let tree_index = |path: &str| {
        delta["new"]["tree"]
            .as_array()
            .unwrap()
            .iter()
            .position(|entry| entry["path"] == path)
            .unwrap()
    };
    // Reconstruct PR 4 before the required Mathesis layer update.
    let mut two_files = delta.clone();
    two_files["compare"]["files"]
        .as_array_mut()
        .unwrap()
        .retain(|file| file["status"] == "added");
    two_files["compare"]["commits"][0]["commit"]["tree"]["sha"] = json!(TWO_FILE_TREE);
    restore_two_file_tree(&mut two_files["new"]);
    assert_eq!(check(&two_files), Err(INVALID_UPGRADE));
    two_files["compare"]["commits"][0]["commit"]["tree"]["sha"] = json!(TEST_TREE);
    assert_eq!(check(&two_files), Err(INVALID_UPGRADE));

    for (parent, _, _) in TEST_CHANGED_DIRS {
        let index = tree_index(parent);
        for side in ["old", "new"] {
            let mut missing = delta.clone();
            missing[side]["tree"].as_array_mut().unwrap().remove(index);
            assert_eq!(check(&missing), Err(INVALID_UPGRADE), "{parent} {side}");
            for (key, value) in [("mode", "100644"), ("type", "blob")] {
                let mut bad = delta.clone();
                bad[side]["tree"][index][key] = json!(value);
                assert_eq!(check(&bad), Err(INVALID_UPGRADE), "{parent} {side} {key}");
            }
        }
        let mut absent = delta.clone();
        for side in ["old", "new"] {
            absent[side]["tree"].as_array_mut().unwrap().remove(index);
        }
        assert_eq!(
            check(&absent),
            Err(INVALID_UPGRADE),
            "{parent} absent from both"
        );
    }

    for (index, file) in delta["compare"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        let path = file["filename"].as_str().unwrap();
        let modified = file["status"] == "modified";
        let row = tree_index(path);
        let mut missing = delta.clone();
        missing["compare"]["files"]
            .as_array_mut()
            .unwrap()
            .remove(index);
        assert_eq!(
            check(&missing),
            Err(INVALID_UPGRADE),
            "compare missing {path}"
        );
        missing["new"]["tree"].as_array_mut().unwrap().remove(row);
        assert_eq!(check(&missing), Err(INVALID_UPGRADE), "both missing {path}");
        let mut missing_tree = delta.clone();
        missing_tree["new"]["tree"]
            .as_array_mut()
            .unwrap()
            .remove(row);
        assert_eq!(
            check(&missing_tree),
            Err(INVALID_UPGRADE),
            "tree missing {path}"
        );

        let mut no_sha = delta.clone();
        no_sha["compare"]["files"][index]
            .as_object_mut()
            .unwrap()
            .remove("sha");
        assert_eq!(check(&no_sha), Err(INVALID_UPGRADE), "no sha for {path}");
        let mut duplicate = delta.clone();
        duplicate["compare"]["files"][index] = delta["compare"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|other| other["filename"] != path && other["status"] == file["status"])
            .unwrap()
            .clone();
        assert_eq!(
            check(&duplicate),
            Err(INVALID_UPGRADE),
            "duplicate instead of {path}"
        );
        for (key, value) in [
            ("filename", PROOF_WORKFLOW),
            ("status", if modified { "added" } else { "modified" }),
            ("previous_filename", "renamed"),
            ("sha", BASE),
        ] {
            let mut bad = delta.clone();
            bad["compare"]["files"][index][key] = json!(value);
            assert_eq!(check(&bad), Err(INVALID_UPGRADE), "compare {path} {key}");
        }
        for (key, value) in [
            ("mode", json!("120000")),
            ("mode", json!("100755")),
            ("type", json!("tree")),
            ("sha", Value::Null),
            ("sha", json!(BASE)),
        ] {
            let mut bad = delta.clone();
            bad["new"]["tree"][row][key] = value;
            assert_eq!(check(&bad), Err(INVALID_UPGRADE), "tree {path} {key}");
        }
        for side in ["old", "new"] {
            let mut bad = delta.clone();
            bad[side]["tree"]
                .as_array_mut()
                .unwrap()
                .push(delta["new"]["tree"][row].clone());
            assert_eq!(check(&bad), Err(INVALID_UPGRADE), "extra {side} {path}");
        }
        if modified {
            let mut missing = delta.clone();
            missing["old"]["tree"].as_array_mut().unwrap().remove(row);
            assert_eq!(
                check(&missing),
                Err(INVALID_UPGRADE),
                "missing original {path}"
            );
            for (key, value) in [("mode", "100755"), ("type", "tree"), ("sha", "invalid")] {
                let mut bad = delta.clone();
                bad["old"]["tree"][row][key] = json!(value);
                assert_eq!(check(&bad), Err(INVALID_UPGRADE), "original {path} {key}");
            }
            let mut unchanged = delta.clone();
            let old = &delta["old"]["tree"][row]["sha"];
            unchanged["compare"]["files"][index]["sha"] = old.clone();
            unchanged["new"]["tree"][row]["sha"] = old.clone();
            assert_eq!(check(&unchanged), Err(INVALID_UPGRADE), "unchanged {path}");
        }
    }
    for path in [
        ".chrono-harness/FILEMAP.json",
        "lean/proofs/proposition/Solution.lean",
        "docs/layer-mathesis/harness",
        "docs/layer-mathesis/native/src/lib.rs",
        TARGET_REGISTRY,
        PROOF_WORKFLOW,
        PUBLISH_WORKFLOW,
    ] {
        let mut changed = delta.clone();
        changed["new"]["tree"][tree_index(path)]["sha"] = json!(LATER_HEAD);
        assert_eq!(check(&changed), Err(INVALID_UPGRADE), "{path}");
    }
    for (field, extra) in [
        (
            "/compare/files",
            json!({"filename":"lean/proofs/proposition/Solution.lean","status":"modified","sha":HEAD}),
        ),
        (
            "/new/tree",
            json!({"path":"Extra.lean","mode":"100644","type":"blob","sha":HEAD}),
        ),
    ] {
        let mut mutated = delta.clone();
        mutated
            .pointer_mut(field)
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(extra);
        assert_eq!(check(&mutated), Err(INVALID_UPGRADE), "{field}");
    }
}

#[test]
fn recovery_delta_checks_registered_trees_with_four_readers() {
    const READERS: usize = 4;
    const ROUNDS: usize = 32;
    let comparison = recovery_comparison();
    let mut before = recovery_tree(false);
    let mut after = recovery_tree(true);
    let existing = before["tree"].as_array().unwrap().len();
    for index in existing..676 {
        let entry = json!({
            "path":format!("lean/engineering/Modules/Imported{index}.lean"),
            "mode":"100644", "type":"blob", "sha":format!("{index:040x}")
        });
        before["tree"].as_array_mut().unwrap().push(entry.clone());
        after["tree"].as_array_mut().unwrap().push(entry);
    }
    assert_eq!(before["tree"].as_array().unwrap().len(), 676);
    assert_eq!(after["tree"].as_array().unwrap().len(), 678);
    let mut bad_workflow = RECOVERY_BYTES.to_vec();
    bad_workflow[0] ^= 1;
    let mut bad_filemap = RECOVERY_FILEMAP_BYTES.to_vec();
    bad_filemap[0] ^= 1;
    let start = std::sync::Barrier::new(READERS);
    let measure = |reader: usize| {
        let mut times = Vec::with_capacity(ROUNDS);
        start.wait();
        for round in 0..ROUNDS {
            let (workflow, filemap, expected) = match (reader + round) % 4 {
                1 => (
                    bad_workflow.as_slice(),
                    RECOVERY_FILEMAP_BYTES,
                    Err(INVALID_UPGRADE),
                ),
                3 => (RECOVERY_BYTES, bad_filemap.as_slice(), Err(INVALID_UPGRADE)),
                _ => (RECOVERY_BYTES, RECOVERY_FILEMAP_BYTES, Ok(())),
            };
            let begin = std::time::Instant::now();
            let result = check_recovery_delta(
                &comparison,
                &before,
                &after,
                RECOVERY_BASE,
                HEAD,
                workflow,
                filemap,
            );
            times.push(begin.elapsed());
            assert_eq!(result, expected, "reader={reader} round={round}");
        }
        times
    };
    let mut samples = std::thread::scope(|scope| {
        let readers: Vec<_> = (0..READERS)
            .map(|reader| scope.spawn(move || measure(reader)))
            .collect();
        readers
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(samples.len(), 128);
    samples.sort_unstable();
    let p95 = samples[(95 * samples.len()).div_ceil(100) - 1];
    eprintln!(
        "check_recovery_delta nodes=676/678 readers={READERS} rounds={ROUNDS} correct={} p95_us={}",
        samples.len(),
        p95.as_micros()
    );
    assert!(p95 < Duration::from_millis(200), "p95={p95:?}");
}

#[test]
fn recovery_history_keeps_the_checker_and_rejects_template_authority() {
    let evidence = doc! {
        "checkerRevision": SIX_HOUR_PROOF_CHECKER,
        "nextCheckerRevision": SIX_HOUR_PROOF_CHECKER,
        "recoveryPublisherRevision": RECOVERY_PUBLISHER,
        "workflowRevision": RECOVERY_BASE,
    };
    for prior in [None, Some(SIX_HOUR_PROOF_CHECKER)] {
        assert_eq!(
            next_policy_upgrade(prior, &evidence),
            Ok(SIX_HOUR_PROOF_CHECKER)
        );
    }
    assert_eq!(
        next_policy_upgrade(Some(SHARED_IMAGE_CHECKER), &evidence),
        Err(OWNER_UNVERIFIED)
    );
    for (key, value) in [
        ("recoveryPublisherRevision", HEAD),
        ("bookTemplateRevision", book_template::SIX_HOUR_TEMPLATE),
        ("checkerRevision", SHARED_IMAGE_CHECKER),
        ("nextCheckerRevision", SHARED_IMAGE_CHECKER),
    ] {
        let mut bad = evidence.clone();
        bad.insert(key, value);
        assert_eq!(
            next_policy_upgrade(None, &bad),
            Err(OWNER_UNVERIFIED),
            "{key}"
        );
    }
    let mut missing = evidence;
    missing.remove("nextCheckerRevision");
    assert_eq!(next_policy_upgrade(None, &missing), Err(OWNER_UNVERIFIED));
}

// The six-hour checker kept the earlier workflow except for the pin, job limits
// and the two invocations of the shared environment preparation script.
fn recovery_checker_workflow() -> String {
    let mut workflow = include_str!("fixtures/mathesis/failed-review-paper-proof.yml")
        .replace(INDEX_COVERAGE_CHECKER, SIX_HOUR_PROOF_CHECKER)
        .replace("timeout-minutes: 50", "timeout-minutes: 360");
    let prepare = "bash checker/sdk/proof-harness/templates/paper/prepare-environment.sh checker/sdk/proof-harness \"$RUNNER_TEMP/proof-image\"\n";
    let image = "          image=\"$RUNNER_TEMP/proof-image\"";
    let start = workflow
        .find(&format!(
            "        run: |\n          set -euo pipefail\n{image}"
        ))
        .unwrap();
    let end = workflow
        .find("      - name: Save trusted foundations")
        .unwrap();
    workflow.replace_range(start..end, &format!("        run: {prepare}"));
    let start = workflow.find(image).unwrap();
    let end = start
        + workflow[start..]
            .find("          bash checker/sdk/proof-harness/templates/configure-sandbox.sh")
            .unwrap();
    workflow.replace_range(start..end, &format!("          {prepare}"));
    assert_eq!(
        hash(workflow.as_bytes()),
        paper_policy(SIX_HOUR_PROOF_CHECKER).unwrap().proof_digest
    );
    workflow
}

fn recovery_fixture() -> (Value, Vec<u8>) {
    let mut fixture: Value = serde_json::from_str(MOCK).unwrap();
    let branch = "maintenance/archive-6285";
    let run = &mut fixture["attempt"];
    run["repository"] = json!({"id":RECOVERY_REPO,"full_name":RECOVERY_SLUG});
    run["head_repository"]["id"] = json!(RECOVERY_REPO);
    run["head_branch"] = json!(branch);
    run["event"] = json!("pull_request_target");
    run["path"] = json!(PROOF_WORKFLOW);
    run["created_at"] = json!("2026-12-01T23:40:00Z");
    let pull = &mut run["pull_requests"][0];
    pull["base"]["repo"]["id"] = json!(RECOVERY_REPO);
    pull["base"]["sha"] = json!(RECOVERY_BASE);
    pull["head"]["repo"]["id"] = json!(RECOVERY_REPO);
    pull["head"]["ref"] = json!(branch);

    let suite = &mut fixture["source"]["data"]["node"];
    suite["commit"]["repository"] =
        json!({"databaseId":RECOVERY_REPO,"nameWithOwner":RECOVERY_SLUG});
    let workflow = &mut suite["workflowRun"];
    workflow["event"] = json!("pull_request_target");
    workflow["workflow"]["resourcePath"] = json!(format!(
        "/{RECOVERY_SLUG}/actions/workflows/paper-proof.yml"
    ));
    workflow["file"] = json!({
        "path":PROOF_WORKFLOW, "repositoryName":RECOVERY_SLUG.split_once('/').unwrap().1,
        "repositoryFileUrl":format!("https://github.com/{RECOVERY_SLUG}/blob/{RECOVERY_BASE}/{PROOF_WORKFLOW}")
    });
    let job = &mut fixture["jobs"]["jobs"][0];
    job["name"] = json!("Paper contribution checks");
    let mut upload = job["steps"][0].clone();
    upload["name"] = json!("Preserve actual inputs and receipts");
    upload["number"] = json!(18);
    job["steps"] = json!([
        {"number":16,"name":"Check the exact proof in the offline sandbox","conclusion":"skipped"},
        {"number":17,"name":"Extract target statements for maintenance validation","conclusion":"success"},
        upload
    ]);
    fixture["registry"]["repository"] = json!(RECOVERY_SLUG);
    fixture["registry"]["harness_revision"] = json!(SIX_HOUR_PROOF_CHECKER);
    fixture["registry"]["allow_solution_updates"] = json!(true);
    let archive = upgrade_archive(
        &fixture,
        json!({
            "repository":RECOVERY_SLUG, "pull_request":4, "contributor":"loning",
            "contributor_id":RECOVERY_AUTHOR, "base":RECOVERY_BASE, "head":HEAD,
            "harness_revision":SIX_HOUR_PROOF_CHECKER
        }),
    );
    let artifact = &mut fixture["artifact"];
    artifact["name"] = json!("paper-proof-4-1");
    artifact["workflow_run"]["repository_id"] = json!(RECOVERY_REPO);
    artifact["workflow_run"]["head_repository_id"] = json!(RECOVERY_REPO);
    *artifact = artifact_metadata(artifact.take(), &archive);
    (fixture, archive)
}

fn recovery_rules(path: &str, strict: bool) -> Value {
    let proof = "Lean4Human proof-only main";
    let update = "Lean4Human App-only topic merges";
    let main = json!({"ref_name":{"include":["refs/heads/main"],"exclude":[]}});
    let mut rules = vec![
        json!({"type":"deletion"}),
        json!({"type":"non_fast_forward"}),
        json!({"type":"pull_request","parameters":{
            "required_approving_review_count":0,"dismiss_stale_reviews_on_push":false,
            "require_code_owner_review":false,"require_last_push_approval":false,
            "required_review_thread_resolution":false,"allowed_merge_methods":["merge"]
        }}),
        json!({"type":"required_status_checks","parameters":{
            "strict_required_status_checks_policy":strict,"do_not_enforce_on_create":false,
            "required_status_checks":[{"context":provisioning::PROOF_GATE_CONTEXT,"integration_id":10}]
        }}),
    ];
    let mut restriction =
        json!({"type":"update","parameters":{"update_allows_fetch_and_merge":false}});
    match path {
        "/rulesets" => json!([{"id":11,"name":proof},{"id":12,"name":update}]),
        "/rulesets/11" => json!({"id":11,"name":proof,"target":"branch","enforcement":"active",
            "bypass_actors":[],"conditions":main,"rules":rules}),
        "/rulesets/12" => json!({"id":12,"name":update,"target":"branch","enforcement":"active",
            "bypass_actors":[{"actor_id":10,"actor_type":"Integration","bypass_mode":"pull_request"}],
            "conditions":main,"rules":[restriction]}),
        "/rules/branches/main" => {
            for rule in &mut rules {
                rule["ruleset_id"] = json!(11);
            }
            restriction["ruleset_id"] = json!(12);
            rules.push(restriction);
            Value::Array(rules)
        }
        _ => panic!("unexpected rules path {path}"),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RecoveryFault {
    #[default]
    Healthy,
    Fork,
    WorkflowOnly,
    FilemapOnly,
    TwoFileCandidate,
    WrongLayerBlob,
    WrongLayerMode,
    OldTree,
    WorkflowUnavailable,
    FilemapUnavailable,
    WrongWorkflowBytes,
    WrongFilemapBytes,
    WrongFilemapMode,
    RegistryChanged,
    WrongAuthor,
    Closed,
    StaleHead,
    StaleBase,
    Unprotected,
    WrongUser,
    MissingPermission,
    ReadOnly,
    WrongParent,
    WeakRules,
    NoWorkflowsPermission,
    WrongLanding,
}

#[derive(Default)]
struct RecoveryState {
    fault: RecoveryFault,
    downloads: usize,
    workflow_reads: usize,
    filemap_reads: usize,
    statuses: Vec<String>,
    merge_writes: usize,
}

const TEST_CANDIDATE: &str = "3333333333333333333333333333333333333333";
const TEST_LANDING: &str = "5555555555555555555555555555555555555555";

const SOLUTION_BASE: &str = "bda027589ed9831f48656ee2e404d3baf5a25587";
const SOLUTION_HEAD: &str = "2c96c52d1229d08ad77b06c57b31e5d497cd95cc";

struct RecoveryProvider {
    fixture: Value,
    archive: Vec<u8>,
    checker: String,
    blob: String,
    state: Mutex<RecoveryState>,
}

impl RecoveryProvider {
    fn respond(
        &self,
        request: axum::http::request::Parts,
        bytes: &[u8],
    ) -> axum::response::Response {
        use RecoveryFault::*;
        let mut state = self.state.lock().unwrap();
        let fault = state.fault;
        let path = request.uri.path();
        let query = request.uri.query();
        let body = || serde_json::from_slice::<Value>(bytes).unwrap();
        if path == "/app/installations/20/access_tokens" {
            assert_eq!(request.method, "POST");
            let input = body();
            assert_eq!(input["repository_ids"], json!([RECOVERY_REPO]));
            let permissions = &input["permissions"];
            let token = if *permissions == json!({"statuses":"write"}) {
                "status"
            } else if *permissions == json!({"administration":"write"}) {
                "admin"
            } else if *permissions == json!({"contents":"write","workflows":"write"}) {
                if fault == NoWorkflowsPermission {
                    return StatusCode::FORBIDDEN.into_response();
                }
                "workflow-merge"
            } else {
                assert_eq!(
                    *permissions,
                    json!({"actions":"read","checks":"read","contents":"read","pull_requests":"read"})
                );
                "read"
            };
            return (StatusCode::CREATED, Json(json!({"token":token}))).into_response();
        }
        if path == "/blob" {
            assert_eq!(request.method, "GET");
            assert!(!request.headers.contains_key("authorization"));
            state.downloads += 1;
            return self.archive.clone().into_response();
        }
        let auth = &request.headers["authorization"];
        if path == "/graphql" {
            assert_eq!(request.method, "POST");
            assert_eq!(auth, "Bearer read");
            assert_eq!(
                body()["variables"]["suite"],
                self.fixture["attempt"]["check_suite_node_id"]
            );
            return Json(&self.fixture["source"]).into_response();
        }
        let relative = path
            .strip_prefix(&format!("/repos/{RECOVERY_SLUG}"))
            .or_else(|| path.strip_prefix(&format!("/repositories/{RECOVERY_REPO}")))
            .unwrap();
        if let Some(revision) = relative.strip_prefix("/statuses/") {
            assert_eq!(request.method, "POST");
            assert_eq!(auth, "Bearer status");
            let status = body();
            assert_eq!(status["state"], "success");
            assert_eq!(status["context"], provisioning::PROOF_GATE_CONTEXT);
            assert_eq!(
                status["target_url"],
                format!("https://github.com/{RECOVERY_SLUG}/actions/runs/{RUN}/attempts/1")
            );
            state.statuses.push(revision.to_owned());
            return StatusCode::CREATED.into_response();
        }
        if relative == "/pulls/4/merge" {
            assert_eq!(request.method, "PUT");
            assert_eq!(auth, "Bearer workflow-merge");
            assert_eq!(body(), json!({"sha":HEAD,"merge_method":"merge"}));
            assert_eq!(state.statuses.last().map(String::as_str), Some(HEAD));
            state.merge_writes += 1;
            return Json(json!({"merged":true,"sha":TEST_LANDING})).into_response();
        }
        assert_eq!(request.method, "GET");
        assert_eq!(
            auth,
            if relative.starts_with("/rulesets") {
                "Bearer admin"
            } else {
                "Bearer read"
            }
        );
        let landed = state.merge_writes != 0;
        let head_tree = if fault == OldTree {
            TWO_FILE_TREE
        } else {
            TEST_TREE
        };
        if let Some(file) = relative.strip_prefix("/contents/") {
            assert_eq!(request.headers["accept"], "application/vnd.github.raw+json");
            let revision = query.unwrap().strip_prefix("ref=").unwrap();
            return match (file, revision) {
                (TARGET_REGISTRY, SOLUTION_BASE | RECOVERY_BASE | HEAD) => {
                    let mut registry = serde_json::to_vec(&self.fixture["registry"]).unwrap();
                    if fault == RegistryChanged && revision == HEAD {
                        registry.push(b'\n');
                    }
                    registry.into_response()
                }
                (PROOF_WORKFLOW, RECOVERY_BASE) => self.checker.clone().into_response(),
                (RECOVERY_WORKFLOW, HEAD) => {
                    state.workflow_reads += 1;
                    if fault == WorkflowUnavailable {
                        return StatusCode::NOT_FOUND.into_response();
                    }
                    let mut workflow = RECOVERY_BYTES.to_vec();
                    if fault == WrongWorkflowBytes {
                        workflow.push(b'\n');
                    }
                    workflow.into_response()
                }
                (RECOVERY_FILEMAP, HEAD) => {
                    state.filemap_reads += 1;
                    if fault == FilemapUnavailable {
                        return StatusCode::NOT_FOUND.into_response();
                    }
                    let mut filemap = RECOVERY_FILEMAP_BYTES.to_vec();
                    if fault == WrongFilemapBytes {
                        filemap.push(b'\n');
                    }
                    filemap.into_response()
                }
                _ => panic!("unexpected raw request {}", request.uri),
            };
        }
        let result = match relative {
            "" => {
                json!({"id":RECOVERY_REPO,"full_name":RECOVERY_SLUG,"default_branch":"main","private":false})
            }
            "/branches/main" => json!({"name":"main","protected":fault != Unprotected,
                "commit":{"sha":if landed {TEST_LANDING} else {RECOVERY_BASE}}}),
            "/activity" => json!([{"ref":MAIN_REF,"before":SOLUTION_BASE,"after":RECOVERY_BASE,
                "timestamp":"2026-12-01T23:39:00Z"}]),
            "/pulls/4" => {
                let mut pull = self.fixture["attempt"]["pull_requests"][0].clone();
                pull["user"] = json!({"login":"loning","id":if fault == WrongAuthor {RECOVERY_AUTHOR + 1} else {RECOVERY_AUTHOR}});
                pull["state"] = json!(if landed || fault == Closed {
                    "closed"
                } else {
                    "open"
                });
                pull["mergeable"] = json!(!landed);
                pull["merged"] = json!(landed);
                pull["merge_commit_sha"] =
                    json!(if landed { TEST_LANDING } else { TEST_CANDIDATE });
                if fault == StaleHead {
                    pull["head"]["sha"] = json!(LATER_HEAD);
                }
                if fault == StaleBase {
                    pull["base"]["sha"] = json!(BASE);
                }
                pull
            }
            "/collaborators/loning/permission" => match fault {
                MissingPermission => return StatusCode::FORBIDDEN.into_response(),
                WrongUser => json!({"user":{"id":RECOVERY_AUTHOR + 1},"permission":"admin"}),
                ReadOnly => json!({"user":{"id":RECOVERY_AUTHOR},"permission":"read"}),
                _ => json!({"user":{"id":RECOVERY_AUTHOR},"permission":"write"}),
            },
            path if path.starts_with("/rules") => recovery_rules(path, fault != WeakRules),
            path if path == format!("/actions/runs/{RUN}/attempts/1") => {
                self.fixture["attempt"].clone()
            }
            path if path == format!("/actions/runs/{RUN}/attempts/1/jobs") => {
                self.fixture["jobs"].clone()
            }
            path if path == format!("/actions/runs/{RUN}/artifacts") => {
                let mut artifact = self.fixture["artifact"].clone();
                if fault == Fork {
                    artifact["workflow_run"]["head_repository_id"] = json!(RECOVERY_REPO + 1);
                }
                json!({"total_count":1,"artifacts":[artifact]})
            }
            path if path == format!("/actions/artifacts/{ARTIFACT}/zip") => {
                return (StatusCode::FOUND, [("location", self.blob.clone())]).into_response()
            }
            path if path == format!("/compare/{RECOVERY_BASE}...{HEAD}") => {
                assert_eq!(query, Some("per_page=1"));
                let mut comparison = recovery_comparison();
                if matches!(fault, TwoFileCandidate | OldTree) {
                    comparison["commits"][0]["commit"]["tree"]["sha"] = json!(TWO_FILE_TREE);
                }
                let files = comparison["files"].as_array_mut().unwrap();
                files.reverse();
                match fault {
                    WorkflowOnly => files.retain(|file| file["filename"] == RECOVERY_WORKFLOW),
                    FilemapOnly => files.retain(|file| file["filename"] == RECOVERY_FILEMAP),
                    TwoFileCandidate => files.retain(|file| file["status"] == "added"),
                    WrongLayerBlob => {
                        let row = files
                            .iter_mut()
                            .find(|file| file["filename"] == "template.d/mathesis.toml")
                            .unwrap();
                        row["sha"] = json!(BASE);
                    }
                    _ => {}
                }
                comparison
            }
            path if path == format!("/compare/{SOLUTION_BASE}...{RECOVERY_BASE}") => {
                assert_eq!(query, Some("per_page=100&page=1"));
                json!({"merge_base_commit":{"sha":SOLUTION_BASE},"total_commits":2,
                    "commits":[{"sha":SOLUTION_HEAD,"parents":[{"sha":SOLUTION_BASE}]},
                        {"sha":RECOVERY_BASE,"parents":[{"sha":SOLUTION_BASE},{"sha":SOLUTION_HEAD}]}]})
            }
            path if path == format!("/commits/{RECOVERY_BASE}/pulls") => json!([{
                "number":3,"base":{"repo":{"id":RECOVERY_REPO},"ref":"main","sha":SOLUTION_BASE},
                "user":{"id":50111876},"merged_at":"2026-12-01T23:39:00Z","merge_commit_sha":RECOVERY_BASE
            }]),
            path if path.starts_with("/git/trees/") => {
                assert_eq!(query, Some("recursive=1"));
                let revision = path.strip_prefix("/git/trees/").unwrap();
                assert!(matches!(revision, RECOVERY_BASE | HEAD));
                let mut tree = recovery_tree(revision == HEAD);
                if fault == TwoFileCandidate && revision == HEAD {
                    restore_two_file_tree(&mut tree);
                }
                let wrong_mode = match (fault, revision) {
                    (WrongFilemapMode, HEAD) => Some(RECOVERY_FILEMAP),
                    (WrongLayerMode, RECOVERY_BASE) => {
                        Some("docs/layer-mathesis/native/src/layout.rs")
                    }
                    _ => None,
                };
                if let Some(path) = wrong_mode {
                    let file = tree["tree"]
                        .as_array_mut()
                        .unwrap()
                        .iter_mut()
                        .find(|row| row["path"] == path)
                        .unwrap();
                    file["mode"] = json!("120000");
                }
                tree
            }
            path if path == format!("/git/commits/{HEAD}") => json!({
                "sha":HEAD, "tree":{"sha":head_tree},
                "parents":[{"sha":if fault == WrongParent {BASE} else {RECOVERY_BASE}}]
            }),
            path if path.starts_with("/git/commits/") => {
                let revision = path.strip_prefix("/git/commits/").unwrap();
                assert_eq!(revision, if landed { TEST_LANDING } else { TEST_CANDIDATE });
                json!({"sha":revision,"tree":{"sha":if landed && fault == WrongLanding {BASE} else {head_tree}},
                    "parents":[{"sha":RECOVERY_BASE},{"sha":HEAD}]})
            }
            _ => panic!("unexpected request {}", request.uri),
        };
        Json(result).into_response()
    }
}

async fn recovery_registration(app: &App) -> (Registration, Document, Document) {
    // PR 3 already owns the proof. PR 4 must never take credit for it.
    let mut problem = registration_document();
    problem.insert("problemId", RECOVERY_SLUG.split_once('/').unwrap().1);
    problem.insert("repository",doc! {
        "id":RECOVERY_REPO.to_string(),"installationId":"20","url":format!("https://github.com/{RECOVERY_SLUG}")
    });
    problem
        .get_document_mut("target")
        .unwrap()
        .insert("baselineSha", SOLUTION_BASE);
    let binding = Registration::read(&problem).unwrap();
    let original = Attempt {
        slug: RECOVERY_SLUG,
        repository: RECOVERY_REPO,
        run: 50094357943,
        ..attempt(&binding)
    };
    let citation = doc! {
        "verdict":"proved","proofSha":SOLUTION_HEAD,"pullRequestNumber":"3",
        "runId":original.run.to_string(),"runAttempt":1_i64,
        "author":{"githubId":"50111876","login":"AlyciaBHZ"},
        "receiptEvidence":{
            "workflowKind":TOPIC_SOURCE,"workflowRevision":SOLUTION_BASE,
            "checkerRevision":SIX_HOUR_PROOF_CHECKER,"checkSuiteNodeId":"CS_original",
            "artifactId":"123","artifactDigest":format!("sha256:{DIGEST}"),
            "inputDigest":DIGEST,"kernelLogSha256":DIGEST
        }
    };
    let mut archived = original.inbox_binding();
    archived.extend(doc! {
        "_id":original.key(),"verifiedReceipt":{"citation":&citation},
        "receiptPublished":true,"receiptStatus":"proved","mergeStatus":"success","mergeCommitSha":RECOVERY_BASE
    });
    app.store
        .proof_attempts()
        .await
        .unwrap()
        .insert_one(archived)
        .await
        .unwrap();
    let id = ObjectId::new();
    let mut proof = binding.proof_filter();
    proof.extend(citation);
    proof.insert("problemId", &binding.problem_id);
    proof.insert("_id", id);
    app.store
        .db
        .collection::<Document>(store::PROOF_RECORDS)
        .insert_one(proof.clone())
        .await
        .unwrap();
    let accepted = doc! {"proofId":id,"mergeSha":RECOVERY_BASE};
    problem.insert("acceptedSolution", &accepted);
    app.store
        .problems()
        .await
        .unwrap()
        .insert_one(problem)
        .await
        .unwrap();
    (binding, proof, accepted)
}

fn check_recovery_citation(maintenance: &Attempt<'_>, record: &Document, archive: &[u8]) {
    assert_eq!(record.get_binary_generic("archive").unwrap(), archive);
    let citation = archived_citation(record).unwrap();
    assert_eq!(citation.get_str("verdict").unwrap(), POLICY_UPGRADE);
    assert!(recovery_maintenance(citation));
    assert!(!citation.contains_key("officialTemplateRevision"));
    let evidence = citation.get_document("receiptEvidence").unwrap();
    assert_eq!(
        evidence.get_str("checkerRevision").unwrap(),
        SIX_HOUR_PROOF_CHECKER
    );
    assert_eq!(
        evidence.get_str("nextCheckerRevision").unwrap(),
        SIX_HOUR_PROOF_CHECKER
    );
    assert_eq!(
        evidence.get_str("recoveryPublisherRevision").unwrap(),
        RECOVERY_PUBLISHER
    );
    assert!(!evidence.contains_key("bookTemplateRevision"));
    assert_eq!(
        next_policy_upgrade(None, evidence),
        Ok(SIX_HOUR_PROOF_CHECKER)
    );
    for (section, key, value) in [
        ("", "officialTemplateRevision", HEAD),
        ("", "verdict", "proved"),
        ("author", "githubId", "50111876"),
        ("topicProof", "authorId", "50111876"),
        ("topicProof", "headRepository", "1"),
        (
            "topicProof",
            "headBranch",
            &format!("chore/template-{HEAD}"),
        ),
        ("topicProof", "baseSha", BASE),
        ("receiptEvidence", "workflowRevision", BASE),
        (
            "receiptEvidence",
            "bookTemplateRevision",
            book_template::SIX_HOUR_TEMPLATE,
        ),
        ("receiptEvidence", "recoveryPublisherRevision", HEAD),
    ] {
        let mut bad = citation.clone();
        let target = if section.is_empty() {
            &mut bad
        } else {
            bad.get_document_mut(section).unwrap()
        };
        target.insert(key, value);
        assert!(!recovery_maintenance(&bad), "{key}");
        assert_eq!(
            maintenance.merge_evidence(&bad).err(),
            Some(INVALID_UPGRADE),
            "{key}"
        );
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn reviewer_recovers_one_workflow_and_confirms_the_protected_merge() {
    use RecoveryFault::*;
    let (fixture, archive) = recovery_fixture();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let mut settings = receipt_settings();
    settings.extend(crate::auth::tests::settings());
    settings.insert("L4H_PUBLISHER_ORG_ID".into(), "publisher".into());
    let mut app = receipt_app(&settings, &origin).await;
    Arc::get_mut(&mut app).unwrap().org_base = origin.parse().unwrap();
    let provider = Arc::new(RecoveryProvider {
        fixture,
        archive,
        checker: recovery_checker_workflow(),
        blob: format!("{origin}blob"),
        state: Mutex::default(),
    });
    let routes = receipt_reviewer_routes().fallback({
        let provider = provider.clone();
        move |request: axum::extract::Request| async move {
            let (parts, body) = request.into_parts();
            provider.respond(parts, &to_bytes(body, 16 * 1024).await.unwrap())
        }
    });
    let (stop, shutdown) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, routes)
            .with_graceful_shutdown(async { shutdown.await.unwrap() })
            .await
            .unwrap();
    });
    let (binding, proof, accepted) = recovery_registration(&app).await;
    let maintenance = Attempt {
        slug: RECOVERY_SLUG,
        repository: RECOVERY_REPO,
        ..attempt(&binding)
    };
    let inbox = app.store.proof_attempts().await.unwrap();
    let saved = || async {
        inbox
            .find_one(doc! {"_id":maintenance.key()})
            .await
            .unwrap()
            .unwrap()
    };
    let problem = || async {
        app.store
            .problems()
            .await
            .unwrap()
            .find_one(doc! {})
            .await
            .unwrap()
            .unwrap()
    };
    let set_fault = |fault| provider.state.lock().unwrap().fault = fault;
    let access = app
        .problem_provisioner
        .proof_access("20", RECOVERY_REPO)
        .await
        .unwrap();
    let mut run = maintenance.fetch_run(&access).await.unwrap();
    set_fault(Fork);
    run.head_repository.id += 1;
    run.pull_requests[0].head.repo.id = run.head_repository.id;
    assert_eq!(
        Box::pin(maintenance.verify_receipt(&app, &access, &run))
            .await
            .err(),
        Some(INVALID_UPGRADE)
    );
    let run = maintenance.fetch_run(&access).await.unwrap();
    let raw_reads = || {
        let state = provider.state.lock().unwrap();
        (state.workflow_reads, state.filemap_reads)
    };
    for (fault, reason) in [
        (WorkflowOnly, INVALID_UPGRADE),
        (FilemapOnly, INVALID_UPGRADE),
        (TwoFileCandidate, INVALID_UPGRADE),
        (OldTree, INVALID_UPGRADE),
        (WrongLayerBlob, INVALID_UPGRADE),
        (WrongLayerMode, INVALID_UPGRADE),
        (WorkflowUnavailable, "topic_workflow_unavailable"),
        (FilemapUnavailable, "topic_workflow_unavailable"),
        (WrongWorkflowBytes, INVALID_UPGRADE),
        (WrongFilemapBytes, INVALID_UPGRADE),
        (WrongFilemapMode, INVALID_UPGRADE),
        (RegistryChanged, INVALID_UPGRADE),
        (WrongAuthor, "canonical_pull_request_mismatch"),
        (Closed, "merge_candidate_stale"),
        (StaleHead, "merge_candidate_stale"),
        (StaleBase, "merge_candidate_stale"),
        (Unprotected, "topic_main_mismatch"),
        (WrongUser, "repository_permission_unverified"),
        (MissingPermission, "repository_permission_unverified"),
        (ReadOnly, "proof_author_or_write_access_required"),
    ] {
        set_fault(fault);
        let prior_reads = raw_reads();
        assert_eq!(
            Box::pin(maintenance.verify_receipt(&app, &access, &run))
                .await
                .err(),
            Some(reason),
            "{fault:?}"
        );
        if matches!(fault, WorkflowOnly | FilemapOnly | TwoFileCandidate) {
            assert_eq!(raw_reads(), prior_reads, "{fault:?}");
        }
    }

    set_fault(Healthy);
    let reviewer = crate::auth::tests::proof_reviewer(&app).await;
    let route = format!(
        "/api/v1/admin/problems/{}/proof-attempts/{RUN}/1",
        binding.problem_id
    );
    let post = async |action: &str, headers: &HeaderMap, expected: u16| {
        let mut request = Request::post(format!("{route}/{action}"))
            .body(Body::empty())
            .unwrap();
        request.headers_mut().extend(headers.clone());
        let response = router(app.clone())
            .await
            .unwrap()
            .oneshot(request)
            .await
            .unwrap();
        let (parts, body) = response.into_parts();
        let output: Value = serde_json::from_slice(&to_bytes(body, 4096).await.unwrap()).unwrap();
        assert_eq!(parts.status.as_u16(), expected, "{action} {output}");
        output
    };
    let initial_downloads = provider.state.lock().unwrap().downloads;
    let (workflow_reads, filemap_reads) = raw_reads();
    assert_eq!(
        post("replay", &reviewer, 200).await["status"],
        POLICY_UPGRADE
    );
    let archived = saved().await;
    assert_eq!(archived.get_str("receiptStatus").unwrap(), POLICY_UPGRADE);
    assert!(archived.contains_key("receiptDueAt"));
    let record = archived.get_document("verifiedReceipt").unwrap();
    check_recovery_citation(&maintenance, record, &provider.archive);
    set_fault(ReadOnly);
    assert_eq!(process_pending(&app).await.unwrap(), 1);
    let denied = saved().await;
    assert_eq!(
        denied.get_str("mergeStatus").unwrap(),
        "proof_author_or_write_access_required"
    );
    assert!(!denied.contains_key("receiptDueAt"));
    assert!(provider.state.lock().unwrap().statuses.is_empty());

    // A previously archived receipt may predate the layout rule. Matching GitHub
    // head and merge trees alone must not grant a status for that old candidate.
    set_fault(OldTree);
    assert_eq!(
        post("replay", &reviewer, 200).await["status"],
        POLICY_UPGRADE
    );
    assert_eq!(process_pending(&app).await.unwrap(), 1);
    let outdated = saved().await;
    assert_eq!(
        outdated.get_str("mergeStatus").unwrap(),
        "merge_candidate_mismatch"
    );
    assert_eq!(outdated.get_document("verifiedReceipt").unwrap(), record);
    assert!(!outdated.contains_key("mergeCommitSha"));
    assert!(provider.state.lock().unwrap().statuses.is_empty());

    set_fault(Healthy);
    for _ in 0..2 {
        assert_eq!(
            post("replay", &reviewer, 200).await["status"],
            POLICY_UPGRADE
        );
        assert_eq!(process_pending(&app).await.unwrap(), 1);
        let approved = saved().await;
        assert_eq!(approved.get_str("mergeStatus").unwrap(), "success");
        assert_eq!(approved.get_str("mergeCommitSha").unwrap(), TEST_CANDIDATE);
        assert_eq!(approved.get_document("verifiedReceipt").unwrap(), record);
        assert!(!approved.contains_key("receiptDueAt"));
    }
    post("merge", &HeaderMap::new(), 401).await;
    for (fault, code, reason) in [
        (ReadOnly, 409, "proof_author_or_write_access_required"),
        (WrongUser, 503, "repository_permission_unverified"),
        (WrongParent, 409, "merge_candidate_mismatch"),
        (OldTree, 409, "merge_candidate_mismatch"),
        (WeakRules, 503, "proof_merge_provider_unavailable"),
    ] {
        set_fault(fault);
        assert_eq!(
            post("merge", &reviewer, code).await["error"],
            reason,
            "{fault:?}"
        );
    }
    assert_eq!(provider.state.lock().unwrap().statuses, [TEST_CANDIDATE]);
    set_fault(NoWorkflowsPermission);
    assert_eq!(
        post("merge", &reviewer, 503).await["error"],
        "proof_merge_provider_unavailable"
    );
    assert_eq!(provider.state.lock().unwrap().merge_writes, 0);
    assert_eq!(provider.state.lock().unwrap().statuses, [TEST_CANDIDATE]);
    assert!(!problem().await.contains_key("proofMerge"));

    // A reported SHA cannot substitute for the protected branch and tree readback.
    set_fault(WrongLanding);
    assert_eq!(
        post("merge", &reviewer, 503).await["error"],
        "proof_merge_outcome_unknown"
    );
    let locked = problem().await;
    assert_eq!(
        locked
            .get_document("proofMerge")
            .unwrap()
            .get_str("reportedSha")
            .unwrap(),
        TEST_LANDING
    );
    // The readback of a reported merge must also reject a matching pair of stale trees.
    set_fault(OldTree);
    assert_eq!(
        post("merge", &reviewer, 503).await["error"],
        "proof_merge_outcome_unknown"
    );
    assert_eq!(problem().await.get("proofMerge"), locked.get("proofMerge"));
    set_fault(Healthy);
    assert_eq!(
        post("merge", &reviewer, 200).await,
        json!({"mergeCommitSha":TEST_LANDING})
    );
    let landed = problem().await;
    assert!(!landed.contains_key("proofMerge"));
    assert_eq!(landed.get_document("acceptedSolution").unwrap(), &accepted);
    let proofs = app.store.db.collection::<Document>(store::PROOF_RECORDS);
    assert_eq!(proofs.count_documents(doc! {}).await.unwrap(), 1);
    assert_eq!(proofs.find_one(doc! {}).await.unwrap().unwrap(), proof);
    {
        let state = provider.state.lock().unwrap();
        assert_eq!(state.merge_writes, 1);
        assert_eq!(state.downloads, initial_downloads + 1);
        assert_eq!(state.workflow_reads, workflow_reads + 1);
        assert_eq!(state.filemap_reads, filemap_reads + 1);
        assert_eq!(state.statuses, [TEST_CANDIDATE, HEAD]);
    }
    stop.send(()).unwrap();
    server.await.unwrap();
    app.store.db.drop().await.unwrap();
}

#[test]
fn six_hour_verifier_maintenance_requires_the_pinned_template_in_history() {
    use crate::provisioning::{PUBLICATION_CHECKER, SIX_HOUR_PROOF_CHECKER};
    let mut evidence = doc! {
        "checkerRevision": SIX_HOUR_PROOF_CHECKER,
        "nextCheckerRevision": SIX_HOUR_PROOF_CHECKER,
        "bookTemplateRevision": book_template::SIX_HOUR_TEMPLATE,
    };
    assert_eq!(
        next_policy_upgrade(Some(SIX_HOUR_PROOF_CHECKER), &evidence),
        Ok(SIX_HOUR_PROOF_CHECKER)
    );
    assert_eq!(
        next_policy_upgrade(Some(PUBLICATION_CHECKER), &evidence),
        Err(OWNER_UNVERIFIED)
    );
    evidence.insert("bookTemplateRevision", HEAD);
    assert_eq!(next_policy_upgrade(None, &evidence), Err(OWNER_UNVERIFIED));
}

#[test]
fn publication_books_update_preserves_the_checker_in_maintenance_history() {
    use crate::provisioning::PUBLICATION_CHECKER;

    let evidence = doc! {
        "checkerRevision": PUBLICATION_CHECKER,
        "nextCheckerRevision": PUBLICATION_CHECKER,
        "bookTemplateRevision": HEAD,
    };
    assert_eq!(
        next_policy_upgrade(None, &evidence),
        Ok(PUBLICATION_CHECKER)
    );
    assert_eq!(
        next_policy_upgrade(Some(PUBLICATION_CHECKER), &evidence),
        Ok(PUBLICATION_CHECKER)
    );
    assert_eq!(
        next_policy_upgrade(Some(ORIGINAL_EVENT_CHECKER), &evidence),
        Err(OWNER_UNVERIFIED)
    );
    for (field, value) in [
        ("nextCheckerRevision", ORIGINAL_EVENT_CHECKER),
        ("checkerRevision", SITE_REVIEW_CHECKER),
        ("bookTemplateRevision", "v2.0.8"),
    ] {
        let mut wrong = evidence.clone();
        wrong.insert(field, value);
        assert_eq!(next_policy_upgrade(None, &wrong), Err(OWNER_UNVERIFIED));
    }
}

#[test]
fn publication_books_update_requires_official_blobs_and_preserves_topic_files() {
    use super::book_template::{self, FILEMAP};

    let manifest = "template-manifest.json";
    let test = "tools/tests/test_template.py";
    let added = "tools/tests/viz_server_hub.mjs";
    let target = crate::provisioning::TARGET_LEAN;
    let solution = "lean/proofs/proposition/Solution.lean";
    let verifier = "lean/engineering/paper_workflows.py";
    let tree = |files: &[(&str, &str)]| {
        json!({ "truncated": false, "tree": files.iter().map(|(path, oid)| {
            json!({"path": path, "type": "blob", "mode": "100644", "sha": oid})
        }).collect::<Vec<_>>() })
    };
    let official_base = tree(&[(manifest, BASE), (test, BASE), (FILEMAP, BASE)]);
    let official_release = tree(&[
        (manifest, HEAD),
        (test, HEAD),
        (FILEMAP, HEAD),
        (added, HEAD),
    ]);
    let manifest_bytes = |version, files| {
        serde_json::to_vec(&json!({
            "schema": "trureturing-books.template-manifest.v1",
            "template": "trureturing-books-template", "version": version, "files": files
        }))
        .unwrap()
    };
    let old_manifest = manifest_bytes("2.0.0", json!({test: BASE}));
    let new_manifest = manifest_bytes("2.0.8", json!({test: HEAD, added: HEAD}));
    assert!(book_template::manifest_delta(&old_manifest, &new_manifest, true).is_ok());
    assert!(book_template::manifest_delta(&old_manifest, &new_manifest, false).is_err());
    let mixed_manifest = manifest_bytes("2.0.8", json!({test: HEAD, added: HEAD, target: HEAD}));
    assert!(book_template::manifest_delta(&old_manifest, &mixed_manifest, true).is_err());
    let frozen = [
        (TARGET_REGISTRY, BASE),
        (target, BASE),
        (solution, BASE),
        (verifier, BASE),
        (PROOF_WORKFLOW, BASE),
        (PUBLISH_WORKFLOW, BASE),
    ];
    let mut before = vec![(manifest, BASE), (test, BASE), (FILEMAP, LATER_HEAD)];
    before.extend(frozen);
    let mut after = vec![
        (manifest, HEAD),
        (test, HEAD),
        (FILEMAP, BASE),
        (added, HEAD),
    ];
    after.extend(frozen);
    let verify = |checker, before: &[(&str, &str)], after: &[(&str, &str)], filemaps| {
        book_template::verify(
            checker,
            &tree(before),
            &tree(after),
            &official_base,
            &official_release,
            filemaps,
        )
    };
    let publication = policy::Checker::Publication;
    assert!(verify(publication, &before, &after, true).is_ok());
    assert!(verify(publication, &before, &after, false).is_err());
    assert!(verify(policy::Checker::OriginalEvent, &before, &after, true).is_err());
    assert!(verify(policy::Checker::ReleaseCache, &before, &after, true).is_err());

    for (i, &(path, oid)) in after.iter().enumerate().filter(|(_, (p, _))| *p != FILEMAP) {
        let mut tampered = after.clone();
        tampered[i] = (path, if oid == HEAD { BASE } else { HEAD });
        assert!(
            verify(publication, &before, &tampered, true).is_err(),
            "{path}"
        );
        tampered.remove(i);
        assert!(
            verify(publication, &before, &tampered, true).is_err(),
            "{path}"
        );
    }
    let mut unrelated = after.clone();
    unrelated.push(("tools/tests/unregistered.mjs", HEAD));
    assert!(verify(publication, &before, &unrelated, true).is_err());
    let mut unsigned = official_release.clone();
    unsigned["tree"].as_array_mut().unwrap().pop();
    assert!(book_template::verify(
        publication,
        &tree(&before),
        &tree(&after),
        &official_base,
        &unsigned,
        true
    )
    .is_err());

    let mut wrong_mode = tree(&after);
    wrong_mode["tree"][3]["mode"] = json!("100755");
    assert!(book_template::verify(
        publication,
        &tree(&before),
        &wrong_mode,
        &official_base,
        &official_release,
        true
    )
    .is_err());
}

#[test]
fn publication_filemap_only_reproduces_the_generated_topic_bindings() {
    let official = br#"{
  "schema_version": 2,
  "status": "active",
  "files": [
    {"path":"tools/tests/test_template.py","owner":"official"}
  ]
}"#;
    let expected = r#"{
  "schema_version": 2,
  "status": "active",
  "files": [
    {"path": "lean/preparation/portal-publication/README.md", "owner": "verification", "surface": "product", "cost": "unmeasured", "edges": [{"kind": "runtime-input", "to": "file:.github/workflows/paper-proof.yml"}, {"kind": "test-execution", "to": "test:tbook"}], "verification": {"role": "data", "roots": []}},
    {"path": "lean/preparation/portal-publication/Target.lean", "owner": "verification", "surface": "product", "cost": "unmeasured", "edges": [{"kind": "runtime-input", "to": "file:.github/workflows/paper-proof.yml"}, {"kind": "test-execution", "to": "test:tbook"}], "verification": {"role": "data", "roots": []}},
    {"path": "lean/targets/proposition/Target.lean", "owner": "verification", "surface": "product", "cost": "unmeasured", "edges": [{"kind": "runtime-input", "to": "file:.github/workflows/paper-proof.yml"}, {"kind": "test-execution", "to": "test:tbook"}], "verification": {"role": "data", "roots": []}},
    {"path":"tools/tests/test_template.py","owner":"official"}
  ]
}"#;
    assert!(book_template::publication_filemap(
        official,
        expected.as_bytes()
    ));
    assert!(!book_template::publication_filemap(official, official));
    for (before, after) in [
        ("\"owner\":\"official\"", "\"owner\":\"topic-override\""),
        (
            crate::provisioning::TARGET_LEAN,
            "lean/targets/unregistered/Target.lean",
        ),
        ("test:tbook", "test:unregistered"),
    ] {
        let altered = expected.replace(before, after);
        assert_ne!(altered, expected);
        assert!(!book_template::publication_filemap(
            official,
            altered.as_bytes()
        ));
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn official_books_snapshots_issue_a_publication_receipt_and_preserve_proof_history() {
    use super::book_template::FILEMAP;
    use crate::provisioning::{PAPER_POLICIES, PUBLICATION_CHECKER, TARGET_LEAN};

    const MAINTAINER: u64 = 345;
    const OLD: &str = "e03076b6f45a84ff450898a27cf72d248ec920d0";
    const NEWER: &str = "6207b30837c04b8cf1555313618c19a2f1a37f23";
    const MIDDLE: &str = "66f95f16555b4a8e601fdc4d3c88c963874f4efe";
    const OVERLAY: &str = "c88363c2561bb759588bdab91cd9ac820066d037";
    const RELEASE: &str = "2fd781f518476bd1f5fe889368fb2ffba5e28f78";
    const OLD_TREE: &str = "aaa010296b1de3b0b3ad505ee0bd73842842383b";
    const NEWER_TREE: &str = "4493d7ef84687dbc9c69874e01e8ddc3ab900245";
    const OVERLAY_TREE: &str = "238ac15145eed2b8c9db8cc7a783182915f50658";
    const RELEASE_TREE: &str = "6e96af2fc309b2854d54fd322d466dff0cd2e047";
    const OLD_MAP: &str = "e35d33fec77e47e515168d0b8f866c776684f0db";
    const NEWER_MAP: &str = "b6481d17edeec31be411b0dd8ea96610b5f8532d";
    const RELEASE_MAP: &str = "a233ebdb85e8e7d2836ee9f74855283a11dbb39d";
    const OLD_MANIFEST: &str = "7133094b6e22faddf08d5f03c9f5beb9a644023b";
    const NEW_MANIFEST: &str = "d9ecaab792750e757628af663f85aa8fe3d13696";
    const LOCAL_OVERRIDE: &str = "tools/ci/plan.py";
    const VERIFIER: &str = "lean/engineering/paper_workflows.py";
    const BOUNDARY: &str = ".chrono-harness/verification/publication_boundary.rs";
    const ADDED: &str = "tools/tests/viz_server_hub.mjs";
    const OLD_BOUNDARY: &str = "6a28d5707d88d7849f023713d2b6cb5ad7b79abb";
    const NEWER_BOUNDARY: &str = "cbab86b8a949b7fa33a6b91aa40ace48cf3773fd";
    const RELEASE_BOUNDARY: &str = "4c32b44fb0b6061115184e5ed262ac093c53a339";
    const MAINTENANCE_MERGE: &str = "3333333333333333333333333333333333333333";
    const PROOF_MERGE: &str = "4444444444444444444444444444444444444444";
    let release_cache = PAPER_POLICIES
        .iter()
        .find(|paper| paper.migration == Some(policy::Checker::ReleaseCache))
        .unwrap()
        .checker;
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Case {
        Publication,
        RequestLimit,
        ForkArtifact,
        Spliced,
        Detached,
        Reversed,
        WrongContinuation,
        UnknownRef,
        WrongTree,
        WrongMode,
        ChangedPin,
        ReleaseCache,
        SiteReview,
        OriginalEvent,
        OriginalEventRepair,
        OriginalEventWrongWorkflow,
        ProofAfterMaintenance,
    }
    use Case::*;

    let fixture = fork_fixture();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let app = receipt_app(&receipt_settings(), &origin).await;
    let stage = Arc::new(Mutex::new(Publication));
    let official_reads = Arc::new(Mutex::new(Vec::new()));
    let mut registry = fixture["registry"].clone();
    registry["harness_revision"] = json!(PUBLICATION_CHECKER);
    let mut proof_identity = original_identity();
    proof_identity["base"] = json!(MAINTENANCE_MERGE);
    proof_identity["head"] = json!(LATER_HEAD);
    proof_identity["harness_revision"] = json!(PUBLICATION_CHECKER);
    let (mut plan, receipt) = proof_documents(&fixture, "proved", proof_identity);
    plan["shards"][0]["upstream_mode"] = json!("disabled");
    let proof_bytes = proof_zip(&plan, &receipt, b"original kernel result");
    let mut maintenance_identity = original_identity();
    maintenance_identity["harness_revision"] = json!(PUBLICATION_CHECKER);
    maintenance_identity["pull_request"] = json!(3);
    maintenance_identity["contributor_id"] = json!(MAINTAINER);
    let maintenance_bytes = upgrade_archive(&fixture, maintenance_identity.clone());

    // Reduced trees and FILEMAP bytes capture the Dencil manifest and boundary
    // differences. MIDDLE shares a tree with NEWER to exercise the tree cache.
    // RELEASE is the local Books v2.0.8 asset candidate.
    let tree = |id, manifest, boundary, filemap, added| {
        let mut files = vec![
            ("template-manifest.json", manifest),
            ("template.toml", if added { HEAD } else { BASE }),
            (BOUNDARY, boundary),
            (FILEMAP, filemap),
        ];
        if added {
            files.push((ADDED, "4ea37522be130003093d1d1e609c0be1d1e02247"));
        }
        json!({"sha":id, "truncated":false, "tree":files.into_iter().map(|(path, sha)| {
            json!({"path":path,"type":"blob","mode":"100644","sha":sha})
        }).collect::<Vec<_>>()})
    };
    let mut old_tree = tree(OLD_TREE, OLD_MANIFEST, OLD_BOUNDARY, OLD_MAP, false);
    old_tree["tree"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":LOCAL_OVERRIDE,"type":"blob","mode":"100644","sha":OLD}));
    let mut newer_tree = tree(NEWER_TREE, OLD_MANIFEST, NEWER_BOUNDARY, NEWER_MAP, false);
    newer_tree["tree"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":LOCAL_OVERRIDE,"type":"blob","mode":"100644","sha":OLD}));
    let mut overlay_tree = newer_tree.clone();
    overlay_tree["tree"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":"other-official-file","type":"blob","mode":"100644","sha":OVERLAY}));
    let mut release_tree = tree(
        RELEASE_TREE,
        NEW_MANIFEST,
        RELEASE_BOUNDARY,
        RELEASE_MAP,
        true,
    );
    release_tree["tree"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path":LOCAL_OVERRIDE,"type":"blob","mode":"100644","sha":OLD}));
    let topic_tree = |official: &Value, filemap| {
        let mut installed = official.clone();
        installed["tree"][3]["sha"] = json!(filemap);
        installed["tree"].as_array_mut().unwrap().extend(
            [
                TARGET_LEAN,
                TARGET_REGISTRY,
                PROOF_WORKFLOW,
                PUBLISH_WORKFLOW,
                VERIFIER,
            ]
            .map(|path| json!({"path":path,"type":"blob","mode":"100644","sha":BASE})),
        );
        installed
    };
    let installed_base = topic_tree(&old_tree, BASE);
    let installed_head = topic_tree(&release_tree, HEAD);
    let map = |test: &str| {
        format!(
            r#"{{"schema_version":2,"status":"active","files": [
    {{"path": "lean/targets.json", "edges": ["{test}"]}}
  ]}}"#
        )
    };
    let maps = [
        map("test:tbook"),
        map("test:paper-policy-tests"),
        map("test:harness-projections"),
    ];
    let project = |raw: &str| {
        provisioning::register_publication(raw.as_bytes(), true)
            .unwrap()
            .unwrap()
    };
    let installed_maps = [project(&maps[0]), project(&maps[1]), project(&maps[2])];
    let old_page = json!({"oid":OLD,"tree":{"oid":OLD_TREE},"file":{"object":{"__typename":"Blob","oid":OLD_MANIFEST}},"parents":{"nodes":[]}});
    let commit = |oid: &str, tree: &str, manifest: &str, parent: Value| {
        json!({
            "oid":oid, "tree":{"oid":tree}, "file":{"object":{"__typename":"Blob","oid":manifest}},
            "parents":{"nodes":[parent]}
        })
    };
    let history_page = |boundary, release_first: bool| {
        let page = if release_first {
            let prior = commit(OVERLAY, OVERLAY_TREE, OLD_MANIFEST, boundary);
            let prior = commit(MIDDLE, NEWER_TREE, OLD_MANIFEST, prior);
            commit(
                RELEASE,
                RELEASE_TREE,
                NEW_MANIFEST,
                commit(NEWER, NEWER_TREE, OLD_MANIFEST, prior),
            )
        } else {
            commit(
                NEWER,
                NEWER_TREE,
                OLD_MANIFEST,
                commit(
                    OLD,
                    OLD_TREE,
                    OLD_MANIFEST,
                    commit(RELEASE, RELEASE_TREE, NEW_MANIFEST, boundary),
                ),
            )
        };
        (0..if release_first { 4 } else { 5 }).fold(
            page,
            |tail, n| json!({"oid":format!("{n:040x}"),"file":null,"parents":{"nodes":[tail]}}),
        )
    };
    let main_page = history_page(json!({"oid":OLD}), true);
    let detached_page = history_page(json!({"oid":BASE}), true);
    let reversed_page = history_page(json!({"oid":BASE}), false);
    let limit_main = history_page(json!({"oid":format!("{:040x}", 1000)}), true);
    let repair_page = commit(RELEASE, RELEASE_TREE, OLD_MANIFEST, json!({"oid":OLD}));
    let limit_page = move |rev: &str| {
        let first = u64::from_str_radix(rev, 16).unwrap();
        (first..first + 8)
            .rev()
            .fold(json!({"oid":format!("{:040x}", first + 8)}), |parent, n| {
                commit(&format!("{n:040x}"), NEWER_TREE, OLD_MANIFEST, parent)
            })
    };

    let provider = Router::new().fallback({
        let (stage, official_reads, origin) = (stage.clone(), official_reads.clone(), origin.clone());
        move |request: axum::extract::Request| {
            let (stage, official_reads, origin) = (*stage.lock().unwrap(), official_reads.clone(), origin.clone());
            let (fixture, registry, old_tree, newer_tree, overlay_tree, release_tree, installed_base, installed_head) = (
                fixture.clone(), registry.clone(), old_tree.clone(), newer_tree.clone(), overlay_tree.clone(), release_tree.clone(),
                installed_base.clone(), installed_head.clone(),
            );
            let (old_page, main_page, detached_page, reversed_page, limit_main, repair_page, maps, installed_maps) = (
                old_page.clone(), main_page.clone(), detached_page.clone(), reversed_page.clone(), limit_main.clone(), repair_page.clone(), maps.clone(), installed_maps.clone(),
            );
            let (maintenance_bytes, proof_bytes) = (maintenance_bytes.clone(), proof_bytes.clone());
            async move {
                let path = request.uri().path();
                let revision = request.uri().query().and_then(|q| q.strip_prefix("ref="));
                if path == "/app/installations/20/access_tokens" {
                    return (StatusCode::CREATED, Json(json!({"token":"read-token"}))).into_response();
                }
                let proof = stage == ProofAfterMaintenance;
                let repair = matches!(stage, OriginalEventRepair | OriginalEventWrongWorkflow);
                let original = stage == OriginalEvent || repair;
                let record = |read: String| {
                    let mut reads = official_reads.lock().unwrap();
                    reads.push(read);
                    assert!(stage != RequestLimit || reads.len() <= 24, "unexpected request after budget exhaustion");
                };
                let (run_id, number, base, head, bytes) = if proof {
                    (LATER_RUN, 4, MAINTENANCE_MERGE, LATER_HEAD, proof_bytes)
                } else {
                    (RUN, 3, BASE, HEAD, maintenance_bytes)
                };
                if path == "/blob" {
                    assert!(request.headers().get("authorization").is_none());
                    return bytes.into_response();
                }
                assert_eq!(request.headers()["authorization"], "Bearer read-token");
                if path == "/graphql" {
                    assert_eq!(request.method(), "POST");
                    let input: Value = serde_json::from_slice(&to_bytes(request.into_body(), 8192).await.unwrap()).unwrap();
                    if let Some(suite) = input["variables"]["suite"].as_str() {
                        let mut source = fixture["source"].clone();
                        let node = &mut source["data"]["node"];
                        if proof {
                            node["id"] = json!(LATER_SUITE);
                            node["workflowRun"]["id"] = json!(LATER_NODE);
                        }
                        assert_eq!(node["id"], suite);
                        node["commit"]["oid"] = json!(head);
                        node["workflowRun"]["databaseId"] = json!(run_id);
                        node["workflowRun"]["event"] = json!("pull_request_target");
                        node["workflowRun"]["workflow"]["resourcePath"] =
                            json!(format!("/{SLUG}/actions/workflows/paper-proof.yml"));
                        node["workflowRun"]["file"] = json!({
                            "path":PROOF_WORKFLOW, "repositoryName":SLUG.split_once('/').unwrap().1,
                            "repositoryFileUrl":format!("https://github.com/{SLUG}/blob/{base}/{PROOF_WORKFLOW}")
                        });
                        return Json(source).into_response();
                    }
                    let query = input["query"].as_str().unwrap();
                    assert_eq!(query.matches("parents(first:1)").count(), 8);
                    assert!(query.contains(r#"repository(owner:"the-omega-institute",name:"lean4human-prover-template")"#));
                    let rev = input["variables"]["rev"].as_str().unwrap();
                    record(format!("graphql:{rev}"));
                    let object = match (stage, rev) {
                        (Reversed, MAIN_REF) => reversed_page,
                        (Detached, MAIN_REF) => detached_page,
                        (UnknownRef, MAIN_REF) => Value::Null,
                        (RequestLimit, MAIN_REF) => limit_main,
                        (RequestLimit, rev) => limit_page(rev),
                        (OriginalEventRepair | OriginalEventWrongWorkflow, MAIN_REF) => repair_page,
                        (_, MAIN_REF) => main_page,
                        (WrongContinuation, OLD) => json!({"oid":NEWER}),
                        (_, OLD) => old_page,
                        (Detached | Reversed, BASE) => json!({"oid":BASE,"file":null,"parents":{"nodes":[]}}),
                        _ => panic!("unexpected official revision {rev}"),
                    };
                    return Json(json!({"data":{"repository":{"object":object}}})).into_response();
                }
                assert_eq!(request.method(), "GET");
                if let Some(relative) = path.strip_prefix(&format!("/repos/{SOURCE}/")) {
                    record(relative.to_owned());
                    if let Some(id) = relative.strip_prefix("git/trees/") {
                        assert_eq!(request.uri().query(), Some("recursive=1"));
                        let mut value = match id {
                            OLD_TREE => old_tree,
                            NEWER_TREE => newer_tree,
                            OVERLAY_TREE => overlay_tree,
                            RELEASE_TREE if repair => {
                                let mut snapshot = installed_base;
                                snapshot["tree"].as_array_mut().unwrap().iter_mut().for_each(|entry| {
                                    if entry["path"] == VERIFIER || (stage == OriginalEventWrongWorkflow && entry["path"] == PUBLISH_WORKFLOW) {
                                        entry["sha"] = json!(RELEASE);
                                    }
                                });
                                snapshot
                            }
                            RELEASE_TREE => release_tree,
                            _ => panic!("unexpected tree {id}"),
                        };
                        value["sha"] = json!(if stage == WrongTree && id == RELEASE_TREE { OLD_TREE } else { id });
                        return Json(value).into_response();
                    }
                    let blob = relative.strip_prefix("git/blobs/").expect("official FILEMAP must be read by blob OID");
                    assert_eq!(request.uri().query(), None);
                    assert_eq!(request.headers()["accept"], "application/vnd.github.raw+json");
                    return maps[match blob {
                        OLD_MAP => 0, NEWER_MAP => 1, RELEASE_MAP => 2,
                        _ => panic!("unexpected official FILEMAP blob {blob}"),
                    }].clone().into_response();
                }
                let prefix = format!("/repos/{SLUG}");
                let relative = path.strip_prefix(&prefix)
                    .or_else(|| path.strip_prefix(&format!("/repositories/{REPOSITORY}")))
                    .unwrap();
                let mut pull = fixture["fork"]["pull"].clone();
                pull["number"] = json!(number);
                if !proof {
                    pull["id"] = json!(pull["id"].as_u64().unwrap() - 1);
                    pull["user"]["id"] = json!(MAINTAINER);
                }
                pull["base"]["sha"] = json!(base);
                pull["head"]["sha"] = json!(head);
                pull["head"]["repo"]["id"] = json!(REPOSITORY);
                let value = match relative {
                    "" => json!({"id":REPOSITORY,"full_name":SLUG,"default_branch":"main","private":false}),
                    "/branches/main" => json!({"name":"main","protected":true,"commit":{"sha":base}}),
                    "/activity" => json!([{"ref":MAIN_REF,"before":OLD,"after":base,"timestamp":"2026-12-01T23:39:00Z"}]),
                    rel if rel == format!("/pulls/{number}") => pull,
                    rel if rel == format!("/actions/runs/{run_id}/attempts/1") => {
                        let mut run = fixture["attempt"].clone();
                        run["id"] = json!(run_id);
                        if proof {
                            run["node_id"] = json!(LATER_NODE);
                            run["check_suite_node_id"] = json!(LATER_SUITE);
                        }
                        run["head_sha"] = json!(head);
                        run["head_repository"]["id"] = json!(REPOSITORY);
                        run["path"] = json!(PROOF_WORKFLOW);
                        run["event"] = json!("pull_request_target");
                        run["created_at"] = json!("2026-12-01T23:40:00Z");
                        run
                    }
                    rel if rel == format!("/actions/runs/{run_id}/attempts/1/jobs") => {
                        let mut job = fixture["jobs"]["jobs"][0].clone();
                        job["run_id"] = json!(run_id);
                        job["head_sha"] = json!(head);
                        job["name"] = json!("Paper contribution checks");
                        job["steps"][0]["name"] = json!("Preserve actual inputs and receipts");
                        job["steps"][0]["number"] = json!(18);
                        job["steps"].as_array_mut().unwrap().extend([
                            json!({"number":16,"name":"Check the exact proof in the offline sandbox","conclusion":if proof {"success"} else {"skipped"}}),
                            json!({"number":17,"name":"Extract target statements for maintenance validation","conclusion":"success"}),
                        ]);
                        json!({"total_count":1,"jobs":[job]})
                    }
                    rel if rel == format!("/actions/runs/{run_id}/artifacts") => {
                        let mut artifact = artifact_metadata(fixture["artifact"].clone(), &bytes);
                        artifact["name"] = json!(format!("paper-proof-{number}-1"));
                        artifact["workflow_run"]["id"] = json!(run_id);
                        artifact["workflow_run"]["head_sha"] = json!(head);
                        if stage != ForkArtifact {
                            artifact["workflow_run"]["head_repository_id"] = json!(REPOSITORY);
                        }
                        json!({"total_count":1,"artifacts":[artifact]})
                    }
                    rel if rel == format!("/actions/artifacts/{ARTIFACT}/zip") =>
                        return (StatusCode::FOUND, [("location", format!("{origin}blob"))]).into_response(),
                    rel if rel == format!("/compare/{BASE}...{HEAD}") =>
                        json!({"base_commit":{"sha":BASE},"merge_base_commit":{"sha":BASE},"files":[]}),
                    rel if rel == format!("/compare/{BASE}...{PROOF_MERGE}") =>
                        json!({"merge_base_commit":{"sha":BASE},"total_commits":4,"commits":[
                            {"sha":HEAD,"parents":[{"sha":BASE}]},
                            {"sha":MAINTENANCE_MERGE,"parents":[{"sha":BASE},{"sha":HEAD}]},
                            {"sha":LATER_HEAD,"parents":[{"sha":MAINTENANCE_MERGE}]},
                            {"sha":PROOF_MERGE,"parents":[{"sha":MAINTENANCE_MERGE},{"sha":LATER_HEAD}]}
                        ]}),
                    rel if rel == format!("/commits/{MAINTENANCE_MERGE}/pulls") || rel == format!("/commits/{PROOF_MERGE}/pulls") => {
                        let maintenance = rel.contains(MAINTENANCE_MERGE);
                        pull["number"] = json!(if maintenance {3} else {4});
                        if maintenance {
                            pull["id"] = json!(pull["id"].as_u64().unwrap() - 1);
                            pull["user"]["id"] = json!(MAINTAINER);
                        }
                        pull["base"]["sha"] = json!(if maintenance {BASE} else {MAINTENANCE_MERGE});
                        pull["head"]["sha"] = json!(if maintenance {HEAD} else {LATER_HEAD});
                        pull["state"] = json!("closed");
                        pull["merged_at"] = json!("2026-12-01T23:38:00Z");
                        pull["merge_commit_sha"] = json!(if maintenance {MAINTENANCE_MERGE} else {PROOF_MERGE});
                        json!([pull])
                    }
                    rel if rel == format!("/git/trees/{HEAD}") || rel == format!("/git/trees/{BASE}") => {
                        let head_tree = rel.ends_with(HEAD);
                        let mut installed = if head_tree && !repair { installed_head } else { installed_base };
                        if original {
                            let leaves = installed["tree"].as_array_mut().unwrap();
                            leaves.retain(|entry| ![BOUNDARY, FILEMAP, ADDED].iter().any(|path| entry["path"] == *path));
                            for entry in leaves {
                                if entry["path"] == LOCAL_OVERRIDE {
                                    entry["sha"] = json!(BASE);
                                }
                                if repair && head_tree && entry["path"] == VERIFIER {
                                    entry["sha"] = json!(RELEASE);
                                }
                            }
                        }
                        if stage == WrongMode && rel.ends_with(HEAD) {
                            installed["tree"][2]["mode"] = json!("100755");
                        }
                        installed
                    },
                    rel if rel == format!("/contents/{PROOF_WORKFLOW}") => {
                        assert_eq!(revision, Some(base));
                        return include_str!("fixtures/mathesis/publication-paper-proof.yml").into_response();
                    }
                    rel if rel == format!("/contents/{PUBLISH_WORKFLOW}") => {
                        assert_eq!(revision, Some(BASE));
                        return include_str!("fixtures/mathesis/publication-paper-publish.yml").into_response();
                    }
                    rel if rel == format!("/contents/{TARGET_REGISTRY}") => {
                        let mut value = registry;
                        let checker = match stage {
                            ChangedPin if revision == Some(HEAD) => release_cache,
                            ReleaseCache => release_cache,
                            SiteReview => SITE_REVIEW_CHECKER,
                            OriginalEvent | OriginalEventRepair | OriginalEventWrongWorkflow => ORIGINAL_EVENT_CHECKER,
                            _ => PUBLICATION_CHECKER,
                        };
                        value["harness_revision"] = json!(checker);
                        value
                    }
                    rel if rel == format!("/contents/{FILEMAP}") =>
                        return installed_maps[match revision {
                            Some(BASE) => usize::from(stage == Spliced), Some(HEAD) => 2,
                            _ => panic!("topic FILEMAP requires an immutable commit"),
                        }].clone().into_response(),
                    "/contents/template.toml" => return format!("[template]\nversion = \"{}\"\n",
                        if repair || revision == Some(BASE) {"2.0.0"} else {"2.0.8"}
                    ).into_response(),
                    "/contents/template-manifest.json" => json!({
                        "schema":"trureturing-books.template-manifest.v1","template":"trureturing-books-template",
                        "version":if repair || revision == Some(BASE) {"2.0.0"} else {"2.0.8"},
                        "files":{}
                    }),
                    _ => panic!("unexpected provider path {path}"),
                };
                Json(value).into_response()
            }
        }
    });
    let (stop, shutdown) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, provider)
            .with_graceful_shutdown(async { shutdown.await.unwrap() })
            .await
            .unwrap();
    });

    let access = app
        .problem_provisioner
        .proof_access("20", REPOSITORY)
        .await
        .unwrap();
    app.store
        .db
        .collection("proofProblems")
        .insert_one(registration_document())
        .await
        .unwrap();
    let binding = registration();
    let maintenance = attempt(&binding);
    let run = maintenance.fetch_run(&access).await.unwrap();
    let inbox = app.store.proof_attempts().await.unwrap();
    *stage.lock().unwrap() = ForkArtifact;
    assert_eq!(
        maintenance.verify_receipt(&app, &access, &run).await.err(),
        Some("artifact_binding_mismatch")
    );
    assert!(official_reads.lock().unwrap().is_empty());

    *stage.lock().unwrap() = RequestLimit;
    let exhausted = process(&app, &maintenance, None).await.unwrap();
    assert_eq!(
        (exhausted.status, exhausted.reason),
        (
            "unverified",
            Some("managed_template_source_request_limit_exceeded")
        )
    );
    let reads = std::mem::take(&mut *official_reads.lock().unwrap());
    assert_eq!(reads.len(), 24);
    assert_eq!(
        reads
            .iter()
            .filter(|read| read.starts_with("graphql:"))
            .count(),
        19
    );
    assert_eq!(
        reads
            .iter()
            .filter(|read| read.starts_with("git/trees/"))
            .count(),
        3
    );
    assert_eq!(
        reads
            .iter()
            .filter(|read| read.starts_with("git/blobs/"))
            .count(),
        2
    );
    let saved = inbox
        .find_one(doc! {"_id": maintenance.key()})
        .await
        .unwrap()
        .unwrap();
    assert!(!saved.contains_key("verifiedReceipt"));
    let reason = saved.get_str("receiptReason").unwrap();
    assert_eq!(Some(reason), exhausted.reason);
    assert!(!retryable(reason));

    *stage.lock().unwrap() = Publication;
    let outcome = process(&app, &maintenance, None).await.unwrap();
    assert_eq!((outcome.status, outcome.reason), (POLICY_UPGRADE, None));
    let archived = inbox
        .find_one(doc! {"_id": maintenance.key()})
        .await
        .unwrap()
        .unwrap();
    let citation = archived
        .get_document("verifiedReceipt")
        .unwrap()
        .get_document("citation")
        .unwrap();
    assert_eq!(citation.get_str("verdict").unwrap(), POLICY_UPGRADE);
    let evidence = citation.get_document("receiptEvidence").unwrap();
    assert_eq!(
        evidence.get_str("checkerRevision").unwrap(),
        PUBLICATION_CHECKER
    );
    assert_eq!(
        evidence.get_str("nextCheckerRevision").unwrap(),
        PUBLICATION_CHECKER
    );
    assert_eq!(evidence.get_str("bookTemplateRevision").unwrap(), RELEASE);
    assert_eq!(
        std::mem::take(&mut *official_reads.lock().unwrap()),
        [
            format!("graphql:{MAIN_REF}"),
            format!("git/trees/{RELEASE_TREE}"),
            format!("git/blobs/{RELEASE_MAP}"),
            format!("git/trees/{NEWER_TREE}"),
            format!("git/blobs/{NEWER_MAP}"),
            format!("git/trees/{OVERLAY_TREE}"),
            format!("graphql:{OLD}"),
            format!("git/trees/{OLD_TREE}"),
            format!("git/blobs/{OLD_MAP}"),
        ]
    );
    for negative in [
        Spliced,
        Detached,
        Reversed,
        WrongContinuation,
        UnknownRef,
        WrongTree,
        WrongMode,
    ] {
        *stage.lock().unwrap() = negative;
        assert_eq!(
            maintenance.verify_receipt(&app, &access, &run).await.err(),
            Some("invalid_managed_template_update"),
            "{negative:?}"
        );
    }
    for (negative, checker) in [
        (ChangedPin, PUBLICATION_CHECKER),
        (ReleaseCache, release_cache),
        (SiteReview, SITE_REVIEW_CHECKER),
    ] {
        *stage.lock().unwrap() = negative;
        let mut identity = maintenance_identity.clone();
        identity["harness_revision"] = json!(checker);
        let identity: Identity = serde_json::from_value(identity).unwrap();
        assert_eq!(
            maintenance
                .check_policy_change(&app, &access, &identity)
                .await,
            Err(INVALID_UPGRADE)
        );
    }

    let mut identity = maintenance_identity;
    identity["harness_revision"] = json!(ORIGINAL_EVENT_CHECKER);
    let identity = serde_json::from_value(identity).unwrap();
    for original in [OriginalEvent, OriginalEventRepair] {
        *stage.lock().unwrap() = original;
        assert_eq!(
            maintenance
                .check_policy_change(&app, &access, &identity)
                .await,
            Ok((
                ORIGINAL_EVENT_CHECKER,
                Some(MaintenanceSource::BookTemplate(RELEASE.to_owned())),
                None,
            )),
            "{original:?}"
        );
    }
    *stage.lock().unwrap() = OriginalEventWrongWorkflow;
    assert_eq!(
        maintenance
            .check_policy_change(&app, &access, &identity)
            .await,
        Err("invalid_managed_template_update")
    );

    *stage.lock().unwrap() = ProofAfterMaintenance;
    let proof = Attempt {
        run: LATER_RUN,
        ..attempt(&binding)
    };
    let outcome = process(&app, &proof, None).await.unwrap();
    assert_eq!((outcome.status, outcome.reason), ("proved", None));
    let archived = inbox
        .find_one(doc! {"_id": proof.key()})
        .await
        .unwrap()
        .unwrap();
    let solved = archived
        .get_document("verifiedReceipt")
        .unwrap()
        .get_document("citation")
        .unwrap();
    assert_eq!(solved.get_str("verdict").unwrap(), "proved");
    assert_eq!(solved.get_str("pullRequestNumber").unwrap(), "4");
    assert_eq!(
        solved
            .get_document("receiptEvidence")
            .unwrap()
            .get_str("workflowRevision")
            .unwrap(),
        MAINTENANCE_MERGE
    );
    let first = binding
        .first_solution(&access, SLUG, inbox, PROOF_MERGE, false, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.owner, "234");
    assert_eq!(first.number, 4);
    assert_eq!(first.head, LATER_HEAD);
    assert_eq!(first.merge, PROOF_MERGE);
    let key = doc! {"_id": maintenance.key()};
    let field = "verifiedReceipt.citation.receiptEvidence.bookTemplateRevision";
    for edit in [
        doc! {"$set":{"verifiedReceipt.citation.receiptEvidence.nextCheckerRevision":ORIGINAL_EVENT_CHECKER}},
        doc! {"$set":{"verifiedReceipt.citation.receiptEvidence.nextCheckerRevision":PUBLICATION_CHECKER, field:"v2.0.8"}},
        doc! {"$unset":{field:""}},
    ] {
        inbox.update_one(key.clone(), edit).await.unwrap();
        assert_eq!(
            binding
                .first_solution(&access, SLUG, inbox, PROOF_MERGE, false, None)
                .await
                .err(),
            Some(OWNER_UNVERIFIED)
        );
    }
    stop.send(()).unwrap();
    server.await.unwrap();
    app.store.db.drop().await.unwrap();
}
