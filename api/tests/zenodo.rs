use super::*;
use crate::auth::tests::{browser, defaults, settings};
use crate::test_http::expect;
use axum::http::Method;

#[tokio::test]
async fn platform_only_no_browser_authorization() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let h = browser(&app, "ada", None);
    for path in ["/api/openapi.json", "/api/nyxid/openapi.json"] {
        let spec = expect(&app, Method::GET, path, &h, Value::Null, 200).await;
        assert_eq!(spec["x-lean4human-zenodo-unsegmented-name"], true, "{path}");
        let paths = &spec["paths"];
        assert!(paths.get("/api/auth/zenodo/start").is_none());
        assert!(paths.get("/api/auth/zenodo/callback").is_none());
        for route in [
            "/api/v1/account/zenodo-editions",
            "/api/v1/account/zenodo-editions/withdraw",
            "/api/v1/account/zenodo-submissions",
            "/api/v1/account/zenodo-submissions/resume",
        ] {
            assert_eq!(
                paths[route]["post"]["security"],
                json!([
                    {"NyxIDProxy": [], "NyxIDDelegation": []},
                    {"NyxIDProxy": [], "NyxIDForwardedBearer": []}
                ]),
                "{path} POST {route}"
            );
        }
        let mut read = vec![json!({"NyxIDProxy": []})];
        if path == "/api/openapi.json" {
            read.push(json!({"BrowserSession": []}));
        }
        assert_eq!(
            paths["/api/v1/account/zenodo-submissions"]["get"]["security"],
            Value::Array(read),
            "{path} GET batches"
        );
        assert_eq!(
            paths["/api/v1/admin/publication-reviews"]["get"]["operationId"],
            "listPublicationReviews"
        );
        assert_eq!(
            paths["/api/v1/admin/publication-reviews/{id}"]["post"]["operationId"],
            "updatePublicationReview"
        );
    }
}

#[tokio::test]
async fn paper_points_and_zenodo_resume_expose_their_own_request_fields() {
    let app = Application::new(defaults(), &settings()).await.unwrap();
    let h = browser(&app, "ada", None);
    for path in ["/api/openapi.json", "/api/nyxid/openapi.json"] {
        let spec = expect(&app, Method::GET, path, &h, Value::Null, 200).await;
        let request_fields = |route: &str| {
            let reference = spec["paths"][route]["post"]["requestBody"]["content"]
                ["application/json"]["schema"]["$ref"]
                .as_str()
                .unwrap();
            &spec.pointer(reference.strip_prefix('#').unwrap()).unwrap()["properties"]
        };
        let points = request_fields("/api/v1/account/paper-trees/{id}/points");
        for (field, kind) in [
            ("requestId", "string"),
            ("expectedRevision", "integer"),
            ("node", "string"),
            ("contentLicense", "string"),
            ("points", "array"),
        ] {
            assert_eq!(points[field]["type"], kind, "{path}: {field}");
        }
        assert!(points.get("batch").is_none(), "{path}");
        assert!(points["agentDisclosure"].is_object(), "{path}");
        let resume = request_fields("/api/v1/account/zenodo-submissions/resume");
        assert_eq!(resume["batch"]["type"], "string", "{path}");
        assert!(resume.get("points").is_none(), "{path}");
        assert!(resume["agentDisclosure"].is_object(), "{path}");
    }
}

use crate::auth::tests::mongo_fixture;

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn release_batch_survives_both_finish_orders_and_failed_link_refresh() {
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env).await.unwrap();
    let inbox = db.collection::<Document>("zenodoReleases");
    for before in [true, false] {
        let id = before.to_string();
        let row = doc! {"_id":&id,"origin":site(&app).unwrap(),"attempt":1i64,"queued":true,"state":"waiting"};
        inbox.insert_one(&row).await.unwrap();
        if before {
            release::finish(&app, &row, Err(UNAVAILABLE)).await.unwrap();
        }
        release::finish(&app, &row, Ok(Some("accepted".into())))
            .await
            .unwrap();
        release::finish(&app, &row, Err(UNAVAILABLE)).await.unwrap();
        let accepted = doc! {"_id":&id,"queued":false,"state":"submitted","batch":"accepted"};
        assert_eq!(inbox.count_documents(accepted.clone()).await.unwrap(), 1);
        inbox
            .update_one(
                doc! {"_id":&id},
                doc! {"$set":{"queued":true,"attempt":2i64}},
            )
            .await
            .unwrap();
        release::finish(&app, &row, Ok(Some("accepted".into())))
            .await
            .unwrap();
        let next = inbox
            .find_one(doc! {"_id":&id,"queued":true})
            .await
            .unwrap()
            .unwrap();
        release::finish(&app, &next, Err(UNAVAILABLE))
            .await
            .unwrap();
        assert_eq!(inbox.count_documents(accepted).await.unwrap(), 1);
    }
    db.drop().await.unwrap();
}

