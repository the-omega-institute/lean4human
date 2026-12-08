//! Cross-replica invalidation of public statistics on standalone or replicated MongoDB.
use crate::{
    catalog_policy::advances_window,
    snapshots::{PeriodicSnapshot, RefreshChanged, SnapshotSource},
    App, Result,
};
use kameo::actor::ActorRef;
use mongodb::{
    bson::{doc, DateTime, Document},
    Database,
};
use std::{sync::Arc, time::Duration};
use summer::tracing;
use tokio::{
    sync::{oneshot, watch},
    time::{self, MissedTickBehavior},
};

pub(crate) const COLLECTION: &str = "catalogSnapshots";
pub(crate) const OVERVIEW: &str = "overview";
const OBSERVE_EVERY: Duration = Duration::from_secs(2);
const HOT: &str = "hotRevision";
const BOARD: &str = "boardRevision";
pub(crate) const LEDGER: &str = "ledgerRevision";

#[derive(Debug)]
pub(crate) enum Change {
    Hot,
    Catalog,
    Inscription,
    Metadata,
    Withdrawal,
}

impl Change {
    fn increments(&self) -> Document {
        match self {
            Self::Hot => doc! {HOT: 1_i64},
            Self::Catalog => doc! {HOT: 1_i64, LEDGER: 1_i64},
            Self::Inscription => doc! {BOARD: 1_i64, LEDGER: 1_i64},
            Self::Metadata => doc! {HOT: 1_i64, BOARD: 1_i64},
            Self::Withdrawal => doc! {HOT: 1_i64, BOARD: 1_i64, LEDGER: 1_i64},
        }
    }
}

// The business write is already committed. Periodic source reads also cover a
// crash between the writes or an unavailable marker document.
pub(crate) async fn record(db: &Database, change: Change) {
    let result = crate::store::durable_collection(db, COLLECTION)
        .update_one(doc! {"_id": OVERVIEW}, doc! {"$inc": change.increments()})
        .upsert(true)
        .await;
    if let Err(error) = result {
        tracing::warn!(event = "public_stats_marker_failed", ?change, %error);
    }
}

pub(crate) async fn hot_revision(db: &Database) -> Result<i64> {
    let row = crate::store::durable_collection(db, COLLECTION)
        .find_one(doc! {"_id": OVERVIEW})
        .projection(doc! {HOT: 1, "_id": 0})
        .await?;
    Ok(row
        .as_ref()
        .and_then(|doc| doc.get_i64(HOT).ok())
        .unwrap_or(0))
}

type Observation = Result<Option<Arc<Document>>>;

async fn observe(app: &App, updates: watch::Sender<Observation>) {
    let rows = app.store.durable_collection(COLLECTION);
    let mut ticks = time::interval(OBSERVE_EVERY);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        let row = rows.find_one(doc! {"_id": OVERVIEW}).await;
        if let Err(error) = &row {
            tracing::warn!(event = "public_stats_read_failed", %error);
        }
        let _ = updates.send_replace(row.map(|row| row.map(Arc::new)).map_err(Into::into));
    }
}

async fn sync_board<S: SnapshotSource>(
    mut updates: watch::Receiver<Observation>,
    board: &ActorRef<PeriodicSnapshot<S>>,
    field: &'static str,
) {
    // The actor owns its startup snapshot. A positive revision on the first
    // read may include a write made while that snapshot was being computed.
    let mut applied = 0;
    while updates.changed().await.is_ok() {
        let Ok(Some(row)) = updates.borrow_and_update().clone() else {
            continue;
        };
        let revision = row.get_i64(field).unwrap_or(0);
        if advances_window(Some(applied), revision) {
            match board.ask(RefreshChanged(revision)).await {
                Ok(()) => applied = revision,
                Err(error) => tracing::warn!(
                    event = "public_board_refresh_failed",
                    field,
                    revision,
                    ?error
                ),
            }
        }
    }
}

async fn sync_ledger(
    app: &App,
    mut updates: watch::Receiver<Observation>,
    first: oneshot::Sender<()>,
) {
    let mut first = Some(first);
    while updates.changed().await.is_ok() {
        let row = updates.borrow_and_update().clone();
        let result = match row {
            Ok(row) => {
                app.catalog_overview
                    .sync(DateTime::now(), row.as_deref())
                    .await
            }
            Err(error) => Err(error),
        };
        if let Err(error) = result {
            app.catalog_overview.feed.failed();
            tracing::warn!(event = "catalog_overview_refresh_failed", code = error.1);
        }
        if let Some(first) = first.take() {
            let _ = first.send(());
        }
    }
}

// Each consumer keeps the latest observed row while its own aggregation
// runs. A slow or failed aggregation cannot hold up either of the other feeds.
pub(crate) async fn run(app: &App, first: oneshot::Sender<()>) {
    let (observations, updates) = watch::channel(Ok(None));
    tokio::join!(
        observe(app, observations),
        sync_board(updates.clone(), &app.hot_problems, HOT),
        sync_board(updates.clone(), &app.leaderboard, BOARD),
        sync_ledger(app, updates, first),
    );
}
