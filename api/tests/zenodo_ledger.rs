use super::*;
use crate::auth::tests::{defaults, mongo_fixture};
use crate::zenodo::tests::{approved, env_with_representative};
use rdm::{
    tests::{with_mock_http, LostPublish},
    Checkpoints,
};
use std::time::Instant;

async fn attempt(mut journal: Journal, w: Value, server: LostPublish) -> rdm::Result<String> {
    tokio::task::spawn_blocking(move || {
        with_mock_http(
            move |req, limit| server.send(req, limit),
            || {
                rdm::deposit(
                    rdm::Access {
                        origin: "https://sandbox.zenodo.org",
                        token: "mock",
                    },
                    "77",
                    &w,
                    &rdm::tests::fixture(b"pdf"),
                    &rdm::tests::fixture(b"zip"),
                    &mut journal,
                    &|_| Ok(()),
                )
            },
        )
    })
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn two_replicas_lost_publish_durable_replay_and_site_scoped_readback() {
    let (env, db) = mongo_fixture().await;
    let mut env = env_with_representative(env);
    env.insert(
        "ZENODO_BASE_URL".into(),
        "https://sandbox.zenodo.org".into(),
    );
    env.insert("ZENODO_CLIENT_ID".into(), "test".into());
    env.insert("ZENODO_CLIENT_SECRET".into(), "mock".into());
    let a = Application::new(defaults(), &env).await.unwrap();
    let b = Application::new(defaults(), &env).await.unwrap();
    prepare(&a).await.unwrap();
    let approval = approved(1);
    let id = approval.id();
    let mut batch = Submission {
        id: String::new(),
        origin: approval.origin.clone(),
        account: approval.approval.account.clone(),
        uploader: "77".into(),
        editions: vec![id.clone()],
    };
    batch.id = batch.identity();
    let w = approval.approval.work;
    let reviews = a.store.durable_collection(review::REVIEWS);
    reviews.insert_one(doc!{"_id":"unfinished","revision":6i64,"status":"uncertain","executionStatus":"reconciling","edition":&id,"account":&batch.account,"origin":&batch.origin,"batch":&batch.id,"service":"https://sandbox.zenodo.org"}).await.unwrap();
    process(
        &a,
        Submission {
            id: batch.id.clone(),
            origin: batch.origin.clone(),
            account: batch.account.clone(),
            uploader: batch.uploader.clone(),
            editions: batch.editions.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        reviews
            .count_documents(
                doc! {"_id":"unfinished","status":"uncertain","executionStatus":"uncertain"}
            )
            .await
            .unwrap(),
        1
    );
    let server = LostPublish::default();
    let load = |app| Journal::load(app, &batch, &id, &w);
    let (one, two) = tokio::join!(load(&a), load(&b));
    let now = Instant::now();
    let (x, y) = tokio::join!(
        attempt(one.unwrap(), w.clone(), server.clone()),
        attempt(two.unwrap(), w.clone(), server.clone())
    );
    let first = now.elapsed();
    assert!(matches!(
        (x, y),
        (Err(rdm::Error::Conflict(_)), Err(rdm::Error::Uncertain(_)))
            | (Err(rdm::Error::Uncertain(_)), Err(rdm::Error::Conflict(_)))
    ));
    assert_eq!(server.counts(), (7, 11));
    let mut stale = load(&a).await.unwrap();
    let doi = "10.5072/zenodo.42";
    let now = Instant::now();
    assert_eq!(
        attempt(load(&b).await.unwrap(), w.clone(), server.clone())
            .await
            .unwrap(),
        doi
    );
    let recovered = now.elapsed();
    assert_eq!(server.counts(), (7, 12));
    let now = Instant::now();
    assert_eq!(
        attempt(load(&a).await.unwrap(), w.clone(), server.clone())
            .await
            .unwrap(),
        doi
    );
    println!(
        "mock RDM + MongoDB concurrent={first:?} recovery={recovered:?} replay={:?} counts={:?}",
        now.elapsed(),
        server.counts()
    );
    assert_eq!(server.counts(), (7, 12));
    // A new commit is part of the same series. Never fork a pending operation.
    let mut next = approved(1);
    next.approval.work["commit"] = json!("a".repeat(40));
    assert!(lineage(&a, &next.approval.work).await.is_err());
    assert_eq!(server.counts(), (7, 12));
    tokio::task::spawn_blocking(move || {
        assert!(matches!(
            stale.save(&json!({})),
            Err(rdm::Error::Conflict(_))
        ))
    })
    .await
    .unwrap();
    let text = |key: &str| w[key].as_str().unwrap();
    let mut origin = proofs::PaperOrigin {
        problem: text("problem"),
        repository: text("repository"),
        id: 42,
        target: text("target_sha256"),
        proof: text("proof_sha"),
        commit: text("commit"),
        manifest: "",
    };
    let pdf = w["pdf"]["sha256"].as_str().unwrap();
    let source = w["source"]["sha256"].as_str().unwrap();
    let digest = solution_paper::manifest_digest(&origin, text("tex_sha256"), pdf, source).unwrap();
    origin.manifest = &digest;
    let read = |app| readback(app, &origin, text("first_merge"), pdf, source);
    assert_eq!(read(&a).await.unwrap(), None);
    let collection = a.store.durable_collection(JOBS);
    collection
        .update_one(
            doc! {"edition":&id},
            doc! {"$set":{"verified":doi,"parent":"40"}},
        )
        .await
        .unwrap();
    assert_eq!(
        read(&b).await.unwrap(),
        Some((
            doi.into(),
            Some("10.5072/zenodo.40".into()),
            Some("https://sandbox.zenodo.org".into())
        ))
    );
    // Public readers use the same journal as the archive lookup.
    let lookup = || PaperLookup {
        origin: proofs::PaperOrigin { ..origin },
        first: text("first_merge"),
        pdf,
        source,
    };
    let public = publications(&b, [lookup()]).await.unwrap();
    let record = &public[text("problem")];
    assert_eq!(record.doi, doi);
    assert_eq!(record.concept.as_deref(), Some("10.5072/zenodo.40"));
    assert_eq!(record.service, "https://sandbox.zenodo.org");
    assert_eq!(
        lineage(&a, &next.approval.work).await.unwrap(),
        json!({"version":2,"previous":"42","parent":"40"})
    );
    assert_eq!(lineage(&a, &w).await.unwrap()["version"], 1);
    env.insert("ZENODO_BASE_URL".into(), "https://example.org".into());
    let switched = Application::new(defaults(), &env).await.unwrap();
    assert!(publications(&switched, [lookup()])
        .await
        .unwrap()
        .is_empty());
    assert_eq!(read(&switched).await.unwrap(), None);
    assert!(lineage(&switched, &next.approval.work).await.is_err());
    assert!(Journal::load(&switched, &batch, &id, &w).await.is_err());
    assert_eq!(
        readback(&a, &origin, text("first_merge"), source, pdf)
            .await
            .unwrap(),
        None
    );
    collection
        .update_one(
            doc! {"edition":&id},
            doc! {"$set":{"origin":"https://lean4human.org"}},
        )
        .await
        .unwrap();
    assert_eq!(read(&b).await.unwrap(), None);
    assert!(publications(&b, [lookup()]).await.unwrap().is_empty());
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn mixed_batch_keeps_pending_and_rejected_while_reconciling_later_editions() {
    use crate::zenodo::tests::seed_edition;
    let (env, db) = mongo_fixture().await;
    let mut env = env_with_representative(env);
    let service = "https://sandbox.zenodo.org";
    env.insert("ZENODO_BASE_URL".into(), service.into());
    env.insert("ZENODO_CLIENT_ID".into(), "test".into());
    env.insert("ZENODO_CLIENT_SECRET".into(), "mock".into());
    let a = Application::new(defaults(), &env).await.unwrap();
    let b = Application::new(defaults(), &env).await.unwrap();
    prepare(&a).await.unwrap();
    let states = [
        "pending",
        "rejected",
        "needs_evidence",
        "approved",
        "uncertain",
        "approved",
    ];
    let mut editions = Vec::new();
    let mut items = doc! {};
    for (index, status) in states.iter().enumerate() {
        let mut r = approved((index + 1) as u8);
        r.registry = Some(service.into());
        let id = seed_edition(&a, &r).await;
        let w = &r.approval.work;
        items.insert(&id, doc! {
            "problem":w["problem"].as_str().unwrap(), "title":w["title"].as_str().unwrap(),
            "commit":w["commit"].as_str().unwrap(), "state":if *status == "uncertain" {"uncertain"} else {"pending"}
        });
        editions.push(id);
    }
    let mut batch = Submission {
        id: String::new(),
        origin: approved(1).origin,
        account: approved(1).approval.account,
        uploader: "77".into(),
        editions,
    };
    batch.id = batch.identity();
    let reviews = a.store.durable_collection(review::REVIEWS);
    let batches = a.store.durable_collection(BATCHES);
    let jobs = a.store.durable_collection(JOBS);
    let ids = &batch.editions;
    let mut untouched = Vec::new();
    let mut admission = None;
    for (i, status) in states.iter().enumerate() {
        let mut row = doc! {"_id": &ids[i],"revision":6i64,"status":*status,
        "edition":&ids[i],"account":&batch.account,"origin":&batch.origin,"batch":&batch.id,"service":service};
        if *status == "uncertain" {
            row.insert("executionStatus", "reconciling");
        }
        if i == 3 {
            // A worker restarting after approval must check the original edition
            // again. Model the stored decision, but leave the problem absent.
            let r = approved(4);
            let w = &r.approval.work;
            let rights = &r.approval.evidence;
            let key = rdm::digest(&json!([
                batch.origin,
                service,
                w["repository"],
                w["repository_id"],
                w["commit"]
            ]));
            let digest = rdm::digest(&json!(["synthetic approval", ids[i]]));
            let seal = rdm::digest(&json!([key, ids[i], batch.id, rights, digest]));
            row.extend(doc! {"_id":key, "rights":rights,"approval":&seal,"version":1i64,
                "repository":w["repository"].as_str().unwrap(),"problem":w["problem"].as_str().unwrap(),
                "commit":w["commit"].as_str().unwrap(),"title":w["title"].as_str().unwrap(),
                "createdAt":1i64,"updatedAt":2i64,
                "history":[{"action":"approve","rightsVerified":true,"expectedRightsDigest":rights,
                    "evidence":"Synthetic proof and rights, p.1","digest":digest}]});
            admission = Some(seal);
        }
        if i < 3 {
            untouched.push(row.clone());
        }
        reviews.insert_one(row).await.unwrap();
    }
    // A previous worker committed the last item's archive and submission, then
    // exited before projecting the verified result onto its approved review.
    let last = &ids[5];
    let work = approved(6).approval.work;
    let server = LostPublish::default();
    let journal = async |app| Journal::load(app, &batch, last, &work).await.unwrap();
    assert!(matches!(
        attempt(journal(&a).await, work.clone(), server.clone()).await,
        Err(rdm::Error::Uncertain(_))
    ));
    let doi = attempt(journal(&b).await, work.clone(), server.clone())
        .await
        .unwrap();
    assert_eq!(doi, "10.5072/zenodo.42");
    assert_eq!(server.counts(), (7, 12));
    let archived = jobs
        .find_one_and_update(
            doc! {"edition":last,"batch":&batch.id,"service":service},
            doc! {"$set":{"verified":&doi,"parent":"40"}},
        )
        .return_document(mongodb::options::ReturnDocument::After)
        .await
        .unwrap()
        .unwrap();
    items
        .get_document_mut(last)
        .unwrap()
        .extend(doc! {"state":"verified","doi":&doi});
    let mut row = batch.filter();
    row.extend(doc! {"queued":false,"items":&items});
    batches.insert_one(row).await.unwrap();

    // No originals for item 4, no known publish result for item 5. Neither
    // may create a deposit or prevent the last verified result from surfacing.
    process(&b, batch.clone()).await.unwrap();
    let admitted = a.store.durable_collection(EDITIONS);
    let gate = doc! {"lastReviewAdmission":{"$exists":true}};
    assert_eq!(admitted.count_documents(gate.clone()).await.unwrap(), 1);
    let saved = admitted.find_one(gate).await.unwrap().unwrap();
    assert_eq!(saved.get_str("_id").unwrap(), ids[3]);
    assert_eq!(
        saved.get_str("lastReviewAdmission").unwrap(),
        admission.unwrap()
    );
    for original in untouched {
        assert_eq!(
            reviews
                .find_one(doc! {"_id":original.get_str("_id").unwrap()})
                .await
                .unwrap()
                .unwrap(),
            original
        );
    }
    let progress = review::statuses(&a, &batch).await.unwrap();
    for (i, expected, execution) in [
        (3, "approved", "blocked"),
        (4, "uncertain", "uncertain"),
        (5, "verified", "verified"),
    ] {
        let row = &progress[&ids[i]];
        assert_eq!(row.get_str("status").unwrap(), expected);
        assert_eq!(row.get_str("executionStatus").unwrap(), execution);
        assert_eq!(row.get_i64("revision").unwrap(), 7);
    }
    assert_eq!(progress[last].get_str("doi").unwrap(), doi);
    let stored = batches.find_one(batch.filter()).await.unwrap().unwrap();
    assert!(!stored.contains_key("done"));
    assert!(!stored.get_bool("queued").unwrap());
    items
        .get_document_mut(&ids[3])
        .unwrap()
        .insert("state", "blocked");
    assert_eq!(stored.get_document("items").unwrap(), &items);
    assert_eq!(jobs.count_documents(doc! {}).await.unwrap(), 1);
    assert_eq!(jobs.find_one(doc! {}).await.unwrap().unwrap(), archived);
    assert_eq!(server.counts(), (7, 12));
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn terminal_draft_vacates_slot_but_unknown_publication_fences_its_successor() {
    let (env, db) = mongo_fixture().await;
    let mut env = env_with_representative(env);
    let service = "https://sandbox.zenodo.org";
    env.insert("ZENODO_BASE_URL".into(), service.into());
    env.insert("ZENODO_CLIENT_ID".into(), "test".into());
    env.insert("ZENODO_CLIENT_SECRET".into(), "mock".into());
    let a = Application::new(defaults(), &env).await.unwrap();
    let b = Application::new(defaults(), &env).await.unwrap();
    prepare(&a).await.unwrap();
    let receipt = approved(1);
    let id = receipt.id();
    let w = &receipt.approval.work;
    let mut next = w.clone();
    next["commit"] = json!("a".repeat(40));
    let batch = Submission {
        id: "test".into(),
        account: receipt.approval.account.clone(),
        origin: receipt.origin.clone(),
        uploader: "77".into(),
        editions: vec![id.clone()],
    };
    let reviews = a.store.durable_collection(review::REVIEWS);
    reviews.insert_one(doc!{"_id":"A","status":"superseded","edition":&id,"origin":&receipt.origin,"batch":&batch.id,"service":service}).await.unwrap();
    let jobs = a.store.durable_collection(JOBS);
    let mut pending = Journal::load(&a, &batch, &id, w).await.unwrap();
    pending = tokio::task::spawn_blocking(move || {
        pending
            .create(&json!({"phase":"prepared","steps":{}}))
            .unwrap();
        pending
    })
    .await
    .unwrap();
    assert_eq!(lineage(&b, &next).await.unwrap(), json!({"version":1}));
    let preserved = jobs
        .find_one(doc! {"edition":&id,"retired":true})
        .await
        .unwrap()
        .unwrap();
    assert!(!preserved.contains_key("version"));
    tokio::task::spawn_blocking(move || {
        assert!(matches!(
            pending.save(&json!({"phase":"uncertain"})),
            Err(rdm::Error::Conflict(_))
        ))
    })
    .await
    .unwrap();
    jobs.update_one(doc!{"edition":&id},doc!{"$set":{"version":1i64,"job":json!({"phase":"uncertain","steps":{"publish":{"status":"uncertain"}}}).to_string()}}).await.unwrap();
    assert!(lineage(&b, &next).await.is_err());
    assert_eq!(
        jobs.count_documents(doc! {"version":1i64}).await.unwrap(),
        1
    );
    let doi = "10.5072/zenodo.42";
    jobs.update_one(doc!{"edition":&id},doc!{"$set":{"verified":doi,"parent":"40","job":json!({"phase":"published","doi":doi,"deposit_id":42}).to_string()}}).await.unwrap();
    project_verified(&b, &batch, &id).await.unwrap();
    assert_eq!(
        reviews
            .count_documents(doc! {"edition":&id,"status":"verified","doi":doi})
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        lineage(&a, &next).await.unwrap(),
        json!({"version":2,"previous":"42","parent":"40"})
    );
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn legacy_startup_freezes_queue_and_preserves_citations() {
    let (env, db) = mongo_fixture().await;
    let mut env = env_with_representative(env);
    env.insert(
        "ZENODO_BASE_URL".into(),
        "https://sandbox.zenodo.org".into(),
    );
    env.insert("ZENODO_CLIENT_ID".into(), "test".into());
    env.insert("ZENODO_CLIENT_SECRET".into(), "mock".into());
    let app = Application::new(defaults(), &env).await.unwrap();
    let receipt = approved(1);
    let id = receipt.id();
    let published = approved(2).id();
    let uncertain = approved(3).id();
    let mut batch = Submission {
        id: String::new(),
        account: receipt.approval.account.clone(),
        origin: receipt.origin.clone(),
        uploader: "77".into(),
        editions: vec![id.clone(), published.clone(), uncertain.clone()],
    };
    batch.id = batch.identity();
    let mut row = batch.filter();
    row.extend(doc! {"platform":true,"queued":true,"items":{
        (&id):{"state":"pending"},
        (&published):{"state":"verified","doi":"10.5072/zenodo.42"},
        (&uncertain):{"state":"publishing"}
    }});
    let batches = app.store.durable_collection(HISTORY);
    batches.insert_one(row).await.unwrap();
    let jobs = app.store.durable_collection(JOBS);
    // A create was sent, but no draft ID came back. No publication was sent.
    let original = doc! {"_id":"unresolved","batch":&batch.id,"edition":&uncertain,
    "service":"https://sandbox.zenodo.org","origin":&batch.origin,"revision":2i64,
    "job":json!({"phase":"uncertain","steps":{"create":{"status":"uncertain","request_sha256":"a".repeat(64)}}}).to_string()};
    jobs.insert_one(original.clone()).await.unwrap();
    let mut new = Submission {
        editions: vec![approved(4).id()],
        ..batch.clone()
    };
    new.id = new.identity();
    let mut queued = new.filter();
    queued.insert("queued", true);
    let current = app.store.durable_collection(BATCHES);
    current.insert_one(queued.clone()).await.unwrap();
    let reviews = app.store.durable_collection(review::REVIEWS);
    let pending = doc! {"_id":"new","batch":&new.id,"edition":&new.editions[0],"status":"pending",
    "account":&new.account,"origin":&new.origin,"service":"https://sandbox.zenodo.org","revision":1i64};
    reviews.insert_one(pending.clone()).await.unwrap();
    freeze_legacy(&app, &batch.origin).await.unwrap();
    let frozen = batches
        .find_one(doc! {"_id":&batch.id})
        .await
        .unwrap()
        .unwrap();
    assert!(!frozen.get_bool("queued").unwrap());
    let items = frozen.get_document("items").unwrap();
    assert_eq!(
        items.get_document(&id).unwrap().get_str("state").unwrap(),
        "needs_evidence"
    );
    assert_eq!(
        items
            .get_document(&uncertain)
            .unwrap()
            .get_str("state")
            .unwrap(),
        "uncertain"
    );
    assert_eq!(
        items.get_document(&published).unwrap(),
        &doc! {"state":"verified","doi":"10.5072/zenodo.42"}
    );
    // Disable the publisher for rollback. A pre-review worker cannot select
    // the new batch. Check the legacy selector without running an old writer.
    let mut paused = env.clone();
    paused.remove("ZENODO_CLIENT_SECRET");
    let rollback = Application::new(defaults(), &paused).await.unwrap();
    assert!(rollback.zenodo.is_none());
    let legacy = rollback.store.durable_collection(HISTORY);
    assert_eq!(legacy.count_documents(batch.filter()).await.unwrap(), 0);
    assert_eq!(
        legacy
            .count_documents(
                doc! {"origin":&batch.origin,"platform":true,"queued":true,"done":{"$ne":true}}
            )
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        legacy.count_documents(doc! {"_id":&new.id}).await.unwrap(),
        0
    );
    assert_eq!(
        current.find_one(new.filter()).await.unwrap(),
        Some(queued.clone())
    );
    let restored = Application::new(defaults(), &env).await.unwrap();
    assert!(restored.zenodo.is_some());
    freeze_legacy(&restored, &batch.origin).await.unwrap();
    process(&restored, new).await.unwrap();
    assert_eq!(
        batches.find_one(doc! {"_id":&batch.id}).await.unwrap(),
        Some(frozen)
    );
    assert_eq!(
        reviews.find_one(doc! {"_id":"new"}).await.unwrap(),
        Some(pending)
    );
    assert_eq!(current.find_one(doc! {}).await.unwrap(), Some(queued));
    assert_eq!(jobs.count_documents(doc! {}).await.unwrap(), 1);
    assert_eq!(jobs.find_one(doc! {}).await.unwrap(), Some(original));
    db.drop().await.unwrap();
}
