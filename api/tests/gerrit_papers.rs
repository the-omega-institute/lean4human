use super::super::publishing::{paper_inventory, review_evidence};
use super::*;

#[derive(Default)]
struct Api {
    threshold: usize,
    refs: HashMap<String, String>,
    accounts: HashMap<String, i64>,
    inventories: HashMap<String, String>,
    changes: HashMap<String, Value>,
    ballots: HashMap<String, HashMap<i64, i64>>,
}
const BASE: &str = "1111111111111111111111111111111111111111";

async fn mock_request(
    State(state): State<Arc<Mutex<Api>>>,
    method: Method,
    uri: axum::http::Uri,
    raw: axum::body::Bytes,
) -> Response {
    let path = uri.path().split('/').skip(2).collect::<Vec<_>>();
    let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let mut api = state.lock().unwrap();
    let json_response = |v: Value| format!(")]}}'\n{v}").into_response();
    let parts: Vec<String> = path
        .iter()
        .map(|s| {
            s.replace("%2F", "/")
                .replace("%2f", "/")
                .replace("%7E", "~")
        })
        .collect();
    let slices = parts.iter().map(String::as_str).collect::<Vec<_>>();
    match (method, slices.as_slice()) {
        (M::GET, ["projects", _, "HEAD"]) => json_response(json!("refs/heads/main")),
        (M::GET, ["projects", _, "branches", "refs/heads/main"]) => {
            json_response(json!({"revision":BASE}))
        }
        (M::PUT, ["projects", _, "branches", b]) => {
            api.refs.entry(b.to_string()).or_insert_with(|| BASE.into());
            json_response(json!({"revision":BASE}))
        }
        (M::GET, ["projects", _, "branches", b]) => {
            json_response(json!({"revision":api.refs.get(*b)}))
        }
        (M::GET, ["accounts", name]) => match api.accounts.get(*name) {
            Some(id) => json_response(json!({"_account_id":id,"username":name})),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        (M::PUT, ["accounts", name]) => {
            let n = 10000 + api.accounts.len() as i64;
            api.accounts.insert(name.to_string(), n);
            json_response(json!({"_account_id":n,"username":name}))
        }
        (M::GET, ["changes"]) => {
            let query = url::form_urlencoded::parse(uri.query().unwrap().as_bytes())
                .find(|(k, _)| k == "q")
                .unwrap()
                .1
                .into_owned();
            let cid = query.strip_prefix("change:").unwrap();
            json_response(json!(api
                .changes
                .values()
                .filter(|change| change["change_id"] == cid)
                .collect::<Vec<_>>()))
        }
        (M::POST, ["changes"]) => {
            let project = body["project"].as_str().unwrap();
            let branch = body["branch"].as_str().unwrap();
            let cid = body["subject"]
                .as_str()
                .unwrap()
                .rsplit("Change-Id: ")
                .next()
                .unwrap();
            let number = api.changes.len() as u64 + 1;
            let ck = number.to_string();
            let sha = &mathesis_verifier::digest(&ck)[..40];
            let patch = body["patch"]["patch"]
                .as_str()
                .unwrap()
                .lines()
                .last()
                .unwrap()
                .strip_prefix('+')
                .unwrap();
            api.inventories.insert(ck.clone(), format!("{patch}\n"));
            api.changes.insert(
                ck,
                json!({"_number":number,"change_id":cid,"project":project,"branch":branch,"status":"NEW","current_revision":sha,
                "revisions":{sha:{"commit":{"parents":[{"commit":BASE}]}}}}),
            );
            json_response(json!({"_number":number}))
        }
        (M::GET, ["changes", key, "detail"]) => {
            let Some(mut d) = api.changes.get(*key).cloned() else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let votes = api.ballots.get(*key).cloned().unwrap_or_default();
            d["labels"] = json!({"Paper-Review":{"all":votes.iter().map(|(acct,score)|json!({"_account_id":acct,"value":score})).collect::<Vec<_>>()}});
            d["submit_requirements"] = json!([{"name":"Paper-Approval","status":if votes.values().filter(|v|**v==1).count()>=api.threshold {"SATISFIED"}else{"UNSATISFIED"}}]);
            json_response(d)
        }
        (M::GET, ["changes", k, "revisions", _, "files", "inventory.json", "content"]) => {
            use base64::Engine;
            STANDARD.encode(&api.inventories[*k]).into_response()
        }
        (M::POST, ["changes", k, "revisions", sha, "review"]) => {
            assert_eq!(api.changes[*k]["current_revision"], *sha);
            let who = body["on_behalf_of"].as_str().unwrap().parse().unwrap();
            let score = body["labels"]["Paper-Review"].as_i64().unwrap();
            api.ballots
                .entry(k.to_string())
                .or_default()
                .insert(who, score);
            json_response(json!({}))
        }
        (M::GET, ["changes", _, "revisions", _, "submit_type"]) => {
            json_response(json!("FAST_FORWARD_ONLY"))
        }
        (M::POST, ["changes", k, "revisions", sha, "submit"]) => {
            let branch = api.changes[*k]["branch"].as_str().unwrap().to_string();
            if api.refs[&branch] != BASE {
                return StatusCode::CONFLICT.into_response();
            }
            api.refs.insert(branch, sha.to_string());
            api.changes.get_mut(*k).unwrap()["status"] = json!("MERGED");
            json_response(json!({"status":"MERGED"}))
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn paper_gerrit_round_uses_third_party_accounts_and_the_merged_revision() {
    let (mut app, _auth) = fixture().await;
    let mut config = Settings::new();
    let threshold = std::env::var("TEST_GERRIT_APPROVALS")
        .map(|v| v.parse::<usize>().unwrap())
        .unwrap_or(3);
    let mock = MockServer::start(Router::new().fallback(mock_request).with_state(Arc::new(
        Mutex::new(Api {
            threshold,
            ..Api::default()
        }),
    )))
    .await;
    for (k, default) in [
        ("GERRIT_URL", mock.url.as_str()),
        ("GERRIT_PROJECT", "papers"),
        ("GERRIT_USER", "review"),
        ("GERRIT_PASSWORD", "test"),
    ] {
        config.insert(
            k.into(),
            std::env::var(format!("TEST_{k}")).unwrap_or_else(|_| default.into()),
        );
    }
    Arc::get_mut(&mut app).unwrap().gerrit = crate::gerrit::Gerrit::configured(&config).unwrap();
    let statement = crate::provisioning::tests::target_tests::STATEMENT;
    let input = paper_inventory(statement);
    // Exercise all four dispositions. The local problem already exists.
    let local = input["points"][2]["disposition"]["target"]
        .as_str()
        .unwrap();
    let problems = app.store.problems().await.unwrap();
    problems.insert_one(doc!{"_id":ObjectId::new(),"problemId":local,"stage":"ready","statement":"The opposite identity holds."}).await.unwrap();
    let sibling_owner = browser(&app, "another-author", None);
    let owner = browser(&app, "author", None);
    let (first, repeated) = tokio::join!(
        expect(&app, M::POST, PAPERS, &owner, input.clone(), 200),
        expect(&app, M::POST, PAPERS, &owner, input.clone(), 200)
    );
    assert_eq!(first["id"], repeated["id"]);
    let paper = first;
    let oid = ObjectId::parse_str(paper["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        expect(&app, M::POST, PAPERS, &owner, input.clone(), 200).await["id"],
        paper["id"]
    );
    let rounds = app.store.db.collection::<Document>("papers");
    let reviewers = app.store.db.collection::<Document>("paperReviewers");
    let mut sibling = input;
    sibling["title"] = json!("Independent correction to this edition");
    sibling["supersedes"] = paper["id"].clone();
    let sibling = expect(&app, M::POST, PAPERS, &sibling_owner, sibling, 200).await;
    let sibling_id = ObjectId::parse_str(sibling["id"].as_str().unwrap()).unwrap();
    let original = rounds.find_one(doc! {"_id":oid}).await.unwrap().unwrap();
    let amended = rounds
        .find_one(doc! {"_id":sibling_id})
        .await
        .unwrap()
        .unwrap();
    assert_eq!(amended.get_array("votes").unwrap().len(), 0);
    assert_eq!(
        original.get_str("decisionBase").unwrap(),
        amended.get_str("decisionBase").unwrap()
    );
    assert_ne!(
        original.get_str("gerritRevision").unwrap(),
        amended.get_str("gerritRevision").unwrap()
    );
    // Recover the numeric change as after a creation response loss.
    rounds
        .update_one(
            doc! {"_id":oid},
            doc! {"$unset":{"gerritRevision":"","gerritChange":""}},
        )
        .await
        .unwrap();
    crate::papers::execution::run_due(&app).await.unwrap();
    let restored = rounds.find_one(doc! {"_id":oid}).await.unwrap().unwrap();
    assert_eq!(
        original.get_str("gerritChange").unwrap(),
        restored.get_str("gerritChange").unwrap()
    );
    assert!(restored
        .get_str("gerritChange")
        .unwrap()
        .parse::<u64>()
        .is_ok());
    assert_eq!(
        original.get_str("gerritRevision").unwrap(),
        restored.get_str("gerritRevision").unwrap()
    );
    assert!(claim(&app, "author").await["paper"].is_null());
    let mut counts = HashMap::new();
    let mut last = Vec::new();
    for index in 0..2 * threshold {
        // Model independent, nonoverlapping availability windows. Both candidates
        // are drawn by the application's ordinary random assignment endpoint.
        reviewers
            .update_many(
                doc! {},
                doc! {"$set":{"availableUntil":DateTime::from_millis(1)}},
            )
            .await
            .unwrap();
        let name = format!("reviewer-{index}");
        let assignment = claim(&app, &name).await;
        let reviewed = assignment["paper"]["id"].as_str().unwrap().to_string();
        let mut report = ballot(&assignment);
        let point = &assignment["paper"]["points"][0];
        let check = &mut report["checks"][0];
        let d = check["disposition"].as_object_mut().unwrap();
        d.remove("publication");
        d.remove("proposal");
        check["sourceDigest"] = point["reviewMaterial"]["sourceDigest"].clone();
        check["targetDigest"] = point["reviewMaterial"]["targetDigest"].clone();
        check["audit"] = review_evidence(statement)["audit"].clone();
        let count = counts.entry(reviewed.clone()).or_insert(0);
        *count += 1;
        if *count == threshold {
            last.push((name, report));
        } else {
            expect(&app, M::POST, CAST, &agent(&name), report.clone(), 200).await;
            expect(&app, M::POST, CAST, &agent(&name), report, 200).await;
            let receipt = rounds
                .find_one(doc! {"_id":ObjectId::parse_str(reviewed).unwrap()})
                .await
                .unwrap()
                .unwrap();
            assert_eq!(receipt.get_array("votes").unwrap().len(), *count);
        }
    }
    assert_eq!(
        rounds
            .count_documents(doc! {"status":"pending"})
            .await
            .unwrap(),
        2
    );
    assert_eq!(problems.count_documents(doc! {}).await.unwrap(), 1);
    assert_eq!(last.len(), 2);
    let (first, second) = (&last[0], &last[1]);
    let (accepted_a, accepted_b) = tokio::join!(
        call(&app, M::POST, CAST, agent(&first.0), first.1.clone()),
        call(&app, M::POST, CAST, agent(&second.0), second.1.clone())
    );
    assert_eq!(
        (accepted_a.0, accepted_b.0),
        (StatusCode::OK, StatusCode::OK)
    );
    crate::papers::execution::run_due(&app).await.unwrap();
    let winner = rounds
        .find_one(doc! {"status":"completed"})
        .await
        .unwrap()
        .unwrap();
    let winner_id = winner.get_object_id("_id").unwrap();
    assert_eq!(
        winner.get_str("gerritMergedRevision").unwrap(),
        winner.get_str("gerritRevision").unwrap()
    );
    assert!(winner.get_bool("active").unwrap());
    assert_eq!(
        rounds
            .count_documents(doc! {"status":"superseded"})
            .await
            .unwrap(),
        1
    );
    assert_eq!(problems.count_documents(doc! {}).await.unwrap(), 2);
    let created = problems
        .find_one(doc! {"paperOrigin.roundId":winner_id.to_hex()})
        .await
        .unwrap()
        .unwrap();
    let attested = created.get_document("paperPreReview").unwrap();
    assert_eq!(attested.get_array("reviews").unwrap().len(), threshold);
    assert!(crate::problem_ids::valid(
        created.get_str("problemId").unwrap()
    ));
    app.store.db.drop().await.unwrap();
}
