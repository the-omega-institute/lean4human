use super::*;
use chrono_kameo_es::projection::{MongoProjection, ProjectionStore};
use futures_util::{stream, StreamExt, TryStreamExt};
use mongodb::{
    bson::{doc, Document, Timestamp},
    options::ReturnDocument,
    Collection, IndexModel,
};
use std::collections::HashMap;
use tokio::sync::{Notify, RwLock};

const COLLECTION: &str = "honorsAcceptedSolutions";
const REVISION: &str = "revision";
const UNAVAILABLE: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "honors_projection_unavailable",
);

#[derive(Default)]
pub(crate) struct HonorsProjection {
    verified_at: RwLock<Option<Timestamp>>,
    reconcile: Notify,
}

fn collection(store: &store::Store) -> Collection<Document> {
    store.durable_collection(COLLECTION)
}

pub(crate) async fn initialize_index(store: &store::Store) -> Result<()> {
    collection(store)
        .create_index(
            IndexModel::builder()
                .keys(doc! {"githubId": 1, "verifiedAt": -1, "_id": 1})
                .build(),
        )
        .await?;
    Ok(())
}

pub(crate) async fn stamp(store: &store::Store, github_id: &str) -> Result<Option<Timestamp>> {
    // A covered majority read observes primary writes, including direct edits
    // to existing proofs and problems that leave their IDs unchanged.
    let mut session = store.db.client().start_session().await?;
    store
        .durable_collection(store::PROOF_RECORDS)
        .find_one(doc! {"author.githubId": github_id})
        .projection(doc! {"_id": 0, "author.githubId": 1})
        .max_time(problems::MAX_TIME)
        .session(&mut session)
        .await?;
    Ok(session.operation_time())
}

async fn next_revision(store: &store::Store) -> Result<i64> {
    collection(store)
        .find_one_and_update(doc! {"_id": REVISION}, doc! {"$inc": {"value": 1_i64}})
        .upsert(true)
        .return_document(ReturnDocument::After)
        .await?
        .and_then(|row| row.get_i64("value").ok())
        .ok_or(UNAVAILABLE)
}

async fn put(projection: &MongoProjection, id: &str, revision: i64, fields: Value) -> Result<()> {
    projection.put(id, revision, fields).await.map_err(|error| {
        tracing::warn!(event = "honors_projection_write_failed", %error, problem_id = id);
        UNAVAILABLE
    })
}

async fn materialized(store: &store::Store, github_id: Option<&str>) -> Result<Vec<Document>> {
    let filter = github_id.map_or_else(
        || doc! {"githubId": {"$gt": ""}},
        |id| doc! {"githubId": id},
    );
    Ok(collection(store)
        .find(filter)
        .max_time(problems::MAX_TIME)
        .await?
        .try_collect()
        .await?)
}

fn by_problem(rows: &[proofs::CatalogRow]) -> HashMap<&str, Value> {
    rows.iter()
        .filter_map(|row| Some((row.problem_id(), row.materialized_fields()?)))
        .collect()
}

impl HonorsProjection {
    pub(crate) async fn read(
        &self,
        store: &store::Store,
        github_id: Option<&str>,
        observed: Option<Timestamp>,
    ) -> Option<Vec<proofs::CatalogRow>> {
        let observed = observed?;
        if *self.verified_at.read().await != Some(observed) {
            return None;
        }
        let rows = materialized(store, github_id).await.ok()?;
        if stamp(store, github_id.unwrap_or("0")).await.ok()? != Some(observed) {
            return None;
        }
        rows.into_iter()
            .map(proofs::CatalogRow::read_materialized)
            .collect()
    }

    pub(crate) async fn rebuild(&self, store: &store::Store) -> Result<usize> {
        let revision = next_revision(store).await?;
        let projection = MongoProjection(collection(store));
        let old = proofs::flat_find(
            &projection.0,
            doc! {"githubId": {"$gt": ""}},
            doc! {"_id": 1},
        )
        .await?;
        let rows = proofs::project_catalog(store, true).await?;
        let mut updated = by_problem(&rows);
        let count = updated.len();
        for id in old.iter().filter_map(|row| row.get_str("_id").ok()) {
            // An invalidated row keeps only its version guard, so an older
            // worker cannot bring the removed accepted solution back.
            updated.entry(id).or_insert_with(|| json!({}));
        }
        stream::iter(updated)
            .map(Ok)
            .try_for_each_concurrent(4, |(id, fields)| put(&projection, id, revision, fields))
            .await?;

        // The revision orders writers. A separate majority-read stamp proves
        // that a persisted projection still matches the source on this replica.
        if let Some(before) = stamp(store, "0").await? {
            let (source, saved) = tokio::try_join!(
                proofs::project_catalog(store, true),
                materialized(store, None)
            )?;
            let source = by_problem(&source);
            let same = source.len() == saved.len()
                && saved.into_iter().all(|mut row| {
                    let id = row
                        .remove("_id")
                        .and_then(|id| id.as_str().map(str::to_owned));
                    row.remove("revision");
                    id.as_deref().and_then(|id| source.get(id))
                        == serde_json::to_value(row).ok().as_ref()
                });
            if same && stamp(store, "0").await? == Some(before) {
                *self.verified_at.write().await = Some(before);
            }
        }
        Ok(count)
    }

    pub(crate) async fn update(&self, store: &store::Store, problem_id: &str) -> Result<()> {
        let revision = next_revision(store).await?;
        let row = proofs::project_problem(store, problem_id).await?;
        let projection = MongoProjection(collection(store));
        let fields = row
            .and_then(|row| row.materialized_fields())
            .unwrap_or_else(|| json!({}));
        put(&projection, problem_id, revision, fields).await
    }
}

pub(crate) async fn changed(app: &App, problem_id: &str) {
    let update = app.store.honors_projection.update(&app.store, problem_id);
    match tokio::time::timeout(problems::MAX_TIME, update).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(
            event = "honors_projection_update_failed",
            problem_id,
            code = error.1
        ),
        Err(_) => tracing::warn!(event = "honors_projection_update_timeout", problem_id),
    }
    let _ = app
        .contributor_profiles
        .tell(contributors::InvalidateProfiles)
        .await;
    let _ = app.leaderboard.tell(leaderboard::HonorsChanged).await;
}

pub(crate) fn request_rebuild(app: &App) {
    app.store.honors_projection.reconcile.notify_one();
}

pub(crate) async fn run(app: &App) {
    loop {
        match app.store.honors_projection.rebuild(&app.store).await {
            Ok(count) => tracing::info!(event = "honors_projection_rebuilt", count),
            Err(error) => {
                tracing::warn!(event = "honors_projection_rebuild_failed", code = error.1)
            }
        }
        let _ = app.leaderboard.tell(leaderboard::HonorsChanged).await;
        app.store.honors_projection.reconcile.notified().await;
    }
}
