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
    verified_prs: i64,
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

pub(super) async fn scheduled_refresh(app: &Application) {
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
    let author = doc! {
        "author.githubId": {"$regex": proofs::GITHUB_ID_PATTERN},
        "author.login": {"$ne": ""},
        "$expr": {"$and": [
            {"$eq": [{"$type": "$author.githubId"}, "string"]},
            {"$eq": [{"$type": "$author.login"}, "string"]},
        ]},
        // A GitHub ID is an unsigned 64-bit integer encoded as a canonical decimal string.
        "$or": [
            {"author.githubId": {"$regex": r"^[0-9]{1,19}\z"}},
            {"author.githubId": {"$lte": u64::MAX.to_string()}},
        ]
    };
    let mut stages = contributions::verified_prs(author, doc! {"_id": 0, "problemId": 1});
    stages.extend([
        doc! {"$group": {
            "_id": "$githubId",
            "verifiedPrs": {"$sum": 1_i64},
            "login": {"$top": {
                "sortBy": {"numericRun": -1, "runAttempt": -1, "login": 1},
                "output": "$login"
            }}
        }},
        doc! {"$set": {"numericId": {"$toDecimal": "$_id"}}},
        doc! {"$sort": {"verifiedPrs": -1, "numericId": 1}},
        doc! {"$limit": LIMIT},
        doc! {"$project": {"_id": 0, "githubId": "$_id", "login": 1, "verifiedPrs": 1}},
    ]);
    let entries = database
        .collection::<Document>(store::PROOF_RECORDS)
        .aggregate(stages)
        .with_type::<LeaderboardEntry>()
        .collation(problems::catalog_collation())
        .max_time(Duration::from_secs(3))
        .await?
        .try_collect()
        .await?;
    Ok(entries)
}

/// Rank public proof contributors by distinct verified PRs, refreshed in ten-minute UTC windows.
#[utoipa::path(get, path = "/api/v1/leaderboard", operation_id = "getContributorLeaderboard",
    responses((status = 200, description = "Top 100 contributors by verified PR count, then numeric GitHub ID", body = Leaderboard),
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
