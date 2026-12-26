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
            || rdm::deposit("mock", "77", &w, b"pdf", b"zip", &mut journal, &|_| Ok(())),
        )
    })
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn two_replicas_lost_publish_durable_replay_and_site_scoped_readback() {
    let (env, db) = mongo_fixture().await;
    let env = env_with_representative(env);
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
    let doi = "10.5281/zenodo.42";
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
    // Another released commit is independent even when the test files match.
    let mut next = approved(1);
    next.approval.work["commit"] = json!("a".repeat(40));
    let j = Journal::load(&a, &batch, &next.id(), &next.approval.work)
        .await
        .unwrap();
    let second = LostPublish::default();
    assert!(matches!(
        attempt(j, next.approval.work, second.clone()).await,
        Err(rdm::Error::Uncertain(_))
    ));
    assert_eq!(second.counts(), (7, 11));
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
    let origin = proofs::PaperOrigin {
        problem: text("problem"),
        repository: text("repository"),
        id: 42,
        target: text("target_sha256"),
        proof: text("proof_sha"),
        commit: text("commit"),
        tex: text("tex_sha256"),
    };
    let pdf = w["pdf"]["sha256"].as_str().unwrap();
    let source = w["source"]["sha256"].as_str().unwrap();
    let read = |app| readback(app, &origin, text("first_merge"), pdf, source);
    assert_eq!(read(&a).await.unwrap(), None);
    let collection = a.store.durable_collection(JOBS);
    collection
        .update_one(doc! {"edition":&id}, doc! {"$set":{"verified":doi}})
        .await
        .unwrap();
    assert_eq!(read(&b).await.unwrap().as_deref(), Some(doi));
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
