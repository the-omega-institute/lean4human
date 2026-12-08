use super::*;
use crate::papers::execution::{execute, run_due};
use crate::provisioning::tests as provider;
use mongodb::bson::{doc, DateTime, Document};
use provider::target_tests::STATEMENT;
use tokio::sync::Mutex as AsyncMutex;

const PAPERS: &str = "/api/v1/papers";
const OLD: &str = "L4H-20261201-235959-CDEF-AddZero";
const TITLE: &str = "Adding zero";

async fn setup() -> (App, MockServer, Arc<AsyncMutex<provider::Mock>>) {
    let github = Arc::new(AsyncMutex::new(provider::Mock::default()));
    let upstream = MockServer::start(
        Router::new().route("/keys", get(jwks)).fallback_service(
            Router::new()
                .fallback(provider::mock_github)
                .with_state(github.clone()),
        ),
    )
    .await;
    let mut env = mongo_settings();
    enable_proxy(&mut env);
    env.extend(provider::settings());
    let mut a = Application::new(defaults(), &env).await.unwrap();
    let state = Arc::get_mut(&mut a).unwrap();
    state
        .identity
        .test_key_url(upstream.url.join("keys").unwrap());
    state
        .problem_provisioner
        .set_test_origin(upstream.url.clone());
    (a, upstream, github)
}

fn point(locator: &str, statement: &str, kind: &str, target: Option<&str>) -> Value {
    let mut d = json!({"kind":kind,"reason":"Checked the result, prior work and its hypotheses.","searchEvidence":"Compared the catalogue and source bibliography."});
    if let Some(target) = target {
        d["target"] = json!(target);
    }
    json!({"locator":locator,"quote":statement,"statement":statement,"form":"proved-in-source","disposition":d})
}

fn inventory(statement: &str) -> Value {
    let id = ObjectId::new();
    let url = format!("https://paper.example/{id}/v1.pdf");
    let mut c = fixture(TITLE);
    c["statement"] = json!(statement);
    c["translations"]["zh"] =
        json!({"title":"自然数加零","statement":"给任意自然数加零仍等于原数。"});
    c["source"] = json!("Right identity of addition.");
    c["assumptions"] = json!("n is a natural number.");
    c["statementSlug"] = json!("AddingZeroPreservesN");
    c["targetRegistration"]["locator"] = json!("Theorem 1");
    c["targetRegistration"]["priorCredit"] =
        json!("The source uses the standard right identity for addition.");
    c["targetRegistration"]["value"] = json!({"en":"Computes the sum with a zero second summand.","zh":"给出第二个加数为零时的和。"});
    c["references"] =
        json!([{"citation":"Adding zero, fixed edition","url":url,"locator":"Theorem 1"}]);
    c["leanInputKind"] = json!("proposition");
    c["leanStatement"] = json!("∀ n : Nat, n + 0 = n");
    let mut create = point("Theorem 1", statement, "create", None);
    create["disposition"]["publication"] = c;
    create["disposition"]["proposal"] = review_evidence(statement)["proposal"].clone();
    json!({"title":TITLE, "paperIdentity":format!("https://paper.example/{id}"),"sourceUrl":url,
        "sourceSha256":mathesis_verifier::digest(&id.to_hex()),"points":[create,
        point("Corollary 2","The identity holds for n=1.","derived",Some("Theorem 1")),
        point("Lemma 3","The opposite identity holds.","local",Some(OLD)),
        point("Lemma 4","The source records a separate theorem.","external",Some("https://example.org/src/commit/123/Lemma"))]})
}

fn paper_ballot(task: &Value) -> Value {
    let checks:Vec<_>=task["paper"]["points"].as_array().unwrap().iter().map(|point|{
            let mut d=point["disposition"].clone();
            let object=d.as_object_mut().unwrap();
            object.remove("publication");
            object.remove("proposal");
            let mut check=json!({"locator":point["locator"],"faithful":true,"evidence":"Verified the scope and checked the cited pages.","disposition":d});
            if d["kind"]=="create"{
                let material=&point["reviewMaterial"];
                assert!(material["manuscript"].as_str().unwrap().contains(point["quote"].as_str().unwrap()));
                check["sourceDigest"]=material["sourceDigest"].clone();
                check["targetDigest"]=material["targetDigest"].clone();
                check["audit"]=review_evidence(point["quote"].as_str().unwrap())["audit"].clone();
            }
            check
        }).collect();
    json!({"paperId":task["paper"]["id"],"assignmentId":task["assignmentId"],
            "sourceSha256":task["paper"]["sourceSha256"],"complete":true,"coverage":"All four statements and the final appendix were examined.","checks":checks})
}

