use super::*;
use futures_util::TryStreamExt;
use kameo::{
    actor::{ActorRef, Spawn},
    error::SendError,
    message::{Context, Message},
    Actor,
};
use mongodb::{
    bson::{doc, DateTime, Document},
    Database,
};
use serde::{Deserialize, Serialize};
use std::future::Future;
use summer_job::JobScheduler;
use tokio::sync::watch;
use utoipa::ToSchema;

const WINDOW_MS: i64 = 600_000;
const LIMIT: i64 = 100;
const BAD_DATA: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "leaderboard_unavailable");

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct LeaderboardEntry {
    github_id: String,
    login: String,
    accepted_solutions: i64,
}

#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Leaderboard {
    /// UTC time at which this successful read began.
    #[schema(format = DateTime)]
    updated_at: String,
    entries: Vec<LeaderboardEntry>,
}

pub(super) struct ContributorBoard {
    worker: ActorRef<BoardWorker>,
    recovery_due: tokio::sync::Notify,
    latest: watch::Receiver<Option<(i64, Leaderboard)>>,
}

impl ContributorBoard {
    pub(super) fn new(database: Database) -> Self {
        let (published, latest) = watch::channel(None);
        Self {
            worker: BoardWorker::spawn(BoardWorker {
                database,
                published,
            }),
            latest,
            recovery_due: tokio::sync::Notify::new(),
        }
    }

    pub(super) async fn stop(&self) -> std::result::Result<(), Box<dyn Error>> {
        self.worker.stop_gracefully().await?;
        self.worker.wait_for_shutdown().await;
        Ok(())
    }
}

#[derive(Actor)]
struct BoardWorker {
    database: Database,
    published: watch::Sender<Option<(i64, Leaderboard)>>,
}

struct Refresh(DateTime);

impl Message<Refresh> for BoardWorker {
    type Reply = Result<()>;

    async fn handle(
        &mut self,
        Refresh(at): Refresh,
        _: &mut Context<Self, Self::Reply>,
    ) -> Self::Reply {
        let query = tokio::time::timeout(Duration::from_secs(8), ranked_entries(&self.database));
        publish(&self.published, at, async {
            query.await.map_err(|_| BAD_DATA)?
        })
        .await
    }
}

async fn publish(
    published: &watch::Sender<Option<(i64, Leaderboard)>>,
    at: DateTime,
    read: impl Future<Output = Result<Vec<LeaderboardEntry>>>,
) -> Result<()> {
    let window = at.timestamp_millis().div_euclid(WINDOW_MS);
    if published
        .borrow()
        .as_ref()
        .is_some_and(|(last, _)| *last >= window)
    {
        return Ok(());
    }
    let snapshot = Leaderboard {
        updated_at: at.try_to_rfc3339_string().map_err(|_| BAD_DATA)?,
        entries: read.await?,
    };
    published.send_replace(Some((window, snapshot)));
    Ok(())
}

pub(super) async fn refresh(app: &Application, at: DateTime) -> Result<()> {
    app.leaderboard
        .worker
        .ask(Refresh(at))
        .await
        .map_err(|error| match error {
            SendError::HandlerError(cause) => cause,
            _ => BAD_DATA,
        })
}

pub(super) async fn run_recovery(app: &App) {
    loop {
        app.leaderboard.recovery_due.notified().await;
        if let Err(error) = proofs::recover_accepted_solutions(app).await {
            eprintln!("First solution recovery failed: {error:?}");
        }
    }
}

pub(super) async fn scheduled_refresh(app: &App) {
    app.leaderboard.recovery_due.notify_one();
    if let Err(error) = refresh(app, DateTime::now()).await {
        eprintln!("Contributor leaderboard refresh failed: {error:?}");
    }
}

pub(super) async fn start_schedule(
    scheduler: &JobScheduler,
    app: &App,
) -> std::result::Result<(), Box<dyn Error>> {
    let source = app.clone();
    // Summer's Job::cron uses local time. Its scheduler's native constructor uses UTC.
    let job = tokio_cron_scheduler::Job::new_async("0 */10 * * * *", move |_, _| {
        let app = source.clone();
        Box::pin(async move { scheduled_refresh(&app).await })
    })?;
    scheduler.add(job).await?;
    scheduler.start().await?;
    Ok(())
}

async fn ranked_entries(database: &Database) -> Result<Vec<LeaderboardEntry>> {
    let mut published = problems::ready();
    published.insert("acceptedSolution.proofId", doc! {"$type": "objectId"});
    let stages = [
        doc! {"$match": published},
        proofs::with_accepted_solution(),
        doc! {"$unwind": "$acceptedSolutionReceipt"},
        doc! {"$replaceWith": "$acceptedSolutionReceipt"},
        doc! {"$set": {"numericRun": {"$toDecimal": "$runId"}}},
        doc! {"$group": {
            "_id": "$author.githubId",
            "acceptedSolutions": {"$sum": 1_i64},
            "login": {"$top": {
                "sortBy": {"numericRun": -1, "runAttempt": -1, "author.login": 1},
                "output": "$author.login"
            }}
        }},
        doc! {"$set": {"numericId": {"$toDecimal": "$_id"}}},
        doc! {"$sort": {"acceptedSolutions": -1, "numericId": 1}},
        doc! {"$limit": LIMIT},
        doc! {"$project": {"_id": 0, "githubId": "$_id", "login": 1, "acceptedSolutions": 1}},
    ];
    let entries = database
        .collection::<Document>("proofProblems")
        .aggregate(stages)
        .with_type::<LeaderboardEntry>()
        .collation(problems::catalog_collation())
        .max_time(Duration::from_secs(3))
        .await?
        .try_collect()
        .await?;
    Ok(entries)
}

/// Rank public proof contributors by first accepted solutions, refreshed in ten-minute UTC windows.
#[utoipa::path(get, path = "/api/v1/leaderboard", operation_id = "getContributorLeaderboard",
    responses((status = 200, description = "Top 100 contributors by first accepted solution count, then numeric GitHub ID", body = Leaderboard),
        (status = 503, description = "The first successful snapshot is not yet available")))]
pub(super) async fn read(State(app): State<App>) -> Result<Json<Leaderboard>> {
    app.leaderboard
        .latest
        .borrow()
        .as_ref()
        .map(|(_, board)| Json(board.clone()))
        .ok_or(BAD_DATA)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scheduled_refresh_retains_the_last_success_until_the_next_success() {
        let (published, latest) = watch::channel(None);
        let old = DateTime::from_millis(599_999);
        let next = DateTime::from_millis(600_000);
        assert!(latest.borrow().is_none());
        publish(&published, old, async { Ok(vec![]) })
            .await
            .unwrap();
        // A duplicate tick in the same window must not execute its query.
        publish(&published, old, async { panic!("duplicate query") })
            .await
            .unwrap();
        assert!(publish(&published, next, async { Err(BAD_DATA) })
            .await
            .is_err());
        assert_eq!(
            latest.borrow().as_ref().unwrap().1.updated_at,
            old.try_to_rfc3339_string().unwrap()
        );
        publish(&published, next, async { Ok(vec![]) })
            .await
            .unwrap();
        assert_eq!(
            latest.borrow().as_ref().unwrap().1.updated_at,
            next.try_to_rfc3339_string().unwrap()
        );
    }
}
