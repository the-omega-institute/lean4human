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

// verus-boundary 87266a1cd8708140aaf90c4280c8378eee18df3612ca7a7940ab9fb7b937867a Obtain the dedicated durable MongoDB honors collection from the store.
fn collection(store: &store::Store) -> Collection<Document> {
    store.durable_collection(COLLECTION)
}

// verus-boundary 8723d81171177408e16670638b53e36cac9f69a8c82994485188c98bef9c16f7 Install the author and verification-time index in MongoDB.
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

// verus-boundary 05f28a2f93ae85bcd73023bf622d12c3e84006627036e59fb44060610887cef8 Return the MongoDB majority-read session's observed operation time.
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

// verus-boundary 0593018f0a44421f67169981483e32831e4758571534605640a6987651de8069 Atomically increment and decode the MongoDB projection revision.
async fn next_revision(store: &store::Store) -> Result<i64> {
    collection(store)
        .find_one_and_update(doc! {"_id": REVISION}, doc! {"$inc": {"value": 1_i64}})
        .upsert(true)
        .return_document(ReturnDocument::After)
        .await?
        .and_then(|row| row.get_i64("value").ok())
        .ok_or(UNAVAILABLE)
}

// verus-boundary 411eee94542202084e4927968c7cad5de282114b59e5ccc420a8ca356b2a4f2c Write a versioned MongoProjection record and map its driver error.
async fn put(projection: &MongoProjection, id: &str, revision: i64, fields: Value) -> Result<()> {
    projection.put(id, revision, fields).await.map_err(|error| {
        tracing::warn!(event = "honors_projection_write_failed", %error, problem_id = id);
        UNAVAILABLE
    })
}

// verus-boundary 0d0c377a0bb7cb4c2d7af366b8a3e47c3a24a8eac173d9de29ba6732e6dc7033 Read and collect the optional author projection with the MongoDB driver.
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

// verus-boundary 82378a5c3d6032615f49066fa59f4cf10f3c7fe52f3eb7018807c2f29a4c3e81 Convert materializable catalog rows into the ID-to-JSON map required by MongoProjection.
fn by_problem(rows: &[proofs::CatalogRow]) -> HashMap<&str, Value> {
    rows.iter()
        .filter_map(|row| Some((row.problem_id(), row.materialized_fields()?)))
        .collect()
}

impl HonorsProjection {
    // verus-boundary 61d664738dbac438bd5212ba08c3a9f82dbebce2279028cabad31a8bbda8f118 Read the materialized collection between source timestamp observations.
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

    // verus-boundary 0ee8961a83a2205ab1d9f15abf1560c50f66c0aca2f93608decb1fbc44c24a78 Reconcile stored projection rows and update the verified stamp only after comparing both database views.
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

    // verus-boundary 05f757f3bd161ccce0ce849135434591c34c5c3c64536048820b01d4a8518c5d Read one canonical problem projection and persist its fields at a newly allocated revision.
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

// verus-boundary 2697e71594dbe8b046b13f3b37d6b6525b6ab370c714b9d511f9c701acc1d1fc Notify the affected Kameo consumers after the MongoDB projection changes.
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
    notify_board(app).await;
}

// verus-boundary 8e7b18590855a70d4a55079cfc82d89c4d2e900230e6231b949fb866e381c260 Wake the configured shared or process-local publisher after a change to the MongoDB honors projection.
async fn notify_board(app: &App) {
    if app.public_stats.enabled() {
        app.public_stats
            .changed(crate::stats_redis::FeedKind::Honors)
            .await;
    } else {
        let _ = app.leaderboard.tell(leaderboard::HonorsChanged).await;
    }
}

// verus-boundary 8a5deae0929079c2d933ae2c84bb6e6f8faadfdb4b603f9f0a2f96afe82a7f89 Wake the reconciliation task through its Tokio notification handle.
pub(crate) fn request_rebuild(app: &App) {
    app.store.honors_projection.reconcile.notify_one();
}

// verus-boundary 3d05b153215cc40a783de757296c6af090649d5f2cee7640ab6974cefaf6b012 Drive MongoDB rebuilds and wake leaderboard readers through Kameo.
pub(crate) async fn run(app: &App) {
    loop {
        match app.store.honors_projection.rebuild(&app.store).await {
            Ok(count) => tracing::info!(event = "honors_projection_rebuilt", count),
            Err(error) => {
                tracing::warn!(event = "honors_projection_rebuild_failed", code = error.1)
            }
        }
        notify_board(app).await;
        app.store.honors_projection.reconcile.notified().await;
    }
}
