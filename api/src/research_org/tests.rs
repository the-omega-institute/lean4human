use super::*;
use crate::{
    auth::tests::{defaults, mongo_fixture},
    test_http::call,
};
use mongodb::bson::oid::ObjectId;

#[test]
fn tied_places_use_competition_ranking_and_hidden_teams_do_not_take_places() {
    assert_eq!(
        publication_policy::revisions::contributor_rank(2, 1, true),
        1
    );
    assert_eq!(
        publication_policy::revisions::contributor_rank(3, 1, false),
        3
    );
    assert!(!policy::visible(true, false, true));
    assert!(!policy::visible(false, true, true));
    assert!(!policy::visible(true, true, false));
    assert!(policy::visible(true, true, true));
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn withdrawn_grants_hide_details_and_recompute_places_without_next_snapshot() {
    let (env, db) = mongo_fixture().await;
    let app = Application::new(defaults(), &env).await.unwrap();
    app.research_board.wait_for_startup().await;
    let profiles = db.collection::<Document>(PROFILES);
    let affiliations = db.collection::<Document>(AFFILIATIONS);
    let contributions = db.collection::<Document>(CONTRIBUTIONS);
    let problems = db.collection::<Document>("proofProblems");
    let mut ids = vec![];
    for (i, count) in [2, 2, 1].into_iter().enumerate() {
        let id = ObjectId::new().to_hex();
        ids.push(id.clone());
        profiles
            .insert_one(doc! {"_id":&id,"published":true,"listed":true,
            "name":format!("lab {i}"),"issuer":"private","organizationId":&id})
            .await
            .unwrap();
        let github = format!("{}", i + 1);
        affiliations
            .insert_one(doc! {"subject":&github,"issuer":"private","terms":[
            {"id":&id,"publicId":&id,"githubId":&github,"shared":true}]})
            .await
            .unwrap();
        for j in 0..count {
            let problem = format!("L4H-20261209-12000{j}-ABC{i}-Formal");
            let receipt = ObjectId::new();
            problems.insert_one(doc!{"stage":"ready","problemId":&problem,
                "acceptedSolution":{"proofId":receipt},"publicEvidence":{"acceptedProof":{"author":{"githubId":&github}}}}).await.unwrap();
            contributions.insert_one(doc! {"_id":problem,"termId":&id,"publicId":&id,"receiptId":receipt,
                "githubId":&github,"login":"discoverer","title":"theorem","verifiedAt":DateTime::now(),
                "verdict":"proved","category":"formalizations"}).await.unwrap();
        }
    }
    app.research_board
        .ask(snapshots::RefreshAt(DateTime::from_millis(
            DateTime::now().timestamp_millis() + snapshots::WINDOW_MS,
        )))
        .await
        .unwrap();
    let board = "/api/v1/research-organizations/leaderboard";
    let path = format!("/api/v1/research-organizations/{}", ids[0]);
    let read = async |path: &str, expected: StatusCode| {
        let (status, headers, body) = call(
            &app,
            axum::http::Method::GET,
            path,
            HeaderMap::new(),
            Value::Null,
        )
        .await;
        assert_eq!(status, expected, "{body}");
        assert_eq!(headers["cache-control"], "no-store");
        assert!(!body.to_string().contains("private"));
        body
    };
    let before = read(board, StatusCode::OK).await;
    assert_eq!(before["formalizations"][1]["rank"], 1);
    assert_eq!(before["formalizations"][2]["rank"], 3);
    assert_eq!(before["openResolutions"], json!([]));
    assert_eq!(read(&path, StatusCode::OK).await["total"], 2);
    affiliations
        .update_one(
            doc! {"terms.id":&ids[0]},
            doc! {"$set":{"terms.0.shared":false}},
        )
        .await
        .unwrap();
    let after = read(board, StatusCode::OK).await;
    assert_eq!(after["formalizations"].as_array().unwrap().len(), 2);
    assert_eq!(after["formalizations"][1]["rank"], 2);
    assert_eq!(read(&path, StatusCode::OK).await["total"], 0);
    profiles
        .update_one(doc! {"_id":&ids[0]}, doc! {"$set":{"published":false}})
        .await
        .unwrap();
    read(&path, StatusCode::NOT_FOUND).await;
    db.drop().await.unwrap();
}
