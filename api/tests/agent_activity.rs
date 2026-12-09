use super::*;
use crate::test_http::expect;

const ACTIVITY: &str = "/api/v1/account/agent-activity";

async fn activity(app: &App, credentials: &HeaderMap) -> Value {
    expect(app, M::GET, ACTIVITY, credentials, Value::Null, 200).await
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn activity_reads_only_current_assignments_own_votes_and_author_receipts() {
    let (app, _server) = fixture().await;
    let alice = browser(&app, "alice", None);
    let bob = browser(&app, "bob", None);
    let paper = expect(&app, M::POST, PAPERS, &agent("alice"), inventory('a'), 200).await;
    // A browser retry represents the same account and retains the first submission channel.
    assert_eq!(create(&app, "alice", 'a').await["id"], paper["id"]);
    let row = activity(&app, &alice).await;
    assert_eq!(
        row["papers"][0]["submission"],
        json!({"attribution":"proxy"})
    );
    assert_eq!(row["papers"][0]["canReadPaper"], true);
    assert!(row["papers"][0]["createdAt"].is_string());
    assert!(activity(&app, &bob).await["papers"]
        .as_array()
        .unwrap()
        .is_empty());
    let assigned = claim(&app, "bob").await;
    let pending = activity(&app, &bob).await;
    let task = &pending["papers"][0];
    assert_eq!(task["assignment"]["expiresAt"], assigned["expiresAt"]);
    assert!(task["assignment"]["at"].is_string());
    assert_eq!(task["canReadPaper"], true);
    assert_eq!(task["id"], paper["id"]);
    assert_eq!(task["submission"], Value::Null);
    let mut report = ballot(&assigned);
    report["coverage"] = json!("Only Bob's private coverage");
    expect(&app, M::POST, CAST, &agent("bob"), report.clone(), 200).await;
    let carol_task = claim(&app, "carol").await;
    let mut carol = ballot(&carol_task);
    carol["coverage"] = json!("Only Carol's private coverage");
    expect(&app, M::POST, CAST, &agent("carol"), carol, 200).await;

    assert_eq!(
        activity(&app, &bob).await["papers"][0]["earnedCredit"],
        false
    );
    let receipt = format!("{ACTIVITY}/{}/review", paper["id"].as_str().unwrap());
    let mine = expect(&app, M::GET, &receipt, &bob, Value::Null, 200).await;
    assert_eq!(mine, json!({"report":report}));
    let carol_copy = expect(&app, M::GET, &receipt, &agent("carol"), Value::Null, 200).await;
    assert_eq!(
        carol_copy["report"]["coverage"],
        "Only Carol's private coverage"
    );
    expect(&app, M::GET, &receipt, &alice, Value::Null, 404).await;
    expect(&app, M::GET, &receipt, &agent("other"), Value::Null, 404).await;
    expect(
        &app,
        M::GET,
        &format!("{ACTIVITY}/{}/review", ObjectId::new()),
        &bob,
        Value::Null,
        404,
    )
    .await;
    expect(&app, M::GET, &receipt, &HeaderMap::new(), Value::Null, 401).await;
    let reviewer = activity(&app, &bob).await;
    let result = &reviewer["papers"][0];
    assert_eq!(result["review"]["coverage"], report["coverage"]);
    assert_eq!(result["review"]["approved"], true);
    assert!(result["review"]["at"].is_string());
    assert_eq!(result["assignment"], Value::Null);
    assert!(!reviewer.to_string().contains("Carol's"));
    for sensitive in [
        "checks",
        "points",
        "votes",
        "account",
        "owner",
        "tickets",
        "sourceSha256",
        "assignmentId",
    ] {
        assert!(result.get(sensitive).is_none(), "{sensitive}");
    }
    expect(
        &app,
        M::GET,
        &format!("{PAPERS}/{}", paper["id"].as_str().unwrap()),
        &bob,
        Value::Null,
        200,
    )
    .await;
    let rounds = app.store.db.collection::<Document>("papers");
    rounds.update_one(doc!{"_id":ObjectId::parse_str(paper["id"].as_str().unwrap()).unwrap()},
        doc!{"$set":{"status":"blocked","planResults":[
            {"kind":"create","locator":"Thm 1","problemId":"p123","draftId":"internal","publicationStage":"ready"},
            {"kind":"local","locator":"Thm 2","problemId":"p888"}]}}).await.unwrap();
    assert_eq!(
        activity(&app, &alice).await["papers"][0]["receipts"],
        json!([{"kind":"create","locator":"Thm 1","problemId":"p123","publicationStage":"ready"}])
    );
    let public = activity(&app, &bob).await;
    assert_eq!(public["papers"][0]["canReadPaper"], true);
    assert_eq!(public["papers"][0]["receipts"], json!([]));
    let account = |who: &str| sha256(&json!(["https://issuer.test", who]).to_string());
    let corrector = account("corrector");
    let expired = account("expired");
    let correction_user = browser(&app, "corrector", None);
    let late_user = browser(&app, "expired", None);
    let round = ObjectId::parse_str(paper["id"].as_str().unwrap()).unwrap();
    // Only a durable award makes the corrector's result visible. A pending
    // candidate can already carry commentAuthors and qualifiedCredits.
    rounds
        .update_one(
            doc! {"_id":round},
            doc! {"$set":{
                "commentAuthors":[&corrector],"qualifiedCredits":[&corrector]
            }},
        )
        .await
        .unwrap();
    assert_eq!(activity(&app, &correction_user).await["papers"], json!([]));
    rounds.update_one(doc! {"_id":round}, doc! {"$set":{
        "credits":[&corrector,&corrector],
        "tickets":[{"account":&expired,"timeoutPenalty":1,"expiresAt":DateTime::from_millis(1)}],
        format!("reviewTimeouts.{expired}"):1_i64
    }}).await.unwrap();
    let corrected = activity(&app, &correction_user).await;
    let my_row = &corrected["papers"][0];
    assert_eq!(my_row["earnedCredit"], true);
    assert_eq!(my_row["creditedCorrection"], true);
    assert_eq!(my_row["missedAssignments"], 0);
    assert_eq!(my_row["review"], Value::Null);
    let missed = activity(&app, &late_user).await;
    assert_eq!(missed["papers"][0]["missedAssignments"], 2);
    assert_eq!(missed["papers"][0]["earnedCredit"], false);
    assert_eq!(missed["papers"][0]["creditedCorrection"], false);
    for private_key in [&corrector, &expired] {
        assert!(!corrected.to_string().contains(private_key));
        assert!(!missed.to_string().contains(private_key));
    }
    let anonymous = expect(
        &app,
        M::GET,
        &format!("{PAPERS}/{round}"),
        &HeaderMap::new(),
        Value::Null,
        200,
    )
    .await;
    for field in ["earnedCredit", "creditedCorrection", "missedAssignments"] {
        assert!(anonymous.get(field).is_none());
    }

    rounds
        .update_one(
            doc! {"_id":round},
            doc! {"$set":{"status":"returned","title":"Restricted title"}},
        )
        .await
        .unwrap();
    let restricted = activity(&app, &correction_user).await;
    assert_eq!(restricted["papers"][0]["balanceOnly"], true);
    assert_eq!(restricted["papers"][0]["earnedCredit"], true);
    assert!(restricted["papers"][0].get("status").is_none());
    assert!(!restricted.to_string().contains("Restricted title"));
    expect(&app, M::GET, ACTIVITY, &HeaderMap::new(), Value::Null, 401).await;
    let mut switched = alice.clone();
    switched.insert("x-chrono-expected-subject", "bob".parse().unwrap());
    expect(&app, M::GET, ACTIVITY, &switched, Value::Null, 409).await;
    expect(
        &app,
        M::GET,
        &format!("{ACTIVITY}?before=bad"),
        &bob,
        Value::Null,
        400,
    )
    .await;
    app.store.db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn activity_pagination_issuer_isolation_and_legacy_facts() {
    let (app, _server) = fixture().await;
    let alice = browser(&app, "alice", None);
    let first = create(&app, "alice", 'a').await;
    assert_eq!(
        activity(&app, &alice).await["papers"][0]["submission"]["attribution"],
        "browser"
    );
    let rounds = app.store.db.collection::<Document>("papers");
    let key = sha256(&json!(["https://issuer.test", "alice"]).to_string());
    let other = sha256(&json!(["https://other.test", "alice"]).to_string());
    let mut ids = vec![first["id"].as_str().unwrap().to_owned()];
    for i in 0..22 {
        let id = ObjectId::new();
        ids.push(id.to_hex());
        rounds.insert_one(doc!{"_id":id,"title":format!("legacy {i}"),"owner":&key,"pointCount":1,"status":"returned"}).await.unwrap();
    }
    let legacy = ObjectId::new();
    ids.push(legacy.to_hex());
    rounds.insert_one(doc!{"_id":legacy,"title":"historical vote","owner":&other,"status":"changes-requested","pointCount":1,
        "votes":[{"account":&key,"github":"old-binding","report":{"coverage":"my old report"}}]}).await.unwrap();
    rounds.insert_one(doc!{"title":"other issuer record","owner":&other,"pointCount":1,"status":"pending","slot":0,
        "tickets":[{"account":&key,"expiresAt":DateTime::from_millis(1)}]}).await.unwrap();
    let first_page = activity(&app, &alice).await;
    let rows = first_page["papers"].as_array().unwrap();
    assert_eq!(rows.len(), 20);
    assert_eq!(rows[0]["canReadPaper"], false);
    assert_eq!(
        rows[0]["review"],
        json!({"approved":null,"at":null,"coverage":"my old report","objectionResponse":null})
    );
    assert_eq!(rows[1]["submission"], json!({"attribution":"account"}));
    let cursor = first_page["nextCursor"].as_str().unwrap();
    let page_url = format!("{ACTIVITY}?before={cursor}");
    let next = expect(&app, M::GET, &page_url, &alice, Value::Null, 200).await;
    assert_eq!(next["nextCursor"], Value::Null);
    let page_ids: Vec<_> = rows
        .iter()
        .chain(next["papers"].as_array().unwrap())
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    ids.reverse();
    assert_eq!(page_ids, ids);
    let b = app.browser.as_ref().unwrap();
    let cookie = b.seal(
        "session",
        Session {
            user: User {
                subject: "alice".into(),
                name: None,
            },
            grant: None,
            issuer: Some("https://other.test".into()),
        },
        now() + 600,
    );
    let mut other_issuer = HeaderMap::new();
    other_issuer.insert(
        "cookie",
        format!("__Host-chrono-session={cookie}").parse().unwrap(),
    );
    let old_report = format!("{ACTIVITY}/{}/review", legacy);
    assert_eq!(
        expect(&app, M::GET, &old_report, &alice, Value::Null, 200).await,
        json!({"report":{"coverage":"my old report"}})
    );
    expect(&app, M::GET, &old_report, &other_issuer, Value::Null, 404).await;
    let other_rows = activity(&app, &other_issuer).await;
    let titles: Vec<_> = other_rows["papers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["other issuer record", "historical vote"]);
    assert!(other_rows["papers"][1]["review"].is_null());
    assert!(activity(&app, &agent("observer")).await["papers"]
        .as_array()
        .unwrap()
        .is_empty());
    app.store.db.drop().await.unwrap();
}