const ORIGIN: &str = "https://just-for-staging.lean4human.org";
const ACCOUNT_PATH: &str = "/api/v1/account/zenodo-submissions";

pub(super) fn approved(seed: u8) -> Receipt {
    let mut work = rdm::tests::work(seed);
    let problem = format!("L4H-20990101-00000{seed}-ABCD-SyntheticTest");
    let repository = format!("lean4human/{problem}");
    let key = proofs::PaperOrigin {
        problem: &problem,
        repository: &repository,
        id: 42,
        target: &"f".repeat(64),
        proof: &"b".repeat(40),
        commit: &"c".repeat(40),
        manifest: &"e".repeat(64),
    }
    .work()
    .unwrap();
    let mut fields = json!({"problem":problem,"work":key,"repository":repository,"repository_id":"42",
        "target_sha256":"f".repeat(64),"proof_sha":"b".repeat(40),"first_merge":"d".repeat(40),
        "commit":"c".repeat(40),"tex_sha256":format!("{seed:064x}"),
        "first_github_id":"456","prior_publication_checked":true,
        "authorize_publication":true,"authorize_zenodo":true});
    work.as_object_mut()
        .unwrap()
        .append(fields.as_object_mut().unwrap());
    work["authorship"]["corresponding_author"] = json!(0);
    work["authorship"]["ai_use"] = json!("Used a test agent to prepare the manuscript");
    work["authorship"]["contributions"] =
        json!(["Developed the lemma", "Checked the construction"]);
    Receipt {
        registry: None,
        consent_revision: None,
        single_edition: None,
        origin: ORIGIN.to_owned(),
        representative: Some(auth::account_key("https://issuer.test", "representative")),
        approval: BoundApproval {
            account: auth::account_key("https://issuer.test", "ada"),
            uploader: "77".into(),
            evidence: "d".repeat(64),
            work,
        },
    }
}

pub(super) async fn seed_edition(app: &App, r: &Receipt) -> String {
    let id = r.id();
    app.store
        .durable_collection(EDITIONS)
        .insert_one(doc! {"_id":&id,"receipt":bson::serialize_to_document(r).unwrap()})
        .await
        .unwrap();
    id
}
pub(super) fn env_with_representative(mut env: Settings) -> Settings {
    env.insert("PUBLIC_BASE_URL".into(), ORIGIN.into());
    env.insert(
        "ZENODO_REPRESENTATIVES".into(),
        approved(1).representative.unwrap(),
    );
    env
}