async fn verified(a: &App, submission: Value) -> ObjectId {
    let bad_excerpt = "This quotation is absent from the source.";
    let mut bad = submission.clone();
    bad["points"][0]["disposition"]["proposal"]["clauses"][0]["excerpt"] = json!(bad_excerpt);
    expect(a, M::POST, PAPERS, &agent("paper-author", None), bad, 400).await;
    let paper = expect(
        a,
        M::POST,
        PAPERS,
        &agent("paper-author", None),
        submission,
        200,
    )
    .await;
    let id = ObjectId::parse_str(paper["id"].as_str().unwrap()).unwrap();
    for (index, who) in ["reviewer-a", "reviewer-b", "reviewer-c"]
        .iter()
        .enumerate()
    {
        let h = agent(who, None);
        let task = expect(
            a,
            M::POST,
            "/api/v1/papers/review-task",
            &h,
            Value::Null,
            200,
        )
        .await;
        assert_eq!(task["paper"]["id"], id.to_hex());
        let report = paper_ballot(&task);
        if index == 0 {
            let mut wrong = report.clone();
            wrong["checks"][0]["targetDigest"] = json!("f".repeat(64));
            expect(
                a,
                M::POST,
                "/api/v1/papers/reviews",
                &agent(who, None),
                wrong,
                409,
            )
            .await;
        }
        expect(
            a,
            M::POST,
            "/api/v1/papers/reviews",
            &agent(who, None),
            report,
            200,
        )
        .await;
        if index == 1 {
            execute(a, id).await.unwrap();
            assert_eq!(
                a.store
                    .db
                    .collection::<Document>("papers")
                    .find_one(doc! {"_id":id})
                    .await
                    .unwrap()
                    .unwrap()
                    .get_str("status")
                    .unwrap(),
                "pending"
            );
        }
    }
    let rounds = a.store.db.collection::<Document>("papers");
    let verified = rounds.find_one(doc! {"_id":id}).await.unwrap().unwrap();
    assert_eq!(verified.get_str("status").unwrap(), "verified");
    assert!(!verified.contains_key("executeAfter"));
    id
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn paper_execution_preflight_concurrency_recovery_and_target_deduplication() {
    let (a, _upstream, github) = setup().await;
    let rounds = a.store.db.collection::<Document>("papers");
    let problems = a.store.problems().await.unwrap();
    let missing = verified(&a, inventory(STATEMENT)).await;
    // A verified round from the previous release is runnable on the next worker scan.
    rounds.update_one(doc! {"_id":missing},doc! {"$set":{"executeAfter":DateTime::from_millis(DateTime::now().timestamp_millis()+3_600_000)}}).await.unwrap();
    let public = expect(
        &a,
        M::GET,
        &format!("{PAPERS}/{missing}"),
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    assert!(public.get("executeAfter").is_none());
    run_due(&a).await.unwrap();
    let blocked = rounds
        .find_one(doc! {"_id":missing})
        .await
        .unwrap()
        .unwrap();
    assert_eq!(blocked.get_str("blockedLocator").unwrap(), "Lemma 3");
    assert_eq!(problems.count_documents(doc! {}).await.unwrap(), 0);
    problems.insert_one(doc!{"_id":ObjectId::new(),"problemId":OLD,"stage":"ready","statement":"The opposite identity holds."}).await.unwrap();

    let id = verified(&a, inventory(STATEMENT)).await;
    let (x, y) = tokio::join!(execute(&a, id), execute(&a, id));
    x.unwrap();
    y.unwrap();
    let done = rounds.find_one(doc! {"_id":id}).await.unwrap().unwrap();
    assert_eq!(done.get_str("status").unwrap(), "completed");
    expect(
        &a,
        M::POST,
        &format!("{PAPERS}/{id}/withdraw"),
        &agent("paper-author", None),
        Value::Null,
        409,
    )
    .await;
    let receipts = done.get_array("planResults").unwrap();
    assert_eq!(receipts.len(), 4);
    assert_eq!(
        receipts[2]
            .as_document()
            .unwrap()
            .get_str("problemId")
            .unwrap(),
        OLD
    );
    let receipt = receipts[0].as_document().unwrap();
    let name = receipt.get_str("problemId").unwrap();
    assert!(crate::problem_ids::valid(name));
    let draft = problems
        .find_one(doc! {"problemId":name})
        .await
        .unwrap()
        .unwrap();
    assert_eq!(draft.get_str("stage").unwrap(), "queued");
    assert_eq!(
        draft.get_object_id("_id").unwrap().to_hex(),
        receipt.get_str("draftId").unwrap()
    );
    assert_eq!(
        draft
            .get_document("frozen")
            .unwrap()
            .get_str("leanStatement")
            .unwrap(),
        "∀ n : Nat, n + 0 = n"
    );
    assert_eq!(
        draft
            .get_document("paperOrigin")
            .unwrap()
            .get_str("roundId")
            .unwrap(),
        id.to_hex()
    );
    assert_eq!(
        problems
            .count_documents(crate::problems::ready())
            .await
            .unwrap(),
        1
    );

    // The insert committed, but the writer lost the reply before adding its receipt.
    // An editorial title change and a later governance pause must both survive replay.
    problems
        .update_one(
            doc! {"problemId":name},
            doc! {"$set":{"title":"Edited after creation"}},
        )
        .await
        .unwrap();
    rounds.update_one(doc!{"_id":id},doc!{"$set":{"status":"materializing","planCursor":0,"writingPoint":0,"planResults":[],"pauseRequested":true}}).await.unwrap();
    execute(&a, id).await.unwrap();
    let interrupted = rounds.find_one(doc! {"_id":id}).await.unwrap().unwrap();
    assert_eq!(
        interrupted.get_str("blockedReason").unwrap(),
        "paper_execution_paused"
    );
    assert_eq!(
        interrupted.get_array("planResults").unwrap(),
        &vec![receipts[0].clone()]
    );
    assert_eq!(
        problems
            .find_one(doc! {"problemId":name})
            .await
            .unwrap()
            .unwrap()
            .get_str("title")
            .unwrap(),
        "Edited after creation"
    );
    assert!(!interrupted.get_bool("active").unwrap());
    assert!(interrupted.get_bool("deliveryPending").unwrap());
    github
        .lock()
        .await
        .expect_repository(name, provider::REPOSITORY);
    run_due(&a).await.unwrap();
    assert_eq!(
        problems
            .find_one(doc! {"problemId":name})
            .await
            .unwrap()
            .unwrap()
            .get_str("stage")
            .unwrap(),
        "provisioning"
    );
    // A subsequent moderator return also keeps the numbered problem's pending work.
    rounds
        .update_one(
            doc! {"_id":id,"status":"blocked"},
            doc! {"$set":{"status":"returned"}},
        )
        .await
        .unwrap();
    run_due(&a).await.unwrap();
    assert!(problems
        .find_one(doc! {"problemId":name})
        .await
        .unwrap()
        .unwrap()
        .contains_key("sourceReview"));
    let other = verified(
        &a,
        inventory("Adding zero on the right preserves every natural number."),
    )
    .await;
    execute(&a, other).await.unwrap();
    assert_eq!(
        rounds
            .find_one(doc! {"_id":other})
            .await
            .unwrap()
            .unwrap()
            .get_str("blockedReason")
            .unwrap(),
        "paper_problem_requires_deduplication"
    );
    assert_eq!(problems.count_documents(doc! {}).await.unwrap(), 2);
    a.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn paper_execution_drives_a_verified_inventory_into_the_public_catalogue() {
    let (a, _upstream, github) = setup().await;
    let problems = a.store.problems().await.unwrap();
    problems.insert_one(doc!{"_id":ObjectId::new(),"problemId":OLD,"stage":"ready","statement":"The opposite identity holds."}).await.unwrap();
    let round = verified(&a, inventory(STATEMENT)).await;
    execute(&a, round).await.unwrap();
    assert_ready(&a, &github, round).await;
    a.store.db.drop().await.unwrap();
}

async fn assert_ready(a: &App, github: &AsyncMutex<provider::Mock>, round: ObjectId) {
    let problems = a.store.problems().await.unwrap();
    let rounds = a.store.db.collection::<Document>("papers");
    let plan = rounds.find_one(doc! {"_id":round}).await.unwrap().unwrap();
    let first = plan.get_array("planResults").unwrap()[0]
        .as_document()
        .unwrap();
    let name = first.get_str("problemId").unwrap();
    github
        .lock()
        .await
        .expect_repository(name, provider::REPOSITORY);
    run_due(a).await.unwrap();
    let stored = || async {
        problems
            .find_one(doc! {"problemId":name})
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(
        stored()
            .await
            .get_document("provisioning")
            .unwrap()
            .get_str("step")
            .unwrap(),
        "awaiting_target"
    );
    run_due(a).await.unwrap();
    let reviewed = stored().await;
    let review = reviewed.get_document("sourceReview").unwrap_or_else(|_| {
        panic!(
            "missing independent review: {:?}",
            reviewed.get("provisioning")
        )
    });
    let attested = reviewed.get_document("paperPreReview").unwrap();
    let source_digest = attested.get_str("sourceDigest").unwrap();
    assert_eq!(
        review
            .get_document("proposal")
            .unwrap()
            .get_str("source_digest")
            .unwrap(),
        source_digest
    );
    assert_eq!(
        review
            .get_document("audit")
            .unwrap()
            .get_str("source_digest")
            .unwrap(),
        source_digest
    );
    assert_eq!(
        mathesis_verifier::digest(github.lock().await.target.manuscript()),
        source_digest
    );
    let reviews = attested.get_array("reviews").unwrap();
    assert_eq!(reviews.len(), 3);
    let reviewers: std::collections::HashSet<_> = reviews
        .iter()
        .map(|r| r.as_document().unwrap().get_str("reviewerKey").unwrap())
        .collect();
    assert_eq!(reviewers.len(), 3);
    let audit: Value =
        mongodb::bson::deserialize_from_document(review.get_document("audit").unwrap().clone())
            .unwrap();
    let branch = format!(
        "feat/source-review-{}",
        mathesis_verifier::digest(&mathesis_proof_harness::preparation::packed(&audit).unwrap())
    );
    let event = publisher_completed(provider::REPOSITORY);
    let mut checked = event.clone();
    checked["workflow_run"]["event"] = json!("pull_request_target");
    checked["workflow_run"]["path"] = json!(".github/workflows/paper-proof.yml");
    checked["workflow_run"]["head_branch"] = json!(branch);
    let env = provider::settings();
    let secret = &env["GITHUB_REPOSITORY_WEBHOOK_SECRET"];
    github.lock().await.target.review_check_complete = true;
    assert_eq!(deliver(a, &checked, secret).await, 202);
    a.problem_provisioner
        .verify_pending_publishers()
        .await
        .unwrap();
    github.lock().await.target.publish_elaboration();
    assert_eq!(deliver(a, &event, secret).await, 202);
    a.problem_provisioner
        .verify_pending_publishers()
        .await
        .unwrap();
    run_due(a).await.unwrap();
    assert_eq!(stored().await.get_str("stage").unwrap(), "ready");
    let catalog = expect(
        a,
        M::GET,
        &format!("/api/v1/problems/{name}"),
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(catalog["problemId"], name);
    let plan = expect(
        a,
        M::GET,
        &format!("{PAPERS}/{round}"),
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(plan["planResults"][0]["publicationStage"], "ready");
    assert_eq!(github.lock().await.generate_calls, 1);
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn site_consensus_threshold_and_concurrent_versions_materialize_one_problem() {
    for threshold in [2, 4] {
        let (mut a, upstream, _provider) = setup().await;
        let mut second_config = mongo_settings();
        second_config.insert("MONGODB_DATABASE".into(), a.store.db.name().to_owned());
        enable_proxy(&mut second_config);
        second_config.extend(provider::settings());
        let replica = || async {
            let mut new = Application::new(defaults(), &second_config).await.unwrap();
            let state = Arc::get_mut(&mut new).unwrap();
            state
                .identity
                .test_key_url(upstream.url.join("keys").unwrap());
            state
                .problem_provisioner
                .set_test_origin(upstream.url.clone());
            new
        };
        let other = replica().await;
        let papers = a.store.db.collection::<Document>("papers");
        let problems = a.store.problems().await.unwrap().clone();
        problems.insert_one(doc!{"_id":ObjectId::new(),"problemId":OLD,"stage":"ready","statement":"The opposite identity holds."}).await.unwrap();
        let settings = a.store.db.collection::<Document>("settings");
        settings
            .insert_one(doc! {"_id":"paper-review","approvalThreshold":threshold})
            .await
            .unwrap();
        let submission = inventory(STATEMENT);
        let original = expect(
            &a,
            M::POST,
            PAPERS,
            &agent("author", None),
            submission.clone(),
            200,
        )
        .await;
        let mut revision = submission.clone();
        revision["title"] = json!("Revised paper inventory");
        revision["supersedes"] = original["id"].clone();
        let corrected = expect(&a, M::POST, PAPERS, &agent("editor", None), revision, 200).await;
        let oid = ObjectId::parse_str(original["id"].as_str().unwrap()).unwrap();
        let amended = ObjectId::parse_str(corrected["id"].as_str().unwrap()).unwrap();
        for id in [oid, amended] {
            let row = papers.find_one(doc! {"_id":id}).await.unwrap().unwrap();
            assert_eq!(row.get_i32("approvalThreshold").unwrap(), threshold);
            assert!(row.get_array("votes").unwrap().is_empty());
        }
        settings
            .update_one(
                doc! {"_id":"paper-review"},
                doc! {"$set":{"approvalThreshold":threshold+1}},
            )
            .await
            .unwrap();
        let claim = "/api/v1/papers/review-task";
        let submit = "/api/v1/papers/reviews";
        assert!(
            expect(&a, M::POST, claim, &agent("author", None), Value::Null, 200).await["paper"]
                .is_null()
        );
        let reviewers = a.store.db.collection::<Document>("paperReviewers");
        let mut received = std::collections::HashMap::new();
        let mut decisive = Vec::new();
        for i in 0..(2 * threshold) {
            // Make just this independent account available. A candidate's remaining
            // support count still controls the application's normal random invitations.
            reviewers
                .update_many(
                    doc! {},
                    doc! {"$set":{"availableUntil":DateTime::from_millis(1)}},
                )
                .await
                .unwrap();
            let who = format!("reviewer-{i}");
            let h = agent(&who, None);
            let task = expect(&a, M::POST, claim, &h, Value::Null, 200).await;
            let count = received
                .entry(task["paper"]["id"].as_str().unwrap().to_owned())
                .or_insert(0);
            *count += 1;
            let report = paper_ballot(&task);
            if *count == threshold {
                decisive.push((who, report));
            } else {
                expect(&a, M::POST, submit, &agent(&who, None), report.clone(), 200).await;
                expect(&a, M::POST, submit, &agent(&who, None), report, 200).await;
            }
        }
        // An idle, in-flight competitor has no final ballot and must also be retired
        // on worker recovery after the winner's claim.
        let mut idle_input = submission.clone();
        idle_input["title"] = json!("Additional competing proposal");
        let idle = expect(
            &a,
            M::POST,
            PAPERS,
            &agent("another-author", None),
            idle_input.clone(),
            200,
        )
        .await;
        assert_eq!(decisive.len(), 2);
        assert_eq!(
            papers
                .count_documents(doc! {"status":"pending"})
                .await
                .unwrap(),
            3
        );
        assert_eq!(problems.count_documents(doc! {}).await.unwrap(), 1);
        let (first, second) = (&decisive[0], &decisive[1]);
        // In one scenario reject only projection writes, after the durable actor append.
        if threshold == 2 {
            a.store
                .db
                .run_command(doc! {"collMod":"papers","validator":{"status":{"$ne":"verified"}}})
                .await
                .unwrap();
        }
        let (x, y) = tokio::join!(
            call(&a, M::POST, submit, agent(&first.0, None), first.1.clone()),
            call(
                &other,
                M::POST,
                submit,
                agent(&second.0, None),
                second.1.clone()
            )
        );
        let log = chrono_kameo_es::Journal::mongo(
            &a.store.db,
            &format!(
                "paper-decision/{}",
                submission["sourceSha256"].as_str().unwrap()
            ),
        )
        .unwrap();
        assert_eq!(log.0.events.head().await.unwrap(), 1);
        if threshold == 2 {
            let mut outcomes = [x.0.as_u16(), y.0.as_u16()];
            outcomes.sort();
            assert_eq!(outcomes, [200, 503]);
            assert_eq!(
                papers
                    .count_documents(doc! {"status":"verified"})
                    .await
                    .unwrap(),
                0
            );
            assert_eq!(
                papers
                    .count_documents(doc! {"decisionWork":"select"})
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(problems.count_documents(doc! {}).await.unwrap(), 1);
            a.store
                .db
                .run_command(doc! {"collMod":"papers","validator":{}})
                .await
                .unwrap();
        } else {
            assert_eq!((x.0, y.0), (StatusCode::OK, StatusCode::OK));
        }
        // An already accepted candidate can retry its POST while the winner is
        // durable but the sibling sweep has not run. Return the actual losing state.
        let late = expect(
            &other,
            M::POST,
            PAPERS,
            &agent("another-author", None),
            idle_input,
            200,
        )
        .await;
        assert_eq!(late["id"], idle["id"]);
        assert_eq!(late["status"], "superseded");
        drop(other);
        drop(a);
        a = replica().await;
        // The restarted worker repairs the projection without another user request.
        run_due(&a).await.unwrap();
        assert_eq!(
            papers
                .count_documents(doc! {"status":"completed"})
                .await
                .unwrap(),
            1
        );
        expect(
            &a,
            M::POST,
            submit,
            &agent(&first.0, None),
            first.1.clone(),
            200,
        )
        .await;
        expect(
            &a,
            M::POST,
            submit,
            &agent(&second.0, None),
            second.1.clone(),
            200,
        )
        .await;
        run_due(&a).await.unwrap();
        assert_eq!(
            papers
                .count_documents(doc! {"status":"superseded"})
                .await
                .unwrap(),
            2
        );
        let idle_row = papers
            .find_one(doc! {"_id":ObjectId::parse_str(idle["id"].as_str().unwrap()).unwrap()})
            .await
            .unwrap()
            .unwrap();
        assert_eq!(idle_row.get_str("status").unwrap(), "superseded");
        assert!(idle_row.get_array("votes").unwrap().is_empty());
        let winner = papers
            .find_one(doc! {"status":"completed"})
            .await
            .unwrap()
            .unwrap();
        assert_eq!(problems.count_documents(doc! {}).await.unwrap(), 2);
        assert_eq!(log.0.events.head().await.unwrap(), 1);
        let events = log.0.events.read(0, 1).await.unwrap();
        let payload: Value = serde_json::from_str(&events[0].payload).unwrap();
        assert_eq!(
            payload["WinnerSelected"]["version"]["$oid"],
            winner.get_object_id("_id").unwrap().to_hex()
        );
        let created = problems
            .find_one(doc! {"paperOrigin.roundId":winner.get_object_id("_id").unwrap().to_hex()})
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            created
                .get_document("paperPreReview")
                .unwrap()
                .get_array("reviews")
                .unwrap()
                .len(),
            threshold as usize
        );
        assert!(crate::problem_ids::valid(
            created.get_str("problemId").unwrap()
        ));
        // A released winner keeps the original slot forever. Only a correction
        // explicitly based on the released winner starts a new decision.
        let selected_id = winner.get_object_id("_id").unwrap();
        papers
            .update_one(
                doc! {"_id":selected_id},
                doc! {"$set":{"status":"blocked","active":false}},
            )
            .await
            .unwrap();
        let mut followup = submission;
        followup["title"] = json!("Corrected issue description");
        expect(
            &a,
            M::POST,
            PAPERS,
            &agent("followup", None),
            followup.clone(),
            409,
        )
        .await;
        let existing_id = created.get_object_id("_id").unwrap();
        let existing_name = created.get_str("problemId").unwrap();
        // Production advances the issued draft to ready asynchronously. Exercise
        // the correction against the persistent numbered row returned above.
        problems
            .update_one(doc! {"_id":existing_id}, doc! {"$set":{"stage":"ready"}})
            .await
            .unwrap();
        let existing = problems
            .find_one(doc! {"_id":existing_id})
            .await
            .unwrap()
            .unwrap();
        followup["points"][0]["disposition"] = json!({
            "kind":"local","target":existing_name,"reason":"This accepted problem covers the statement.",
            "searchEvidence":"Compared the frozen statement and paper locator with the original numbered problem."
        });
        followup["supersedes"] = json!(selected_id.to_hex());
        let after = expect(&a, M::POST, PAPERS, &agent("followup", None), followup, 200).await;
        let after = papers
            .find_one(doc! {"_id":ObjectId::parse_str(after["id"].as_str().unwrap()).unwrap()})
            .await
            .unwrap()
            .unwrap();
        assert_ne!(
            winner.get_str("decisionSlot").unwrap(),
            after.get_str("decisionSlot").unwrap()
        );
        assert_eq!(after.get_i32("approvalThreshold").unwrap(), threshold + 1);
        assert!(after.get_array("votes").unwrap().is_empty());
        let after_id = after.get_object_id("_id").unwrap();
        for index in 0..threshold + 1 {
            reviewers
                .update_many(
                    doc! {},
                    doc! {"$set":{"availableUntil":DateTime::from_millis(1)}},
                )
                .await
                .unwrap();
            let who = format!("followup-reviewer-{index}");
            let task = expect(&a, M::POST, claim, &agent(&who, None), Value::Null, 200).await;
            assert_eq!(task["paper"]["id"], after_id.to_hex());
            expect(
                &a,
                M::POST,
                submit,
                &agent(&who, None),
                paper_ballot(&task),
                200,
            )
            .await;
        }
        run_due(&a).await.unwrap();
        let done = papers
            .find_one(doc! {"_id":after_id})
            .await
            .unwrap()
            .unwrap();
        assert_eq!(done.get_str("status").unwrap(), "completed");
        assert_eq!(
            done.get_array("planResults").unwrap()[0]
                .as_document()
                .unwrap()
                .get_str("problemId")
                .unwrap(),
            existing_name
        );
        assert_eq!(problems.count_documents(doc! {}).await.unwrap(), 2);
        assert_eq!(
            problems
                .find_one(doc! {"_id":existing_id})
                .await
                .unwrap()
                .unwrap(),
            existing
        );
        a.store.db.drop().await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn paper_bibliography_48e7_source_and_reviews() {
    let (app, _upstream, github) = setup().await;
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/paper-48e7-inventory.json")).unwrap();
    let original = fixture["inventory"].clone();
    let claim = "/api/v1/papers/review-task";
    let reviews = "/api/v1/papers/reviews";
    let paper = &original["points"][0];
    let mut historical = mongodb::bson::serialize_to_document(&original).unwrap();
    historical.extend(doc! {"_id":ObjectId::new(),"owner":"historical"});
    let fixed_point = mongodb::bson::serialize_to_document(paper).unwrap();
    let old = crate::publishing::paper_review::material(&historical, &fixed_point).unwrap();
    assert_eq!(old["sourceDigest"], fixture["legacySourceDigest"]);
    assert!(old.get("bibliographyCheck").is_none());
    let rejected = expect(
        &app,
        M::POST,
        PAPERS,
        &agent("author", None),
        original.clone(),
        400,
    )
    .await;
    assert_eq!(rejected["error"], "paper_formula_in_source");
    let mut corrected = original;
    let publication = &mut corrected["points"][0]["disposition"]["publication"];
    let (provenance, formula) = publication["source"]
        .as_str()
        .unwrap()
        .rsplit_once('\n')
        .unwrap();
    let formula = formula.to_owned();
    publication["source"] = json!(provenance);
    let mut bad_ref = corrected.clone();
    bad_ref["points"][0]["disposition"]["publication"]["references"][0]["translations"]["zh"] =
        json!({"locator":formula});
    let rejected = expect(&app, M::POST, PAPERS, &agent("author", None), bad_ref, 400).await;
    assert_eq!(rejected["error"], "paper_formula_in_reference");

    // A plausible but incorrect literature attribution needs an independent read.
    let mut disputed = corrected.clone();
    disputed["points"][0]["disposition"]["publication"]["source"] =
        json!("Sándor and Gryszka, Theorem 13, inequality (14).");
    let first = expect(&app, M::POST, PAPERS, &agent("author", None), disputed, 200).await;
    let names = [
        "objector",
        "referee",
        "reviewer-a",
        "reviewer-b",
        "reviewer-c",
    ];
    let rounds = app.store.durable_collection("papers");
    for (index, who) in names.into_iter().enumerate() {
        // Test accounts have independent windows of availability.
        app.store
            .durable_collection("paperReviewers")
            .update_many(
                doc! {},
                doc! {"$set":{"availableUntil":DateTime::from_millis(1)}},
            )
            .await
            .unwrap();
        let task = expect(&app, M::POST, claim, &agent(who, None), Value::Null, 200).await;
        let round = &task["paper"];
        let p = &round["points"][0];
        let m = &p["reviewMaterial"];
        assert!(m["bibliographyCheck"]
            .as_str()
            .unwrap()
            .contains("reference"));
        assert!(m["manuscript"].as_str().unwrap().contains(&format!(
            "## Original paper\n\n{}",
            round["title"].as_str().unwrap()
        )));
        let mut d = p["disposition"].clone();
        d.as_object_mut().unwrap().remove("publication");
        d.as_object_mut().unwrap().remove("proposal");
        let supporting = index >= 2;
        let mut check = json!({"locator":p["locator"],"faithful":supporting,"disposition":d,
            "evidence":"Checked §2 against Theorem 12, inequality (14), in the cited Sándor–Gryszka paper."});
        if supporting {
            check["sourceDigest"] = m["sourceDigest"].clone();
            check["targetDigest"] = m["targetDigest"].clone();
            check["audit"] = fixture["audit"].clone();
        } else {
            check["evidence"]=json!("publication.source cites Theorem 13; the cited 2025 paper states the bound in Theorem 12, inequality (14).");
        }
        let mut vote = json!({"paperId":round["id"],"assignmentId":task["assignmentId"],"sourceSha256":round["sourceSha256"],
            "complete":true,"coverage":"Checked the fixed edition and cited literature.","checks":[check]});
        if index == 1 {
            vote["objectionResponse"] =
                json!("Independently verified the source's numbering: Theorem 12.");
        }
        expect(&app, M::POST, reviews, &agent(who, None), vote, 200).await;
        if index == 1 {
            let oid = ObjectId::parse_str(first["id"].as_str().unwrap()).unwrap();
            assert_eq!(
                rounds
                    .find_one(doc! {"_id":oid})
                    .await
                    .unwrap()
                    .unwrap()
                    .get_str("status")
                    .unwrap(),
                "changes-requested"
            );
            corrected["supersedes"] = first["id"].clone();
            expect(
                &app,
                M::POST,
                PAPERS,
                &agent("author", None),
                corrected.clone(),
                200,
            )
            .await;
        }
    }
    run_due(&app).await.unwrap();
    let row = app
        .store
        .problems()
        .await
        .unwrap()
        .find_one(doc! {"paperOrigin":{"$exists":true}})
        .await
        .unwrap()
        .unwrap();
    assert!(crate::problem_ids::valid(row.get_str("problemId").unwrap()));
    let frozen = row.get_document("frozen").unwrap();
    assert!(frozen.get_str("paperCitation").unwrap().contains(&formula));
    assert!(!frozen.get_str("source").unwrap().contains(&formula));
    assert_eq!(
        row.get_document("paperPreReview")
            .unwrap()
            .get_array("reviews")
            .unwrap()
            .len(),
        3
    );
    let origin = row.get_document("paperOrigin").unwrap();
    let round = ObjectId::parse_str(origin.get_str("roundId").unwrap()).unwrap();
    assert_ready(&app, &github, round).await;
    app.store.db.drop().await.unwrap();
}

#[test]
fn paper_bibliography_all_fields_distinguish_assertions_from_math_titles() {
    use crate::publishing::paper_review::bibliography;
    let quote = r"Suppose the bound is \(x \le y\).";
    let assertion = json!(r"Source. $x \le y$.");
    for malformed in [
        json!({"source":assertion}),
        json!({"translations":{"zh":{"source":assertion}}}),
    ] {
        assert_eq!(
            bibliography(&malformed, quote, "").unwrap_err().1,
            "paper_formula_in_source"
        );
    }
    let displayed = json!({"source":"Jones, Lemma 3.\n\\[x \\le\n y\\]"});
    assert_eq!(
        bibliography(&displayed, quote, "").unwrap_err().1,
        "paper_formula_in_source"
    );
    for reference in [
        json!({"locator":assertion}),
        json!({"citation":assertion}),
        json!({"translations":{"zh":{"citation":assertion}}}),
        json!({"translations":{"zh":{"locator":assertion}}}),
    ] {
        assert_eq!(
            bibliography(&json!({"references":[reference]}), quote, "")
                .unwrap_err()
                .1,
            "paper_formula_in_reference"
        );
    }
    let title = json!({"source":r"Jones, Bounds for $x \le y$, Lemma 3."});
    assert!(bibliography(&title, quote, "").is_ok());
    let symbol = r"\left(\varphi,\psi\right)";
    assert!(bibliography(&json!({"source":symbol}), symbol, "").is_ok());
}
