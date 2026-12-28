use super::*;
use crate::auth::tests::{defaults, mongo_fixture};
use crate::zenodo::tests::{agent_edition, seed_edition};
use std::time::Instant;

fn command(revision: i64, action: &str) -> ReviewDecision {
    ReviewDecision {
        revision,
        request_id: uuid::Uuid::new_v4().to_string(),
        action: action.into(),
        reason: Some("Page 2, lemma 3".into()),
        evidence: None,
        pull_request: None,
        rights_verified: None,
        expected_rights_digest: None,
    }
}

fn actor(name: &str) -> Reviewer {
    Reviewer {
        subject: name.into(),
        actor: format!("browser:{name}"),
        disclosure: None,
    }
}

#[test]
fn explicit_authority_not_identity_or_template() {
    let w = json!({"github_pull":11,"github_head":"b".repeat(40),"repository_id":"42","github_submitter":"456","first_github_id":"99"});
    let body = format!(
        "/lean4human authorize-doi {} {}",
        "b".repeat(40),
        "c".repeat(64)
    );
    let grant = json!({"user":{"id":456},"body":body});
    let stop = json!({"user":{"id":456},"body":"/lean4human withdraw-doi"});
    assert_eq!(
        instruction(
            &w,
            &[
                grant.clone(),
                json!({"user":{"id":456},"body":body.replace('c',"d")}),
                stop.clone()
            ]
        ),
        Instruction::Withdrawn
    );
    for rejected in [
        json!({"user":{"id":456},"body":body,"created_at":"yesterday","updated_at":"today"}),
        json!({"user":{"id":99},"body":body}),
        json!({"user":{"id":456},"body":body.replace("bb","dd")}),
        json!({"user":{"id":456},"body":format!("{body}\nquoted")}),
    ] {
        assert_eq!(instruction(&w, &[rejected]), Instruction::Missing);
    }
    assert_eq!(
        instruction(
            &w,
            &[
                grant.clone(),
                json!({"user":{"id":99},"body":"/lean4human withdraw-doi"})
            ]
        ),
        Instruction::Authorized("c".repeat(64))
    );
    assert_eq!(
        instruction(&w, &[stop.clone(), grant.clone()]),
        Instruction::Withdrawn
    );
    assert_eq!(instruction(&w, &[grant, stop]), Instruction::Withdrawn);
    assert!(rules::publication_reviewer(true, false, false));
    assert!(rules::publication_reviewer(true, true, true));
    assert!(!rules::publication_reviewer(true, true, false));
    assert!(!rules::publication_reviewer(false, true, true));
    for bits in 0u8..64 {
        assert_eq!(
            rules::deposit_permitted(
                bits & 1 > 0,
                bits & 2 > 0,
                bits & 4 > 0,
                bits & 8 > 0,
                bits & 16 > 0,
                bits & 32 > 0
            ),
            bits == 63
        );
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn lease_race_replay_conflict_and_supersession() {
    let (env, db) = mongo_fixture().await;
    let env = crate::zenodo::tests::env_with_representative(env);
    let a = Application::new(defaults(), &env).await.unwrap();
    let b = Application::new(defaults(), &env).await.unwrap();
    let mut r = agent_edition(1);
    let id = seed_edition(&a, &r).await;
    let account = r.approval.account.clone();
    let batch = accept(&a, account.clone(), vec![id.clone()]).await.unwrap();
    assert_eq!(
        db.collection::<Document>(BATCHES)
            .count_documents(doc! {"platform":true})
            .await
            .unwrap(),
        0
    );
    let key = identity(&a, &r.approval.work).unwrap();
    let row = load(&a, &key).await.unwrap();
    let alice = actor("alice");
    let bob = actor("bob");
    let c = command(1, "claim");
    let again = serde_json::to_value(&c).unwrap();
    let (x, y) = tokio::join!(
        decide(&a, row.clone(), &alice, c),
        decide(&b, row, &bob, command(1, "claim"))
    );
    assert_ne!(x.is_ok(), y.is_ok());
    let (owner, loser) = if x.is_ok() {
        (&alice, &bob)
    } else {
        (&bob, &alice)
    };
    if let Ok(won) = x {
        let replay = decide(
            &a,
            load(&a, &key).await.unwrap(),
            &alice,
            serde_json::from_value(again.clone()).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(won["receipt"], replay["receipt"]);
        let mut changed = again;
        changed["reason"] = json!("tampered");
        assert!(decide(
            &b,
            load(&b, &key).await.unwrap(),
            owner,
            serde_json::from_value(changed).unwrap()
        )
        .await
        .is_err());
    }
    assert!(decide(
        &b,
        load(&b, &key).await.unwrap(),
        loser,
        command(2, "reject")
    )
    .await
    .is_err());
    assert!(decide(
        &a,
        load(&a, &key).await.unwrap(),
        owner,
        command(2, "approve")
    )
    .await
    .is_err());
    let reviews = a.store.durable_collection(REVIEWS);
    reviews
        .update_one(doc! {"_id":&key}, doc! {"$set":{"leaseUntil":0i64}})
        .await
        .unwrap();
    assert!(decide(
        &b,
        load(&b, &key).await.unwrap(),
        owner,
        command(2, "approve")
    )
    .await
    .is_err());
    let new = decide(
        &b,
        load(&b, &key).await.unwrap(),
        loser,
        command(2, "claim"),
    )
    .await
    .unwrap();
    assert_eq!(new["revision"], 3);
    let back = decide(
        &a,
        load(&a, &key).await.unwrap(),
        loser,
        command(3, "return"),
    )
    .await
    .unwrap();
    assert_eq!(back["status"], "returned");
    assert!(decide(
        &a,
        load(&a, &key).await.unwrap(),
        owner,
        command(4, "claim")
    )
    .await
    .is_err());
    let mut link = command(4, "return");
    link.pull_request = Some(format!(
        "https://github.com/{}/pull/2",
        r.approval.work["repository"].as_str().unwrap()
    ));
    let linked = decide(&a, load(&a, &key).await.unwrap(), owner, link)
        .await
        .unwrap();
    assert_eq!(linked["history"].as_array().unwrap().len(), 4);
    assert_eq!(batch, accept(&b, account.clone(), vec![id]).await.unwrap());
    assert_eq!(load(&b, &key).await.unwrap().status, "returned");
    r.approval.work["title"] = json!("conflict");
    let conflict = seed_edition(&a, &r).await;
    assert!(accept(&b, account.clone(), vec![conflict]).await.is_err());
    r.approval.work["commit"] = json!("a".repeat(40));
    let second = seed_edition(&a, &r).await;
    accept(&a, account, vec![second.clone()]).await.unwrap();
    let revision = load(&b, &identity(&a, &r.approval.work).unwrap())
        .await
        .unwrap();
    assert_eq!(revision.previous.unwrap()["id"], key);
    assert_eq!(revision.version, 1);
    revoke(&b, &second).await.unwrap();
    assert_eq!(load(&a, &revision.id).await.unwrap().status, "revoked");
    assert_eq!(
        db.collection::<Document>("zenodoDeposits")
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        db.collection::<Document>(BATCHES)
            .count_documents(doc! {"queued":true})
            .await
            .unwrap(),
        0
    );
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn evidence_hold_can_be_reclaimed_and_rejection_is_final_without_publication() {
    use crate::{auth::tests::browser, test_http::expect};
    let (env, db) = mongo_fixture().await;
    let app = Application::new(
        defaults(),
        &crate::zenodo::tests::env_with_representative(env),
    )
    .await
    .unwrap();
    let request = agent_edition(1);
    let edition = seed_edition(&app, &request).await;
    let key = identity(&app, &request.approval.work).unwrap();
    let submit = async || {
        accept(
            &app,
            request.approval.account.clone(),
            vec![edition.clone()],
        )
        .await
        .unwrap()
    };
    let batch = submit().await;
    let mut author = browser(&app, "ada", None);
    author.insert("x-chrono-expected-subject", "ada".parse().unwrap());
    let reviews = app.store.durable_collection(REVIEWS);
    let apply = async |reviewer: &str, input: ReviewDecision| {
        decide(
            &app,
            load(&app, &key).await.unwrap(),
            &actor(reviewer),
            input,
        )
        .await
    };
    let verify = async |state: &str, revision: i64| {
        let raw = reviews.find_one(doc! {"_id":&key}).await.unwrap().unwrap();
        assert_eq!(raw.get_str("status").unwrap(), state);
        assert_eq!(raw.get_i64("revision").unwrap(), revision);
        assert_eq!(
            raw.get_array("history").unwrap().len(),
            (revision - 1) as usize
        );
        assert_eq!(raw.get_str("reason").unwrap(), "Page 2, lemma 3");
        for field in ["owner", "leaseUntil"] {
            assert_eq!(raw.get(field), Some(&bson::Bson::Null));
        }
        assert!(!raw.contains_key("approval") && !raw.contains_key("doi"));
        let progress = expect(
            &app,
            Method::GET,
            "/api/v1/account/zenodo-submissions",
            &author,
            Value::Null,
            200,
        )
        .await;
        let item = &progress["batches"][0]["items"][0];
        assert_eq!(item["state"], state);
        assert!(item.get("doi").is_none() && item.get("reason").is_none());
        assert_eq!(
            app.store
                .durable_collection(BATCHES)
                .count_documents(doc! {"_id":&batch,"queued":false})
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            app.store
                .durable_collection("zenodoDeposits")
                .count_documents(doc! {})
                .await
                .unwrap(),
            0
        );
    };
    let first = apply("alice", command(1, "claim")).await.unwrap();
    assert_eq!(first["claimedByMe"], true);
    for action in ["hold", "reject"] {
        let mut incomplete = command(2, action);
        incomplete.reason = None;
        assert_eq!(
            apply("alice", incomplete).await.unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
    }
    let hold = apply("alice", command(2, "hold")).await.unwrap();
    assert_eq!(hold["receipt"]["action"], "hold");
    verify("needs_evidence", 3).await;
    assert!(apply("alice", command(3, "reject")).await.is_err());
    let again = apply("bob", command(3, "claim")).await.unwrap();
    assert_eq!(again["claimedByMe"], true);
    assert!(apply("alice", command(4, "reject")).await.is_err());
    let rejected = command(4, "reject");
    let same = serde_json::from_value(json!(rejected)).unwrap();
    let result = apply("bob", rejected).await.unwrap();
    assert_eq!(result["receipt"]["actor"], "browser:bob");
    assert_eq!(
        result["receipt"],
        apply("bob", same).await.unwrap()["receipt"]
    );
    assert!(apply("alice", command(5, "claim")).await.is_err());
    assert_eq!(submit().await, batch);
    verify("rejected", 5).await;
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn fixed_batches_two_replicas() {
    for size in [0u8, 1, 100] {
        let (env, db) = mongo_fixture().await;
        let env = crate::zenodo::tests::env_with_representative(env);
        let a = Application::new(defaults(), &env).await.unwrap();
        let b = Application::new(defaults(), &env).await.unwrap();
        let account = agent_edition(1).approval.account;
        let mut ids = Vec::new();
        for i in 1..=size {
            ids.push(seed_edition(&a, &agent_edition(i)).await);
        }
        ledger::prepare(&a).await.unwrap();
        ledger::prepare(&b).await.unwrap();
        let start = Instant::now();
        let mut samples = Vec::new();
        let mut reads = Vec::new();
        for _ in 0..20 {
            let started = Instant::now();
            if size > 0 {
                let (l, r) = tokio::join!(
                    accept(&a, account.clone(), ids.clone()),
                    accept(&b, account.clone(), ids.clone())
                );
                assert_eq!(
                    l.unwrap_or_else(|e| panic!("size={size}, left {e:?}")),
                    r.unwrap_or_else(|e| panic!("size={size}, right {e:?}"))
                );
            }
            samples.push(started.elapsed().as_micros());
            let started = Instant::now();
            let rows = a
                .store
                .durable_collection(REVIEWS)
                .clone_with_type::<Review>()
                .find(scope(&a).unwrap())
                .sort(doc! {"_id":1})
                .limit(31)
                .await
                .unwrap()
                .try_collect::<Vec<_>>()
                .await
                .unwrap();
            assert_eq!(rows.len(), usize::from(size).min(31));
            reads.push(started.elapsed().as_micros());
        }
        samples.sort_unstable();
        reads.sort_unstable();
        let mut records = a
            .store
            .durable_collection(REVIEWS)
            .find(doc! {})
            .await
            .unwrap();
        let mut bytes = 0;
        let mut count = 0;
        while let Some(row) = records.try_next().await.unwrap() {
            bytes += bson::serialize_to_vec(&row).unwrap().len();
            count += 1;
        }
        assert_eq!(count, size);
        assert_eq!(
            a.store
                .durable_collection("zenodoDeposits")
                .count_documents(doc! {})
                .await
                .unwrap(),
            0
        );
        println!("publication size={size} n=20 writers=2 window_ms={} pair_p95_ms={} page_p95_ms={} review_bson_bytes={bytes} deposits=0",start.elapsed().as_millis(),samples[18] as f64/1000.,reads[18] as f64/1000.);
        db.drop().await.unwrap();
    }
}
