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
