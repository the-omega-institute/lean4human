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
                    b"pdf",
                    b"zip",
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
    let mut batch = Submission {
        id: String::new(),
        account: receipt.approval.account.clone(),
        origin: receipt.origin.clone(),
        uploader: "77".into(),
        editions: vec![id.clone(), published.clone()],
    };
    batch.id = batch.identity();
    let mut row = batch.filter();
    row.extend(doc!{"platform":true,"queued":true,"items":{(&id):{"state":"pending"},(&published):{"state":"verified","doi":"10.5072/zenodo.42"}}});
    let batches = app.store.durable_collection(BATCHES);
    batches.insert_one(row).await.unwrap();
    freeze_legacy(&app, &batch.origin).await.unwrap();
    assert_eq!(batches.count_documents(doc!{"queued":false,(format!("items.{id}.state")):"needs_evidence",(format!("items.{published}.doi")):"10.5072/zenodo.42"}).await.unwrap(),1);
    assert_eq!(batches.count_documents(batch.filter()).await.unwrap(), 0);
    assert_eq!(
        app.store
            .durable_collection(JOBS)
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
    db.drop().await.unwrap();
}
