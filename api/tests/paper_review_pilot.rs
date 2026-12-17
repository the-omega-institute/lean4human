//! Frozen scientific examples and scripted reviewer decisions. The service owns
//! every assignment, tally, credit and honor observed by the experiment.
use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    case: String,
    source: String,
    quote: String,
    statement: String,
    serious_error: bool,
    reports: Vec<Value>,
    expected_status: String,
    expected_credits: Vec<i64>,
}

async fn submit_case(app: &App, case: &Case) -> String {
    let mut draft = inventory('a');
    draft["title"] = json!(case.case);
    draft["paperIdentity"] = json!(format!("https://paper.example/{}", case.case));
    draft["sourceSha256"] = json!(mathesis_verifier::digest(&case.source));
    draft["points"][0]["quote"] = json!(case.quote);
    draft["points"][0]["statement"] = json!(case.statement);
    draft["points"][0]["disposition"]["reason"] = json!("The cited result covers Prop. 1.");
    let appendix = case.source.rsplit_once(". ").unwrap().1;
    draft["points"][1]["quote"] = json!(appendix);
    draft["points"][1]["statement"] = json!(appendix);
    draft["points"][1]["disposition"]["reason"] = json!("Apply Prop. 1 to the example.");
    let receipt = expect(
        app,
        M::POST,
        PAPERS,
        &browser(app, "owner", None),
        draft,
        200,
    )
    .await;
    receipt["id"].as_str().unwrap().to_owned()
}

fn scripted_ballot(task: &Value, script: &Value) -> Value {
    let mut report = ballot(task);
    report["coverage"] = json!("Read both entries in this fixed sample.");
    if let Some(claim) = script.get("claim") {
        report["complete"] = json!(false);
        report["findings"] = json!([{
            "claim":claim,"locator":script["locator"],"evidence":script["evidence"]
        }]);
    }
    if let Some(verdict) = script.get("verdict") {
        let pending = task["pendingFindings"].as_array().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].as_object().unwrap().len(), 4);
        report["responses"] = json!([{
            "id":pending[0]["id"],"verdict":verdict,"evidence":script["reason"]
        }]);
        if verdict == "confirmed" {
            report["complete"] = json!(false);
        }
    }
    report
}

