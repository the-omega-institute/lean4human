use super::*;
use crate::tags::PROVED_IN_SOURCE;
use futures_util::TryStreamExt;
use kameo::{
    actor::{ActorRef, WeakActorRef},
    error::{ActorStopReason, Infallible},
    message::{Context, Message},
    Actor,
};
use mongodb::{
    bson::{doc, DateTime, Document},
    Database,
};
use serde::{Deserialize, Serialize};
use std::future::Future;
use tokio::task::JoinHandle;
use utoipa::ToSchema;

const WINDOW_MS: i64 = 600_000;
const LIMIT: i64 = 100;
const BAD_DATA: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "leaderboard_unavailable");

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct LeaderboardEntry {
    github_id: String,
    login: String,
    /// All first accepted solutions, including problems with missing or conflicting form tags.
    accepted_solutions: i64,
    /// First accepted solutions to problems tagged as proved in the original source.
    formalizations: i64,
    /// First accepted solutions to problems tagged as conjectures or open questions.
    open_resolutions: i64,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct CategoryEntry {
    github_id: String,
    login: String,
    /// Number of first accepted solutions in this category.
    count: i64,
}

#[derive(Clone, Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Rankings {
    /// Overall top 100 by accepted solution count.
    entries: Vec<LeaderboardEntry>,
    /// Top 100 with a positive count of solutions to results proved in the original source.
    formalizations: Vec<CategoryEntry>,
    /// Top 100 with a positive count of solutions to original conjectures or open questions.
    open_resolutions: Vec<CategoryEntry>,
}

#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Leaderboard {
    /// UTC time at which this successful read began.
    #[schema(format = DateTime)]
    updated_at: String,
    #[serde(flatten)]
    rankings: Rankings,
}

pub(super) struct ContributorBoard {
    database: Database,
    snapshots: Snapshots,
    wakeup: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Snapshots {
    latest: Option<Leaderboard>,
    attempted_window: Option<i64>,
}

impl Snapshots {
    async fn update(
        &mut self,
        at: DateTime,
        load: impl Future<Output = Result<Rankings>>,
    ) -> Result<()> {
        let window = at.timestamp_millis().div_euclid(WINDOW_MS);
        if self.attempted_window.is_some_and(|last| last >= window) {
            return Ok(());
        }
        self.attempted_window = Some(window);
        self.latest = Some(Leaderboard {
            updated_at: at.try_to_rfc3339_string().map_err(|_| BAD_DATA)?,
            rankings: load.await?,
        });
        Ok(())
    }

    fn until_next(&self, now: DateTime) -> Duration {
        let millis = now.timestamp_millis();
        if self
            .attempted_window
            .is_none_or(|last| last < millis.div_euclid(WINDOW_MS))
        {
            return Duration::ZERO;
        }
        Duration::from_millis((WINDOW_MS - millis.rem_euclid(WINDOW_MS)) as u64)
    }
}

struct Refresh;
struct GetSnapshot;

impl Actor for ContributorBoard {
    type Args = Database;
    type Error = Infallible;

    async fn on_start(
        database: Database,
        actor: ActorRef<Self>,
    ) -> std::result::Result<Self, Infallible> {
        let mut board = Self {
            database,
            snapshots: Snapshots::default(),
            wakeup: None,
        };
        board.refresh_and_schedule(&actor).await;
        Ok(board)
    }

    async fn on_stop(
        &mut self,
        _: WeakActorRef<Self>,
        _: ActorStopReason,
    ) -> std::result::Result<(), Infallible> {
        if let Some(wakeup) = self.wakeup.take() {
            wakeup.abort();
            let _ = wakeup.await;
        }
        Ok(())
    }
}

impl ContributorBoard {
    async fn refresh(&mut self, at: DateTime) -> Result<()> {
        let query = tokio::time::timeout(Duration::from_secs(8), ranked_entries(&self.database));
        self.snapshots
            .update(at, async { query.await.map_err(|_| BAD_DATA)? })
            .await
    }

    async fn refresh_and_schedule(&mut self, actor: &ActorRef<Self>) {
        if let Err(error) = self.refresh(DateTime::now()).await {
            eprintln!("Contributor leaderboard refresh failed: {error:?}");
        }
        let delay = self.snapshots.until_next(DateTime::now());
        let actor = actor.downgrade();
        // A sleeping sender must release the actor when its last external owner disappears.
        self.wakeup = Some(tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            if let Some(actor) = actor.upgrade() {
                let _ = actor.tell(Refresh).await;
            }
        }));
    }
}

impl Message<Refresh> for ContributorBoard {
    type Reply = ();

    async fn handle(&mut self, _: Refresh, context: &mut Context<Self, ()>) {
        self.refresh_and_schedule(context.actor_ref()).await;
    }
}

impl Message<GetSnapshot> for ContributorBoard {
    type Reply = Result<Leaderboard>;

    async fn handle(&mut self, _: GetSnapshot, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        self.snapshots.latest.clone().ok_or(BAD_DATA)
    }
}

fn category_ranking(count: &str) -> Vec<Document> {
    vec![
        doc! {"$match": {count: {"$gt": 0}}},
        doc! {"$sort": {count: -1, "numericId": 1}},
        doc! {"$limit": LIMIT},
        doc! {"$project": {"_id": 0, "githubId": "$_id", "login": 1, "count": format!("${count}")}},
    ]
}

