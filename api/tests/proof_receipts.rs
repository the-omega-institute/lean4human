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
            &proof_zip(plan, receipt, b"original kernel result"),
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
            check_archive(&attempt, &run, pull, registry(), &archive)
                .unwrap()
                .1
                .as_str(),
            verdict
        );
    }
    let wrong_log = archive(&fixture, "proved", b"wrong kernel result");
    assert_eq!(
        check_archive(&attempt, &run, pull, registry(), &wrong_log).err(),
        Some("receipt_evidence_mismatch")
    );
    let mut wrong_environment = fixture.clone();
    wrong_environment["registry"]["environment"]["lean_toolchain"] = json!("other");
    let wrong_environment = archive(&wrong_environment, "proved", b"original kernel result");
    assert_eq!(
        check_archive(&attempt, &run, pull, registry(), &wrong_environment).err(),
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
        assert!(check_upgrade_archive(&attempt, &run, None, &registry, &bytes).is_ok());
        let mut fork_run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
        fork_run.path = run.path.clone();
        fork_run.event = run.event.clone();
        fork_run.head_repository.id += 1;
        assert_eq!(
            check_upgrade_archive(&attempt, &fork_run, None, &registry, &bytes).err(),
            Some(INVALID_UPGRADE)
        );
    }
}

#[test]
fn upgrade_archives_require_a_migratable_checker_in_both_sources() {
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
        check_upgrade_archive(&attempt, &run, None, &registry, &archive).err()
    };
    assert_eq!(check(CHECKER, ORIGINAL_EVENT_CHECKER), None);
    for revision in [
        "b8483ecf90939dddd5500b13a3a2fc55d423f7f0", // Staged publication
        SIX_HOUR_PROOF_CHECKER, // A verified destination with no outgoing migration
        "0000000000000000000000000000000000000000",
    ] {
        assert_eq!(check(revision, CHECKER), Some(INVALID_UPGRADE));
        assert_eq!(check(CHECKER, revision), Some(INVALID_UPGRADE));
    }
}

#[test]
fn fork_precheck_upgrade_follows_the_verified_topic_history() {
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
                    &receipt,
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
                check_archive(&attempt, &run, pull, registry, &bytes).err(),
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
    ] {
        assert!(retry(&saved, reason), "{reason}");
    }
    for reason in [
        read_status(StatusCode::FORBIDDEN, "github_unavailable"),
        read_status(StatusCode::GONE, "artifact_download_failed"),
        "workflow_source_unavailable",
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

fn signed_request(app: &App, event: &Value) -> Request<Body> {
    let body = event.to_string();
    let signature = hmac::sign(app.github_webhook_key.as_ref().unwrap(), body.as_bytes());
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
        ReceiptScenario::TemporaryFailures => InstallationUnavailable,
        ReceiptScenario::DeadlineBudget | ReceiptScenario::DeadlineExpiry => GraphqlGated,
        ReceiptScenario::MissingWebhook | ReceiptScenario::ArchivedRecovery => ExactFile,
    }));
    let graphql_gate = Arc::new(Semaphore::new(0));
    let installation_calls = Arc::new(AtomicUsize::new(0));
    let graphql_calls = Arc::new(AtomicUsize::new(0));
    let archive_requests = Arc::new(AtomicUsize::new(0));
    let set_provider = |state| *provider.lock().unwrap() = state;
    let routes = Router::new()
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
            get(move || async move { Json(run) }),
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
                        ExactFile if scenario == ReceiptScenario::MissingWebhook => {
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
            &format!("/repos/{SLUG}/contents/lean/targets.json"),
            get({
                let registry = fixture["registry"].clone();
                move |Query(query): Query<BTreeMap<String, String>>| async move {
                    assert_eq!(query["ref"], BASE);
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
    let delay_token = Arc::new(AtomicBool::new(false));
    let token_requested = Arc::new(tokio::sync::Notify::new());
    let release_token = Arc::new(tokio::sync::Notify::new());
    let routes = Router::new()
        .route("/app/installations/20/access_tokens", post({
            let delay = delay_token.clone();
            let requested = token_requested.clone();
            let release = release_token.clone();
            move |Json(body): Json<Value>| {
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
            let later_source = later["source"].clone();
            let current_attempt = current_attempt.clone();
            move |headers: HeaderMap, Json(body): Json<Value>| {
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
            move || async move {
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
        .route(&format!("/repos/{SLUG}/contents/lean/targets.json"), get({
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
            "outsider_update" => Some("read"),
            "unknown_permission" => Some("unexpected"),
            _ => None,
        };
        let should_close = matches!(
            scenario,
            "triage_update" | "no_permission_update" | "outsider_update"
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
        let provider = Router::new().fallback({
            let closed = closed.clone();
            let (posts, downloads, stale) = (posts.clone(), downloads.clone(), stale.clone());
            let regenerated = regenerated.clone();
            let (run, source, job, other_job, artifact, bytes, canonical, registry) = (
                run.clone(), source.clone(), job.clone(), other_job.clone(), artifact.clone(),
                bytes.clone(), canonical.clone(), fixture["registry"].clone(),
            );
            let blob = format!("{origin}blob");
            move |request: HttpRequest| async move {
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
                let relative = path.strip_prefix(&prefix).unwrap();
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
            .insert_one(registration_document())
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
        assert_eq!(process_pending(&app).await.unwrap(), 1, "{scenario}");
        let initial = inbox.find_one(key.clone()).await.unwrap().unwrap();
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
                    "unverified_first_merge" | "proof_during_policy_upgrade"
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
                for _ in 0..2 {
                    let mut request = signed_request(&app, &event);
                    request
                        .headers_mut()
                        .insert("x-github-event", "pull_request".parse().unwrap());
                    assert_eq!(
                        router(app.clone())
                            .await
                            .unwrap()
                            .oneshot(request)
                            .await
                            .unwrap()
                            .status(),
                        if unknown_permission {
                            StatusCode::SERVICE_UNAVAILABLE
                        } else {
                            StatusCode::NO_CONTENT
                        },
                        "{scenario} {action}"
                    );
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
    assert!(book_template::manifest_delta(&old_manifest, &official).is_ok());
    let mixed = manifest(
        json!({".github/workflows/ci.yml":"new","lean/targets/proposition/Target.lean":"unexpected"}),
    );
    assert!(book_template::manifest_delta(&old_manifest, &mixed).is_err());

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
        book_template::verify(ORIGINAL_EVENT_CHECKER, original, proposed, &base, &release)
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
    let verify = |base: Value, head: Value| {
        book_template::verify(ORIGINAL_EVENT_CHECKER, &base, &head, &release, &release)
    };
    let base = tree(&old, &current, &wrong);
    assert!(verify(base.clone(), tree(&current, &current, &wrong)).is_ok());
    assert!(verify(base.clone(), tree(&wrong, &current, &wrong)).is_err());
    assert!(verify(base.clone(), tree(&current, &current, &old)).is_err());
    assert!(verify(tree(&old, &old, &old), tree(&current, &old, &old)).is_err());
    assert!(verify(base.clone(), base).is_err());
}