async fn paper_honors(app: &App, who: &str) -> Value {
    expect(
        app,
        M::GET,
        "/api/v1/account/honors",
        &browser(app, who, None),
        Value::Null,
        200,
    )
    .await["papers"]
        .clone()
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn faithful_uncertain_review_is_recorded_and_returns_the_plan_at_threshold() {
    let (app, _server) = fixture().await;
    app.store
        .db
        .collection::<Document>("settings")
        .insert_one(doc! {"_id":"paper-review","approvalThreshold":1})
        .await
        .unwrap();
    let source =
        "Prop. 1 holds for all natural numbers. Outlook: extension to other domains is open.";
    let digest = mathesis_verifier::digest(source);
    let mut draft = inventory('a');
    draft["sourceSha256"] = json!(digest);
    draft["points"][0]["quote"] = json!("Prop. 1 holds for all natural numbers.");
    draft["points"][1] = json!({
        "locator":"Outlook", "quote":"extension to other domains is open.",
        "statement":"Extension to other domains is open.", "form":"open-question",
        "disposition":{"kind":"uncertain","reason":"The domain is unspecified.",
            "searchEvidence":"The outlook supplies no hypotheses for the extension."}
    });
    let paper = expect(
        &app,
        M::POST,
        PAPERS,
        &browser(&app, "owner", None),
        draft,
        200,
    )
    .await;
    let id = paper["id"].as_str().unwrap();
    let task = claim(&app, "reader").await;
    assert_eq!(task["paper"]["id"], id);
    assert_eq!(task["reviewProtocol"], "findings-v1");
    let mut report = ballot(&task);
    report["sourceSha256"] = json!(digest);
    report["coverage"] = json!("Read Prop. 1 and the outlook.");
    report["checks"][1]["evidence"] = json!("The outlook gives no domain or precise conjecture.");
    let schema = expect(
        &app,
        M::GET,
        "/api/openapi.json",
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    let example = schema["components"]["schemas"]["Disposition"]["properties"]["searchEvidence"]
        ["examples"][0]
        .as_str()
        .expect("reviewers need a searchable declaration citation");
    assert!(example.contains("grid_4d_partition"));
    let evidence_path = "/checks/0/disposition/searchEvidence";
    for invalid in [
        "The declaration grid_4d_partition covers the claim.".to_owned(),
        format!("{example} The formula is $x$."),
    ] {
        let mut rejected = report.clone();
        *rejected.pointer_mut(evidence_path).unwrap() = json!(invalid);
        let error = expect(&app, M::POST, CAST, &agent("reader"), rejected, 400).await;
        assert_eq!(error["error"], "formula_in_plain_text");
        assert_eq!(error["path"], evidence_path);
    }
    *report.pointer_mut(evidence_path).unwrap() = json!(example);
    let mut disagreement = report.clone();
    disagreement["checks"][0]["faithful"] = json!(false);
    expect(&app, M::POST, CAST, &agent("reader"), disagreement, 400).await;
    for _ in 0..2 {
        let receipt = expect(&app, M::POST, CAST, &agent("reader"), report.clone(), 200).await;
        assert_eq!(receipt, json!({"recorded":true}));
    }
    let path = format!("/api/v1/account/agent-activity/{id}/review");
    let stored = expect(
        &app,
        M::GET,
        &path,
        &browser(&app, "reader", None),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(stored["report"], report);
    let honors = paper_honors(&app, "reader").await;
    assert_eq!(honors["activeAssignments"], 0);
    assert_eq!(honors["independentReviews"], 1);
    crate::papers::execution::run_due(&app).await.unwrap();
    let detail = expect(
        &app,
        M::GET,
        &format!("{PAPERS}/{id}"),
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(detail["status"], "changes-requested");
    assert_eq!(detail["history"]["review"]["supports"], 1);
    assert_eq!(detail["history"]["review"]["objections"], 0);
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn source_scope_objection_is_decided_by_independent_review() {
    // Script only the evidence supplied by the reviewers. The service owns the
    // verdict, the review assignments and whether an execution plan can exist.
    for (url, verdict, evidence, expected) in [
        (
            "https://catalog.example/extract/18-61.json",
            "confirmed",
            "Edition 21, Chapter 18, pp. 133-134 has entries 18.61 and 18.62. The submitted file only transcribes 18.61.",
            "changes-requested",
        ),
        (
            "https://author.example/notes/18-61",
            "dismissed",
            "The author's fixed web note contains one question and ends at the signature. It makes no claim to cover a book.",
            "verified",
        ),
    ] {
        let (app, _server) = fixture().await;
        let mut draft = inventory('a');
        draft["paperIdentity"] = json!(url);
        draft["sourceUrl"] = json!(url);
        draft["points"].as_array_mut().unwrap().truncate(1);
        draft["points"][0]["locator"] = json!("18.61");
        let paper = expect(&app, M::POST, PAPERS, &agent("author"), draft, 200).await;
        let path = format!("{PAPERS}/{}", paper["id"].as_str().unwrap());
        let task = claim(&app, "first").await;
        let mut objection = ballot(&task);
        objection["complete"] = json!(false);
        objection["coverage"] = json!("Checked the declared source against Chapter 18.");
        objection["findings"] = json!([{
            "locator":"18.61", "claim":"The submission presents one excerpt as a complete work.",
            "evidence":"Chapter 18 continues with 18.62 on p. 134. The file ends at 18.61."
        }]);
        expect(&app, M::POST, CAST, &agent("first"), objection, 200).await;
        let pending = expect(&app, M::GET, &path, &HeaderMap::new(), Value::Null, 200).await;
        assert_eq!(pending["status"], "adjudicating");
        assert_eq!(pending["history"]["review"]["supports"], 0);
        let review = claim(&app, "second").await;
        assert_eq!(review["pendingFindings"][0]["locator"], "18.61");
        let mut decision = scripted_ballot(&review, &json!({"verdict":verdict,"reason":evidence}));
        decision["coverage"] = json!(evidence);
        expect(&app, M::POST, CAST, &agent("second"), decision, 200).await;
        if verdict == "dismissed" {
            for who in ["third", "fourth"] {
                let mut support = ballot(&claim(&app, who).await);
                support["coverage"] = json!("Read the complete signed note, including its single original question.");
                expect(&app, M::POST, CAST, &agent(who), support, 200).await;
            }
        }
        let result = expect(&app, M::GET, &path, &HeaderMap::new(), Value::Null, 200).await;
        assert_eq!(result["status"], expected);
        if verdict == "confirmed" {
            assert_eq!(result["findingResults"][0]["status"], "confirmed");
            assert!(result["planResults"].is_null());
        } else {
            assert!(result.get("findingResults").is_none());
            let id = ObjectId::parse_str(paper["id"].as_str().unwrap()).unwrap();
            let row = app.store.db.collection::<Document>("papers")
                .find_one(doc! {"_id":id}).await.unwrap().unwrap();
            assert_eq!(json!(row)["findings"][0]["status"], "dismissed");
        }
        app.store.db.drop().await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn local_paper_review_pilot() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/paper-review-pilot.json")).unwrap();
    let mut serious = 0;
    let mut detected = 0;
    let mut correct = 0;
    let mut false_return = 0;
    for case in &cases {
        let (app, _server) = fixture().await;
        let id = submit_case(&app, case).await;
        for (index, script) in case.reports.iter().enumerate() {
            let who = format!("reader-{index}");
            let task = claim(&app, &who).await;
            assert_eq!(task["reviewProtocol"], "findings-v1", "{}", case.case);
            assert_eq!(task["paper"]["id"], id);
            let report = scripted_ballot(&task, script);
            expect(&app, M::POST, CAST, &agent(&who), report.clone(), 200).await;
            expect(&app, M::POST, CAST, &agent(&who), report, 200).await;
        }
        let path = format!("{PAPERS}/{id}");
        let public = expect(&app, M::GET, &path, &HeaderMap::new(), Value::Null, 200).await;
        if case.case == "replaced-objection" {
            let findings = public["findingResults"].as_array().unwrap();
            assert_eq!(findings.len(), 2);
            for (finding, status) in findings.iter().zip(["dismissed", "confirmed"]) {
                assert_eq!(finding["status"], status);
                let keys: std::collections::BTreeSet<_> = finding
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect();
                assert_eq!(
                    keys,
                    [
                        "locator",
                        "claim",
                        "evidence",
                        "status",
                        "resolutionEvidence"
                    ]
                    .into_iter()
                    .collect()
                );
            }
            assert!(public.get("feedback").is_none());
        }
        let mut balances = Vec::new();
        for (index, expected) in case.expected_credits.iter().enumerate() {
            let who = format!("reader-{index}");
            let honors = paper_honors(&app, &who).await;
            let balance = honors["credits"].as_i64().unwrap();
            assert_eq!(balance, *expected, "{} {who}", case.case);
            balances.push(balance);
            if case.case == "replaced-objection" {
                assert_eq!(honors["confirmedObjections"], i64::from(index > 0));
                let activity = expect(
                    &app,
                    M::GET,
                    "/api/v1/account/agent-activity",
                    &browser(&app, &who, None),
                    Value::Null,
                    200,
                )
                .await;
                let findings = activity["papers"][0]["review"]["findings"]
                    .as_array()
                    .unwrap();
                assert!(findings
                    .iter()
                    .any(|f| f["role"] == if index == 2 { "reviewed" } else { "raised" }));
            }
            assert!(!public.to_string().contains(&who));
        }
        assert_eq!(public["status"], case.expected_status, "{}", case.case);
        let returned = public["status"] == "changes-requested";
        if case.serious_error {
            serious += 1;
            detected += i32::from(returned);
        } else {
            correct += 1;
            false_return += i32::from(returned);
        }
        println!(
            "pilot case={} serious={} status={} credits={balances:?}",
            case.case, case.serious_error, public["status"]
        );
    }
    println!("pilot detected={detected}/{serious} false_returns={false_return}/{correct}");
    assert_eq!((detected, serious, false_return, correct), (2, 3, 1, 3));
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn legacy_pilot_replays_whole_round_credit() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/paper-review-pilot.json")).unwrap();
    let (app, _server) = fixture().await;
    let id = submit_case(&app, &cases[0]).await;
    app.store
        .db
        .collection::<Document>("papers")
        .update_one(
            doc! {"_id":ObjectId::parse_str(&id).unwrap()},
            doc! {"$unset":{"reviewProtocol":"","findings":""}},
        )
        .await
        .unwrap();
    for (i, who) in ["first", "second"].iter().enumerate() {
        let task = claim(&app, who).await;
        assert!(task["reviewProtocol"].is_null());
        let mut report = ballot(&task);
        report["complete"] = json!(false);
        report["coverage"] = cases[0].reports[i]["claim"].clone();
        if i == 1 {
            report["objectionResponse"] = cases[0].reports[i]["reason"].clone();
        }
        expect(&app, M::POST, CAST, &agent(who), report, 200).await;
    }
    let first = paper_honors(&app, "first").await;
    let second = paper_honors(&app, "second").await;
    assert_eq!(
        (&first["credits"], &second["credits"]),
        (&json!(1), &json!(1))
    );
    println!(
        "pilot legacy=replaced-objection credits=[{},{}]",
        first["credits"], second["credits"]
    );
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn adjudication_retires_the_other_ticket_without_a_timeout_or_a_vote() {
    let (app, _server) = fixture().await;
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/paper-review-pilot.json")).unwrap();
    let case = &cases[1];
    let id = submit_case(&app, case).await;
    let first = claim(&app, "raiser").await;
    let second = claim(&app, "peer").await;
    assert_eq!(second["paper"]["id"], id);
    let review = format!("/api/v1/account/agent-activity/{id}/review");
    let status = |task: &Value| {
        format!(
            "{review}?assignmentId={}",
            task["assignmentId"].as_str().unwrap()
        )
    };
    let path = status(&second);
    let report = scripted_ballot(&first, &case.reports[0]);
    for _ in 0..2 {
        expect(&app, M::POST, CAST, &agent("raiser"), report.clone(), 200).await;
    }
    let stale = expect(&app, M::POST, CAST, &agent("peer"), ballot(&second), 409).await;
    assert_eq!(stale["error"], "paper_review_changed");
    expect(&app, M::GET, &review, &agent("peer"), Value::Null, 404).await;
    let ended = expect(&app, M::GET, &path, &agent("peer"), Value::Null, 200).await;
    assert_eq!(
        ended,
        json!({
            "assignmentId":second["assignmentId"], "status":"revoked", "reason":"adjudicating",
            "endedAt":ended["endedAt"], "timeoutCharged":false, "hasReceipt":false
        })
    );
    let date = |value: &Value| DateTime::parse_rfc3339_str(value.as_str().unwrap()).unwrap();
    assert!(date(&ended["endedAt"]) < date(&second["expiresAt"]));
    let public = expect(
        &app,
        M::GET,
        &format!("{PAPERS}/{id}"),
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(public["status"], "adjudicating");
    assert!(!public
        .to_string()
        .contains(second["assignmentId"].as_str().unwrap()));
    assert!(!public
        .to_string()
        .contains(case.reports[0]["evidence"].as_str().unwrap()));
    expect(&app, M::GET, &path, &HeaderMap::new(), Value::Null, 401).await;
    expect(
        &app,
        M::GET,
        &format!("{review}?assignmentId=unknown"),
        &agent("peer"),
        Value::Null,
        404,
    )
    .await;
    for who in ["owner", "raiser", "outsider"] {
        expect(&app, M::GET, &path, &agent(who), Value::Null, 404).await;
    }
    let submitted = expect(
        &app,
        M::GET,
        &status(&first),
        &agent("raiser"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(submitted["status"], "submitted");
    assert_eq!(submitted["hasReceipt"], true);
    assert_eq!(submitted["endedAt"], ended["endedAt"]);
    // Concurrent recovery after losing a response must always return the same private outcome.
    let reads = (0..16).map(|_| async {
        let headers = agent("peer");
        let start = std::time::Instant::now();
        assert_eq!(
            expect(&app, M::GET, &path, &headers, Value::Null, 200).await,
            ended
        );
        start.elapsed().as_micros()
    });
    let mut elapsed = futures_util::future::join_all(reads).await;
    elapsed.sort_unstable();
    println!(
        "ticket_read concurrency=16 requests=16 p50_us={} p95_us={}",
        elapsed[7], elapsed[15]
    );
    let honors = paper_honors(&app, "peer").await;
    for field in ["credits", "activeAssignments", "independentReviews"] {
        assert_eq!(honors[field], 0);
    }
    let replacement = claim(&app, "peer").await;
    assert_ne!(second["assignmentId"], replacement["assignmentId"]);
    let active = expect(
        &app,
        M::GET,
        &status(&replacement),
        &agent("peer"),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(active["status"], "active");
    assert_eq!(active["endedAt"], Value::Null);
    let confirm = scripted_ballot(&replacement, &case.reports[1]);
    expect(&app, M::POST, CAST, &agent("peer"), confirm, 200).await;
    assert_eq!(
        expect(&app, M::GET, &path, &agent("peer"), Value::Null, 200).await,
        ended
    );
    for who in ["raiser", "peer"] {
        assert_eq!(paper_honors(&app, who).await["credits"], 1);
    }
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn two_timely_handbacks_leave_the_finding_open_until_an_independent_confirmation() {
    let (app, _server) = fixture().await;
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/paper-review-pilot.json")).unwrap();
    let case = &cases[1];
    let id = submit_case(&app, case).await;
    let first = claim(&app, "raiser").await;
    let original = scripted_ballot(&first, &case.reports[0]);
    expect(&app, M::POST, CAST, &agent("raiser"), original, 200).await;
    for who in ["no-access", "unreadable-scan"] {
        let task = claim(&app, who).await;
        let mut report = scripted_ballot(
            &task,
            &json!({"verdict":"insufficient","reason":"The cited page cannot be read."}),
        );
        report["materialUnavailable"] = json!(true);
        report["complete"] = json!(false);
        report["checks"] = json!([]);
        if who == "no-access" {
            report["sourceSha256"] = Value::Null;
        }
        expect(&app, M::POST, CAST, &agent(who), report.clone(), 200).await;
        expect(&app, M::POST, CAST, &agent(who), report, 200).await;
        let honors = paper_honors(&app, who).await;
        for key in [
            "activeAssignments",
            "independentReviews",
            "confirmedObjections",
            "credits",
        ] {
            assert_eq!(honors[key], 0, "{who} {key}");
        }
        let detail = expect(
            &app,
            M::GET,
            &format!("{PAPERS}/{id}"),
            &HeaderMap::new(),
            Value::Null,
            200,
        )
        .await;
        assert_eq!(detail["status"], "adjudicating");
        assert_eq!(detail["history"]["review"]["objections"], 1);
        assert_eq!(detail["history"]["review"]["supports"], 0);
    }
    let task = claim(&app, "confirmer").await;
    let report = scripted_ballot(&task, &case.reports[1]);
    expect(&app, M::POST, CAST, &agent("confirmer"), report, 200).await;
    for who in ["raiser", "confirmer"] {
        assert_eq!(paper_honors(&app, who).await["credits"], 1);
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn automatic_review_scientific_signals_show_reports_without_restricting_reviewers() {
    let (app, _server) = fixture().await;
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/paper-review-pilot.json")).unwrap();
    let source_error = cases.iter().find(|c| c.case == "quantifier").unwrap();
    let correct = cases
        .iter()
        .find(|c| c.case == "false-alarm-dismissed")
        .unwrap();
    app.store.db.collection::<Document>("organizationPermissions").insert_one(doc! {
        "_id":"portal","revision":1_i64,"overrides":[],"agent_overrides":{"paper.moderate":["admin"]}
    }).await.unwrap();
    let queue = "/api/v1/admin/papers/cases";
    expect(&app, M::GET, queue, &HeaderMap::new(), Value::Null, 401).await;
    let first = submit_case(&app, source_error).await;
    let supporter_task = claim(&app, "scientific-reader").await;
    let support = ballot(&supporter_task);
    expect(
        &app,
        M::POST,
        CAST,
        &agent("scientific-reader"),
        support,
        200,
    )
    .await;
    let raiser_task = claim(&app, "first-checker").await;
    let finding = scripted_ballot(&raiser_task, &source_error.reports[0]);
    expect(&app, M::POST, CAST, &agent("first-checker"), finding, 200).await;
    let pending = expect(&app, M::GET, queue, &moderator(), Value::Null, 200).await;
    assert!(
        pending["scientificSignals"].as_array().unwrap().is_empty(),
        "{pending}"
    );
    let confirmer_task = claim(&app, "second-checker").await;
    let confirm = scripted_ballot(&confirmer_task, &source_error.reports[1]);
    expect(&app, M::POST, CAST, &agent("second-checker"), confirm, 200).await;

    let second = submit_case(&app, correct).await;
    let raising_task = claim(&app, "scientific-reader").await;
    let mistaken = scripted_ballot(&raising_task, &correct.reports[0]);
    expect(
        &app,
        M::POST,
        CAST,
        &agent("scientific-reader"),
        mistaken,
        200,
    )
    .await;
    let dismissing_task = claim(&app, "new-reviewer").await;
    let dismissal = scripted_ballot(&dismissing_task, &correct.reports[1]);
    expect(&app, M::POST, CAST, &agent("new-reviewer"), dismissal, 200).await;

    let reviewed = expect(&app, M::GET, queue, &moderator(), Value::Null, 200).await;
    let signals = reviewed["scientificSignals"].as_array().unwrap();
    let combined = signals
        .iter()
        .find(|s| s["distinctSignalPapers"] == 2)
        .expect("one reviewer with evidence from both papers");
    assert_eq!(combined["reportsReviewed"], 2);
    assert_eq!(combined["dismissedFindings"], 1);
    assert_eq!(combined["supportReportsLaterChallenged"], 1);
    let examples = combined["examples"].as_array().unwrap();
    for (kind, paper, reported, origin, resolved) in [
        (
            "support-later-challenged",
            &first,
            &supporter_task,
            &raiser_task,
            &confirmer_task,
        ),
        (
            "dismissed-finding",
            &second,
            &raising_task,
            &raising_task,
            &dismissing_task,
        ),
    ] {
        let evidence = examples
            .iter()
            .find(|e| e["kind"] == kind && e["paperId"] == paper.as_str())
            .unwrap();
        assert_eq!(evidence["reportId"], reported["assignmentId"]);
        assert_eq!(evidence["originReportId"], origin["assignmentId"]);
        assert_eq!(evidence["responseReportId"], resolved["assignmentId"]);
        assert_eq!(evidence["locator"], "Prop. 1");
        assert!(!evidence["resolutionEvidence"].as_str().unwrap().is_empty());
    }
    let history = combined["historyUrl"].as_str().unwrap();
    expect(
        &app,
        M::GET,
        history,
        &agent("scientific-reader"),
        Value::Null,
        401,
    )
    .await;
    let confirmed = expect(&app, M::GET, history, &moderator(), Value::Null, 200).await;
    assert_eq!(confirmed["reports"].as_array().unwrap().len(), 2);
    for who in [
        "scientific-reader",
        "first-checker",
        "second-checker",
        "new-reviewer",
    ] {
        assert_eq!(
            paper_standing(&app, who).await,
            json!({"restriction":"normal","cases":[]})
        );
    }
    app.store.db.drop().await.unwrap();
}
