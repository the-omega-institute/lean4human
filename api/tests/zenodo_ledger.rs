use super::*;
use crate::auth::tests::{defaults, mongo_fixture};
use crate::zenodo::tests::{approved, env_with_representative};
use rdm::{
    tests::{with_mock_http, LostPublish},
    Checkpoints,
};
use std::time::Instant;

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn public_sandbox_doi_requires_a_staging_release_and_matching_registry() {
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env_with_representative(env))
        .await
        .unwrap();
    let jobs = app.store.durable_collection(JOBS);
    let receipt = approved(1);
    let w = receipt.approval.work;
    let text = |key: &str| w[key].as_str().unwrap();
    let problem = text("problem");
    let pdf = w["pdf"]["sha256"].as_str().unwrap();
    let source = w["source"]["sha256"].as_str().unwrap();
    let first = text("first_merge");
    let sandbox = "https://sandbox.zenodo.org";
    let live = "https://zenodo.org";
    let test_doi = "10.5072/zenodo.42";
    let live_doi = "10.5281/zenodo.42";
    for (owner, service, doi, visible) in [
        ("lean4human-staging", sandbox, test_doi, true),
        ("lean4human-staging", sandbox, live_doi, false),
        ("lean4human-staging", live, live_doi, false),
        ("lean4human-staging", live, test_doi, false),
        ("lean4human", sandbox, test_doi, false),
        ("lean4human", live, test_doi, false),
        ("lean4human", live, live_doi, true),
    ] {
        let repository = format!("{owner}/{problem}");
        let mut origin = proofs::PaperOrigin {
            problem,
            repository: &repository,
            id: 42,
            target: text("target_sha256"),
            proof: text("proof_sha"),
            commit: text("commit"),
            manifest: "",
        };
        let tex = text("tex_sha256");
        let digest = solution_paper::manifest_digest(&origin, tex, pdf, source).unwrap();
        origin.manifest = &digest;
        let id = format!("{}:{}", origin.work().unwrap(), origin.commit);
        let row = doc! {
            "_id": &id, "origin": &receipt.origin, "repository": &repository, "problem":problem,
            "repoId":"42", "first":first, "proof":origin.proof, "target":origin.target,
            "commit":origin.commit, "tex":tex, "pdf":pdf, "source":source, "service": service,
            "verified":doi, "parent":"40",
            "job":json!({"phase":"published","deposit_id":42,"doi":doi}).to_string(),
        };
        jobs.replace_one(doc! {"_id":&id}, row)
            .upsert(true)
            .await
            .unwrap();
        let records = publications(
            &app,
            [PaperLookup {
                origin,
                first,
                pdf,
                source,
            }],
        )
        .await
        .unwrap();
        assert_eq!(
            records.contains_key(problem),
            visible,
            "{owner} {service} {doi}"
        );
        if visible {
            let record = &records[problem];
            assert_eq!(record.doi, doi);
            assert_eq!(record.service, service);
            assert_eq!(record.concept, Some(doi.replace(".42", ".40")));
        }
    }
    db.drop().await.unwrap();
}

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
    assert_eq!(
        lineage(&a, &next.approval.work).await.unwrap(),
        json!({"version":2,"previous":"42","parent":"40"})
    );
    assert_eq!(lineage(&a, &w).await.unwrap()["version"], 1);
    env.insert("ZENODO_BASE_URL".into(), "https://example.org".into());
    let switched = Application::new(defaults(), &env).await.unwrap();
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
    db.drop().await.unwrap();
}