#[tokio::test]
async fn reject_self_approval_cross_site_and_missing_credit() {
    let a = Application::new(defaults(), &env_with_representative(settings()))
        .await
        .unwrap();
    let valid = approved(1);
    valid.validate(&a).unwrap();
    let mut r = valid.clone();
    r.approval.account = r.representative.clone().unwrap();
    assert!(r.validate(&a).is_err());
    let mut r = valid.clone();
    r.approval.work["repository"] = json!("lean4human/Other");
    assert!(r.validate(&a).is_err());
    for field in [
        "ai_use",
        "authors_approved",
        "contributions",
        "company_approval",
        "track",
    ] {
        let mut r = valid.clone();
        r.approval.work["authorship"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(r.validate(&a).is_err(), "{field}");
    }
    let mut r = valid.clone();
    r.approval.work["authorize_zenodo"] = json!(false);
    assert!(r.validate(&a).is_err());
    let mut missing_credit = valid.clone();
    missing_credit.approval.work["authorship"]["contributions"] = json!([]);
    for stored in [r, missing_credit] {
        assert!(matches!(
            stored.validate(&a),
            Err(ApiError(StatusCode::FORBIDDEN, "forbidden"))
        ));
    }
    let mut r = valid.clone();
    r.approval
        .work
        .as_object_mut()
        .unwrap()
        .remove("first_github_id");
    assert!(r.validate(&a).is_err());
    let unconfigured = Application::new(defaults(), &settings()).await.unwrap();
    assert!(valid.validate(&unconfigured).is_err());
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn two_accounts_cross_replica_scope_and_withdrawal() {
    let (env, db) = mongo_fixture().await;
    let mut env = env;
    env.insert("PUBLIC_BASE_URL".into(), ORIGIN.into());
    let a = Application::new(defaults(), &env).await.unwrap();
    let b = Application::new(defaults(), &env).await.unwrap();
    let one = agent_edition(1);
    let owner = one.approval.account.clone();
    let first = seed_edition(&a, &one).await;
    let second = seed_edition(&a, &agent_edition(2)).await;
    let ids = vec![first.clone(), second.clone()];
    for bad in [
        vec![],
        vec![first.clone(), first.clone()],
        vec!["a".repeat(64)],
        vec!["$bad".to_string()],
    ] {
        assert!(accept(&a, owner.clone(), bad).await.is_err());
    }
    assert!(accept(
        &b,
        auth::account_key("https://issuer.test", "eve"),
        ids.clone()
    )
    .await
    .is_err());
    let start = std::time::Instant::now();
    let (left, right) = tokio::join!(
        accept(&a, owner.clone(), ids.clone()),
        accept(&b, owner.clone(), ids.clone())
    );
    let batch = left.unwrap();
    assert_eq!(batch, right.unwrap());
    let initial = start.elapsed();
    let start = std::time::Instant::now();
    assert_eq!(batch, accept(&a, owner.clone(), ids.clone()).await.unwrap());
    println!(
        "two-edition concurrent={initial:?} duplicate={:?}",
        start.elapsed()
    );
    assert!(
        accept(&a, owner.clone(), vec![second.clone(), first.clone()])
            .await
            .is_err()
    );
    assert!(accept(&a, owner.clone(), vec![first.clone()])
        .await
        .is_err());
    let third = seed_edition(&b, &agent_edition(3)).await;
    assert!(
        accept(&a, owner.clone(), vec![first.clone(), third.clone()])
            .await
            .is_err()
    );
    let col = a.store.durable_collection(EDITIONS);
    col.update_one(doc! {"_id":&second}, doc! {"$set":{"revoked":true}})
        .await
        .unwrap();
    assert!(!receipt(&b, &second, &owner).await.unwrap().1);
    let request = b
        .store
        .durable_collection(BATCHES)
        .clone_with_type::<Submission>()
        .find_one(doc! {"_id":&batch})
        .await
        .unwrap()
        .unwrap();
    assert!(request.valid());
    assert_eq!(request.editions, ids);
    assert!(ledger::publish(&b, &request, &second).await.is_err());
    assert!(b
        .store
        .durable_collection("zenodoDeposits")
        .find_one(doc! {})
        .await
        .unwrap()
        .is_none());
    let mut h = browser(&a, "ada", None);
    h.insert("x-chrono-expected-subject", "ada".parse().unwrap());
    let response = expect(&a, Method::GET, ACCOUNT_PATH, &h, Value::Null, 200).await;
    assert_eq!(response["batches"][0]["batch"], batch);
    assert_eq!(response["batches"][0]["items"].as_array().unwrap().len(), 2);
    assert!(!response.to_string().contains(&first));
    let other = expect(
        &b,
        Method::GET,
        ACCOUNT_PATH,
        &browser(&b, "eve", None),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(other, json!({"batches":[]}));
    col.update_one(
        doc! {"_id":&first},
        doc! {"$set":{"receipt.approval.work.title":"altered"}},
    )
    .await
    .unwrap();
    assert!(receipt(&a, &first, &owner).await.is_err());
    assert!(accept(&b, owner, vec![third]).await.is_ok());
    db.drop().await.unwrap();
}
#[tokio::test]
async fn agent_registers_own_edition_without_a_representative() {
    for path in ["/api/openapi.json", "/api/nyxid/openapi.json"] {
        let app = Application::new(defaults(), &settings()).await.unwrap();
        let spec = expect(
            &app,
            Method::GET,
            path,
            &browser(&app, "ada", None),
            Value::Null,
            200,
        )
        .await;
        let schema = &spec["components"]["schemas"]["Approval"];
        assert!(schema["properties"].get("account").is_none());
        assert!(schema["properties"].get("uploader").is_none());
    }
    let item = approved(1);
    let mut work = item.approval.work;
    work["authorship"]
        .as_object_mut()
        .unwrap()
        .remove("company_approval");
    let input = json!({"evidence":"d".repeat(64),"work":work});
    assert!(serde_json::from_value::<Approval>(input.clone()).is_ok());
    for key in [
        "account",
        "uploader",
        "representative",
        "company_approval",
        "joint_policy",
    ] {
        let mut spoofed = input.clone();
        spoofed[key] = json!("42");
        assert!(serde_json::from_value::<Approval>(spoofed).is_err());
    }
}

pub(super) fn agent_edition(seed: u8) -> Receipt {
    let BoundApproval {
        account,
        uploader,
        evidence,
        mut work,
    } = approved(seed).approval;
    work["authorship"]
        .as_object_mut()
        .unwrap()
        .remove("company_approval");
    work.as_object_mut()
        .unwrap()
        .remove("prior_publication_checked");
    let mut receipt = Receipt::agent(
        ORIGIN,
        account,
        Approval {
            evidence,
            work,
            consent_revision: None,
            single_edition: None,
        },
    )
    .unwrap();
    receipt.approval.uploader = uploader;
    receipt
}

#[tokio::test]
async fn standing_authority_is_server_bound_and_does_not_supply_rights() {
    let mut env = settings();
    env.insert("PUBLIC_BASE_URL".into(), ORIGIN.into());
    let a = Application::new(defaults(), &env).await.unwrap();
    let r = agent_edition(1);
    r.validate(&a).unwrap();
    assert_ne!(r.id(), approved(1).id());
    assert!(approved(1).validate(&a).is_err());
    assert!(json!(r).get("representative").is_none());
    assert!(r.approval.work["authorship"]
        .get("company_approval")
        .is_none());
    let mut other = r.clone();
    other.origin = "https://lean4human.org".into();
    assert!(other.validate(&a).is_err());
    for key in [
        "company_approval",
        "joint_policy",
        "account",
        "representative",
        "uploader",
        "archive_doi",
    ] {
        let mut work = r.approval.work.clone();
        work["authorship"]
            .as_object_mut()
            .unwrap()
            .remove("joint_policy");
        work["authorship"][key] = json!("a".repeat(40));
        assert!(Receipt::agent(
            ORIGIN,
            r.approval.account.clone(),
            Approval {
                consent_revision: None,
                single_edition: None,
                work,
                evidence: r.approval.evidence.clone()
            }
        )
        .is_err());
    }
    for (path, value) in [
        ("/authorship/track", json!("individual")),
        ("/authorship/authors_approved", json!(false)),
        ("/authorship/ai_use", json!("")),
        ("/authorship/contributions/1", json!(" ")),
        ("/authorship/joint_policy", json!("unknown")),
        ("/authorize_publication", json!(false)),
        ("/authorize_zenodo", json!(false)),
    ] {
        let mut bad = r.clone();
        *bad.approval.work.pointer_mut(path).unwrap() = value;
        assert!(bad.validate(&a).is_err(), "{path}");
    }
}

#[test]
fn unsegmented_release_names_are_preserved_without_inferring_personal_details() {
    let mut note = json!({"title":"Test","abstract":"Test","authors":[
        {"family":"星河","contribution":"proof","orcid":"0000-0002-1825-0097","affiliation":"Example"},
        {"family":"Zhao Ling","contribution":"checking"},
        {"given":"Alex","family":"Example","contribution":"writing"}],
        "project_contribution":"research","ai_use":"none"});
    let parse = |work: &mut Value, note: &Value| {
        release::byline(work, format!("% Lean4Human-Zenodo-v1 {note}").as_bytes())
    };
    let mut w = json!({});
    assert!(parse(&mut w, &note).unwrap());
    assert_eq!(w["authors"][0]["name"], "星河");
    assert_eq!(w["authors"][1]["name"], "Zhao Ling");
    assert_eq!(w["authors"][2]["name"], "Alex Example");
    assert_eq!(w["authors"][3]["name"], "The Omega Institute");
    assert_eq!(
        w["creators"][0],
        json!({"person_or_org":{"type":"personal","family_name":"星河",
        "identifiers":[{"scheme":"orcid","identifier":"0000-0002-1825-0097"}]},
        "affiliations":[{"name":"Example"}]})
    );
    assert_eq!(
        w["authorship"]["contributions"],
        json!(["proof", "checking", "writing", "research"])
    );
    assert_ne!(w["authorship"]["authors_approved"], true);
    for invalid in [Value::Null, json!(""), json!("  "), json!(123)] {
        let mut bad = note.clone();
        bad["authors"][0]["given"] = invalid;
        assert!(parse(&mut json!({}), &bad).is_err());
    }
    for name in ["", "  ", " A", "A\nB", "A\u{202e}B"] {
        let mut bad = note.clone();
        bad["authors"][0]["family"] = json!(name);
        assert!(parse(&mut json!({}), &bad).is_err());
    }
    note["authors"][1]["orcid"] = json!("0000-0002-1825-0097");
    assert!(parse(&mut json!({}), &note).is_err());
}

#[tokio::test]
async fn unsegmented_account_name_is_bound_to_the_approved_edition() {
    let mut env = settings();
    env.insert("PUBLIC_BASE_URL".into(), ORIGIN.into());
    let app = Application::new(defaults(), &env).await.unwrap();
    let mut r = agent_edition(1);
    let split = r.id();
    r.approval.work["authors"][0]["name"] = json!("paper-author");
    r.approval.work["creators"][0]["person_or_org"] =
        json!({"type":"personal","family_name":"paper-author"});
    r.validate(&app).unwrap();
    let id = r.id();
    assert_ne!(id, split);
    for invalid in [Value::Null, json!(""), json!("  "), json!(false)] {
        let mut bad = r.clone();
        bad.approval.work["creators"][0]["person_or_org"]["given_name"] = invalid;
        assert!(bad.validate(&app).is_err());
    }
    r.approval.work["authors"][0]["name"] = json!("different");
    assert!(r.validate(&app).is_err());
    assert_ne!(r.id(), id);
}

#[test]
fn files_only_and_invalid_release_declarations_never_authorize_deposit() {
    let mut w = json!({});
    assert!(!release::byline(&mut w, b"\\end{document}").unwrap());
    let marker = "% Lean4Human-Zenodo-v1 ";
    let mut note = json!({"title":"Test","abstract":"Test","authors":[{"given":"Alex","family":"Example","contribution":"proof"}],"project_contribution":"research","ai_use":"none"});
    let row = format!("{marker}{note}");
    let mut request = json!({});
    assert!(release::byline(&mut request, row.as_bytes()).unwrap());
    assert_ne!(request["authorship"]["authors_approved"], true);
    assert_ne!(request["authorize_publication"], true);
    assert_ne!(request["authorize_zenodo"], true);
    assert!(release::byline(&mut w, format!("{row}\n{row}").as_bytes()).is_err());
    note["authors"][0]["orcid"] = json!("0000-0002-1825-0098");
    assert!(release::byline(&mut w, format!("{marker}{note}").as_bytes()).is_err());
    note["authors"][0].as_object_mut().unwrap().remove("orcid");
    note["url"] = json!("https://example.invalid");
    assert!(release::byline(&mut w, format!("{marker}{note}").as_bytes()).is_err());
    assert_eq!(w, json!({}));
}

#[test]
fn automatic_intake_has_a_bounded_schedule() {
    for (done, seconds) in [
        (-1, 0),
        (0, 60),
        (1, 300),
        (2, 900),
        (3, 3600),
        (11, 3600),
        (12, 0),
        (i64::MAX, 0),
    ] {
        assert_eq!(policy::zenodo_intake_delay(true, true, done), seconds);
        assert_eq!(policy::zenodo_intake_delay(false, true, done), 0);
        assert_eq!(policy::zenodo_intake_delay(true, false, done), 0);
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn timed_recovery_claim_is_scoped_exclusive_and_restartable() {
    summer::log::install_bootstrap_logger();
    let (mut env, db) = mongo_fixture().await;
    for (name, value) in [
        ("PUBLIC_BASE_URL", "https://lean4human.org"),
        ("ZENODO_BASE_URL", "https://zenodo.org"),
        ("ZENODO_CLIENT_ID", "test"),
        ("ZENODO_CLIENT_SECRET", "test"),
    ] {
        env.insert(name.to_owned(), value.to_owned());
    }
    let a = Application::new(defaults(), &env).await.unwrap();
    let b = Application::new(defaults(), &env).await.unwrap();
    let c = Application::new(defaults(), &env).await.unwrap();
    let inbox = db.collection::<Document>("zenodoReleases");
    ledger::prepare(&a).await.unwrap();
    let (_, index_logs) = crate::logging::tests::capture(ledger::prepare_retry_index(&a)).await;
    assert!(index_logs
        .iter()
        .any(|r| r["fields"]["event"] == "zenodo_retry_index"
            && r["fields"]["state"] == "ready"
            && r["fields"]["duration_ms"].is_number()));
    let id = "1512891115:94eb375db9738d7a065d5d3cb8f16046d56d966c";
    // Recreate the old release from its actual signed-delivery writer. #2116's
    // pre-upgrade finish only changed state and queued for this failed intake.
    release::received(
        &a,
        "L4H-20261226-183311-9220-DegreeThreeCommonSumOfSquaresMultiplier",
        1_512_891_115,
        "94eb375db9738d7a065d5d3cb8f16046d56d966c",
        52_030_444_925,
        1,
    )
    .await
    .unwrap();
    let mut original = inbox
        .find_one_and_delete(doc! {"_id":id,"state":"waiting","queued":true})
        .await
        .unwrap()
        .unwrap();
    original.extend(doc! {"state":"failed","queued":false});
    let check_skip = |reason: &'static str| {
        let app = &a;
        async move {
            let (result, logs) = crate::logging::tests::capture(release::seed_legacy(app)).await;
            result.unwrap();
            let fields: Vec<_> = logs
                .iter()
                .map(|r| &r["fields"])
                .filter(|f| f["event"] == "zenodo_retry_skipped")
                .collect();
            assert_eq!(fields.len(), 1, "{reason}");
            assert_eq!(
                *fields[0],
                json!({"event":"zenodo_retry_skipped", "release":id, "reason":reason})
            );
        }
    };
    check_skip("missing").await;
    for (mutation, reason) in [
        (doc! {"run":"999"}, "run_changed"),
        (doc! {"attempt":2i64}, "attempt_changed"),
        (doc! {"requeuedAt":DateTime::now()}, "redelivered"),
        (doc! {"batch":"exists"}, "batch_exists"),
        (doc! {"state":"files_only"}, "not_failed"),
        (doc! {"queued":true}, "not_idle"),
        (doc! {"failureCode":"invalid_zenodo_edition"}, "classified"),
        (doc! {"retryCount":12i64}, "classified"),
        (doc! {"repo":"private-other-repo"}, "identity_changed"),
        (doc! {"origin":"https://example.org"}, "missing"),
    ] {
        let mut row = original.clone();
        row.extend(mutation);
        inbox.insert_one(row).await.unwrap();
        check_skip(reason).await;
        assert!(release::claim_due(&a).await.unwrap().is_none());
        inbox.delete_one(doc! {"_id":id}).await.unwrap();
    }
    inbox.insert_one(original).await.unwrap();
    env.insert(
        "ZENODO_BASE_URL".into(),
        "https://sandbox.zenodo.org".into(),
    );
    let other = Application::new(defaults(), &env).await.unwrap();
    let (skipped, logs) = crate::logging::tests::capture(release::seed_legacy(&other)).await;
    skipped.unwrap();
    assert!(logs.iter().any(|r| r["fields"]
        == json!({
            "event":"zenodo_retry_skipped", "reason":"other_site_or_service"
        })));
    assert!(release::claim_due(&a).await.unwrap().is_none());
    release::seed_legacy(&a).await.unwrap();
    let scheduled = inbox.find_one(doc! {"_id":id}).await.unwrap().unwrap();
    assert_eq!(
        scheduled.get_str("retryManifest").unwrap(),
        "aa5aada719647009292c3964de8863022b79975ae95b8be9c99410694df1cf06"
    );
    assert!(release::claim_due(&other).await.unwrap().is_none());
    let start = std::time::Instant::now();
    let (x, y, z) = tokio::join!(
        release::claim_due(&a),
        release::claim_due(&b),
        release::claim_due(&c)
    );
    let mut taken = [x.unwrap(), y.unwrap(), z.unwrap()].into_iter().flatten();
    let old = taken.next().unwrap();
    assert!(taken.next().is_none());
    println!(
        "three replicas, one due release, one claim {:?}",
        start.elapsed()
    );
    release::seed_legacy(&c).await.unwrap();
    assert!(release::claim_due(&c).await.unwrap().is_none());
    // A process dies while holding the claim. Expire only the inbox lease.
    let due = DateTime::from_millis(0);
    inbox
        .update_one(doc! {"_id":id}, doc! {"$set":{"retryAt":due}})
        .await
        .unwrap();
    let current = release::claim_due(&b).await.unwrap().unwrap();
    release::finish(&a, &old, Err(INVALID)).await.unwrap();
    release::finish(&b, &current, Err(UNAVAILABLE))
        .await
        .unwrap();
    let row = inbox.find_one(doc! {"_id":id}).await.unwrap().unwrap();
    assert_eq!(row.get_i64("retryCount").unwrap(), 1);
    assert!(
        row.get_datetime("retryAt").unwrap().timestamp_millis()
            > DateTime::now().timestamp_millis() + 290_000
    );
    for mutation in [
        doc! {"origin":"https://other.example"},
        doc! {"batch":"accepted"},
        doc! {"state":"submitted"},
        doc! {"state":"waiting"},
        doc! {"state":"files_only"},
        doc! {"queued":true},
        doc! {"failureCode":"permanent"},
        doc! {"retryManifest":"bad"},
        doc! {"retryCount":12i64},
    ] {
        let mut row = scheduled.clone();
        row.extend(mutation);
        inbox.replace_one(doc! {"_id":id}, row).await.unwrap();
        assert!(release::claim_due(&a).await.unwrap().is_none());
    }
    let mut final_try = scheduled;
    final_try.insert("retryCount", 11i64);
    inbox.replace_one(doc! {"_id":id}, final_try).await.unwrap();
    let last = release::claim_due(&b).await.unwrap().unwrap();
    release::finish(&b, &last, Err(UNAVAILABLE)).await.unwrap();
    release::seed_legacy(&a).await.unwrap();
    assert_eq!(
        inbox
            .count_documents(doc! {"retryCount":12i64,"retryAt":{"$exists":false}})
            .await
            .unwrap(),
        1
    );
    inbox
        .insert_many((0..1000).map(
            |i| doc! {"_id":i,"origin":"https://lean4human.org","state":"submitted","queued":false},
        ))
        .await
        .unwrap();
    let mut times = Vec::new();
    for _ in 0..40 {
        let start = std::time::Instant::now();
        assert!(release::claim_due(&a).await.unwrap().is_none());
        times.push(start.elapsed());
    }
    times.sort();
    println!(
        "1001 inactive releases, 40 idle claims, P95 {:?}",
        times[37]
    );
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn retry_lookup_conflict_does_not_bypass_unique_publication_indexes() {
    summer::log::install_bootstrap_logger();
    let (mut env, db) = mongo_fixture().await;
    for (name, value) in [
        ("PUBLIC_BASE_URL", "https://lean4human.org"),
        ("ZENODO_BASE_URL", "https://zenodo.org"),
        ("ZENODO_CLIENT_ID", "test"),
        ("ZENODO_CLIENT_SECRET", "test"),
    ] {
        env.insert(name.to_owned(), value.to_owned());
    }
    let app = Application::new(defaults(), &env).await.unwrap();
    for (collection, keys) in [
        (
            release::RELEASES,
            doc! {"origin":1,"retryService":1,"retryAt":1},
        ),
        (BATCHES, doc! {"origin":1,"editions":1}),
    ] {
        db.collection::<Document>(collection)
            .create_index(mongodb::IndexModel::builder().keys(keys).build())
            .await
            .unwrap();
    }
    let (_, logs) = crate::logging::tests::capture(ledger::prepare_retry_index(&app)).await;
    let fields = logs
        .iter()
        .map(|r| &r["fields"])
        .find(|f| f["event"] == "zenodo_retry_index" && f["state"] == "unavailable")
        .unwrap();
    assert!(fields["code"].is_number() && fields["duration_ms"].is_number());
    assert_eq!(fields.as_object().unwrap().len(), 4);
    assert!(ledger::prepare(&app).await.is_err());
    assert!(!app.zenodo_indexes.initialized());
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn historical_batch_index_failure_cannot_stop_review_or_mix_account_history() {
    let (mut env, db) = mongo_fixture().await;
    env.insert("PUBLIC_BASE_URL".into(), ORIGIN.into());
    let a = Application::new(defaults(), &env).await.unwrap();
    let b = Application::new(defaults(), &env).await.unwrap();
    let history = db.collection::<Document>("zenodoSubmissions");
    let one = agent_edition(1);
    let owner = one.approval.account.clone();
    let mut prior = Submission {
        id: String::new(),
        account: owner.clone(),
        origin: ORIGIN.into(),
        uploader: "77".into(),
        editions: vec![agent_edition(3).id()],
    };
    prior.id = prior.identity();
    let mut row = prior.filter();
    let old = &prior.editions[0];
    row.extend(doc!{"platform":true,"createdAt":DateTime::from_millis(1),"queued":false,"done":true,
        "items":{(old):{"state":"verified","problem":"historical","commit":"e".repeat(40),"title":"Previous paper","doi":"10.5072/zenodo.42"}}});
    history.insert_one(&row).await.unwrap();
    // Model inability to install a new unique key on a populated legacy collection.
    history
        .create_index(
            mongodb::IndexModel::builder()
                .keys(doc! {"origin":1,"editions":1})
                .build(),
        )
        .await
        .unwrap();
    let ids = vec![
        seed_edition(&a, &one).await,
        seed_edition(&a, &agent_edition(2)).await,
    ];
    let (x, y) = tokio::join!(
        accept(&a, owner.clone(), ids.clone()),
        accept(&b, owner.clone(), ids.clone())
    );
    let new_id = x.unwrap();
    assert_eq!(y.unwrap(), new_id);
    assert!(accept(&b, owner, vec![ids[0].clone()]).await.is_err());
    assert_eq!(history.count_documents(doc! {}).await.unwrap(), 1);
    assert_eq!(history.find_one(doc! {}).await.unwrap(), Some(row));
    let data = expect(
        &b,
        Method::GET,
        ACCOUNT_PATH,
        &browser(&b, "ada", None),
        Value::Null,
        200,
    )
    .await;
    assert_eq!(data["batches"].as_array().unwrap().len(), 2);
    assert_eq!(data["batches"][0]["batch"], new_id);
    assert_eq!(data["batches"][1]["batch"], prior.id);
    assert_eq!(data["batches"][1]["items"][0]["doi"], "10.5072/zenodo.42");
    assert_eq!(
        expect(
            &a,
            Method::GET,
            ACCOUNT_PATH,
            &browser(&a, "eve", None),
            Value::Null,
            200
        )
        .await,
        json!({"batches":[]})
    );
    assert_eq!(
        db.collection::<Document>("publicationReviews")
            .count_documents(doc! {"status":"pending"})
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        db.collection::<Document>("zenodoDeposits")
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
    db.drop().await.unwrap();
}