async fn ranked_entries(database: &Database) -> Result<Rankings> {
    let mut published = problems::ready();
    published.insert("acceptedSolution.proofId", doc! {"$type": "objectId"});
    let form_keys = doc! {"$map": {
        "input": {"$filter": {
            "input": {"$cond": [{"$isArray": "$tags"}, "$tags", []]},
            "as": "tag", "cond": {"$eq": ["$$tag.category", "form"]}
        }},
        "as": "tag", "in": "$$tag.key"
    }};
    let stages = [
        doc! {"$match": published},
        proofs::with_accepted_solution(),
        doc! {"$unwind": "$acceptedSolutionReceipt"},
        doc! {"$project": {
            "author": "$acceptedSolutionReceipt.author",
            "numericRun": {"$toDecimal": "$acceptedSolutionReceipt.runId"},
            "runAttempt": "$acceptedSolutionReceipt.runAttempt",
            "formKeys": form_keys
        }},
        doc! {"$set": {
            "provedInSource": {"$in": [PROVED_IN_SOURCE, "$formKeys"]},
            "openInSource": {"$or": [
                {"$in": ["open-question", "$formKeys"]}, {"$in": ["conjecture", "$formKeys"]}
            ]}
        }},
        doc! {"$group": {
            "_id": "$author.githubId",
            "acceptedSolutions": {"$sum": 1_i64},
            "formalizations": {"$sum": {"$cond": [
                {"$and": ["$provedInSource", {"$not": ["$openInSource"]}]}, 1_i64, 0_i64
            ]}},
            "openResolutions": {"$sum": {"$cond": [
                {"$and": ["$openInSource", {"$not": ["$provedInSource"]}]}, 1_i64, 0_i64
            ]}},
            "login": {"$top": {
                "sortBy": {"numericRun": -1, "runAttempt": -1, "author.login": 1},
                "output": "$author.login"
            }}
        }},
        doc! {"$set": {"numericId": {"$toDecimal": "$_id"}}},
        doc! {"$facet": {
            "entries": [
                {"$sort": {"acceptedSolutions": -1, "numericId": 1}},
                {"$limit": LIMIT},
                {"$project": {
                    "_id": 0, "githubId": "$_id", "login": 1, "acceptedSolutions": 1,
                    "formalizations": 1, "openResolutions": 1
                }}
            ],
            "formalizations": category_ranking("formalizations"),
            "openResolutions": category_ranking("openResolutions")
        }},
    ];
    database
        .collection::<Document>("proofProblems")
        .aggregate(stages)
        .with_type::<Rankings>()
        .collation(problems::catalog_collation())
        .max_time(Duration::from_secs(3))
        .await?
        .try_next()
        .await?
        .ok_or(BAD_DATA)
}

/// Rank public proof contributors by first accepted solutions, refreshed in ten-minute UTC windows.
#[utoipa::path(get, path = "/api/v1/leaderboard", operation_id = "getContributorLeaderboard",
    responses((status = 200, description = "Independent top 100 contributors per category by positive count, plus the overall top 100. Ties are ordered by ascending numeric GitHub ID.", body = Leaderboard),
        (status = 503, description = "The first successful snapshot is not yet available")))]
pub(super) async fn read(State(app): State<App>) -> Result<Json<Leaderboard>> {
    app.leaderboard
        .ask(GetSnapshot)
        .await
        .map(Json)
        .map_err(|_| BAD_DATA)
}

#[cfg(test)]
#[derive(Debug)]
pub(crate) struct RefreshAt(pub(crate) DateTime);

#[cfg(test)]
impl Message<RefreshAt> for ContributorBoard {
    type Reply = Result<()>;

    async fn handle(&mut self, at: RefreshAt, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        self.refresh(at.0).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: i64, minute: i64, second: i64) -> DateTime {
        DateTime::from_millis(((hour * 60 + minute) * 60 + second) * 1_000)
    }

    #[tokio::test]
    async fn refreshes_on_the_clock_and_keeps_the_last_success_after_a_failed_window() {
        let mut snapshots = Snapshots::default();
        assert_eq!(snapshots.until_next(at(12, 7, 0)), Duration::ZERO);
        snapshots
            .update(at(12, 7, 0), async { Ok(Rankings::default()) })
            .await
            .unwrap();
        assert_eq!(snapshots.until_next(at(12, 7, 0)), Duration::from_secs(180));
        snapshots
            .update(at(12, 9, 59), async { panic!("early refresh") })
            .await
            .unwrap();
        assert_eq!(snapshots.until_next(at(12, 10, 3)), Duration::ZERO);
        assert!(snapshots
            .update(at(12, 10, 3), async { Err(BAD_DATA) })
            .await
            .is_err());
        snapshots
            .update(at(12, 11, 0), async { panic!("retried a failed window") })
            .await
            .unwrap();
        assert_eq!(
            snapshots.latest.as_ref().unwrap().updated_at,
            at(12, 7, 0).try_to_rfc3339_string().unwrap()
        );
        assert_eq!(
            snapshots.until_next(at(12, 10, 3)),
            Duration::from_secs(597)
        );
        snapshots
            .update(at(12, 50, 0), async { Ok(Rankings::default()) })
            .await
            .unwrap();
        assert_eq!(snapshots.until_next(at(12, 59, 59)), Duration::from_secs(1));
        assert_eq!(snapshots.until_next(at(13, 0, 0)), Duration::ZERO);
    }
}
