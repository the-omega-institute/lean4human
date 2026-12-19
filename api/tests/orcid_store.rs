use super::*;
use crate::auth::tests::{defaults, mongo_fixture};
use mongodb::bson::Document;

const FIRST: &str = "0000-0002-1825-0097";
const SECOND: &str = "0000-0001-5109-3700";

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn two_replicas_cannot_reassign_an_orcid_or_double_reward_an_account() {
    let (env, db) = mongo_fixture().await;
    let a = Application::new(defaults(), &env).await.unwrap();
    let b = Application::new(defaults(), &env).await.unwrap();
    assert!(read(&a, "ada").await.unwrap().is_none());
    assert!(bind(&a, "ada", "not-an-id").await.is_err());
    let (left, right) = tokio::join!(bind(&a, "ada", FIRST), bind(&b, "grace", FIRST));
    let winner = match (left.unwrap(), right.unwrap()) {
        (true, false) => "ada",
        (false, true) => "grace",
        _ => panic!("exactly one account must own the iD"),
    };
    let (replay, replace) = tokio::join!(bind(&b, winner, FIRST), bind(&a, winner, SECOND));
    assert!(replay.unwrap());
    assert!(!replace.unwrap());
    let recovered = Application::new(defaults(), &env).await.unwrap();
    let stored = read(&recovered, winner).await.unwrap().unwrap();
    assert_eq!(stored.orcid, FIRST);
    assert_eq!(stored.reward, 100);
    let rows = db.collection::<Document>("orcidBindings");
    assert_eq!(rows.count_documents(doc! {}).await.unwrap(), 1);
    let row = rows.find_one(doc! {}).await.unwrap().unwrap();
    assert_eq!(row.len(), 4);
    assert_eq!(row.get_i32("reward").unwrap(), 100);
    assert!(row.get_datetime("linkedAt").is_ok());
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn orcid_receipt_rejects_corrupt_amounts() {
    let (env, db) = mongo_fixture().await;
    let a = Application::new(defaults(), &env).await.unwrap();
    let bindings = a.store.durable_collection(COLLECTION);
    bindings
        .insert_one(doc! {"_id":"bad","orcid":FIRST,"linkedAt":DateTime::now(),"reward":-1})
        .await
        .unwrap();
    assert!(read(&a, "bad").await.is_err());
    db.drop().await.unwrap();
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn orcid_receipt_cost_and_cardinality() {
    use std::time::Instant;
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env).await.unwrap();
    let mut samples = Vec::new();
    for n in 0..100 {
        let prefix = format!("0000-0000-0000-{n:03}");
        let id = "0123456789X"
            .chars()
            .map(|c| format!("{prefix}{c}"))
            .find(|id| papers::orcid(id).is_some())
            .unwrap();
        samples.push((format!("subject-{n}"), id));
    }
    for phase in ["first", "replay", "read"] {
        let mut micros = Vec::new();
        for (key, id) in &samples {
            let start = Instant::now();
            if phase == "read" {
                let stored = read(&app, key).await.unwrap().unwrap();
                assert_eq!(&stored.orcid, id);
                assert_eq!(stored.reward, 100);
            } else {
                assert!(bind(&app, key, id).await.unwrap());
            }
            micros.push(start.elapsed().as_micros());
        }
        micros.sort_unstable();
        println!(
            "orcid {phase} n=100 p50={}us p95={}us",
            micros[49], micros[94]
        );
    }
    let rows = db.collection::<Document>(COLLECTION);
    assert_eq!(rows.count_documents(doc! {}).await.unwrap(), 100);
    db.drop().await.unwrap();
}
