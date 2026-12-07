use super::*;
use futures_util::TryStreamExt;
use mongodb::bson::{doc, DateTime, Document};
use serde::{Deserialize, Serialize};
use std::future::Future;
use tokio::sync::Mutex;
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

#[derive(Default)]
pub(super) struct LeaderboardCache {
    current: Mutex<Option<(i64, Leaderboard)>>,
}

impl LeaderboardCache {
    async fn snapshot(
        &self,
        clock: impl FnOnce() -> DateTime,
        read: impl Future<Output = Result<Vec<LeaderboardEntry>>>,
    ) -> Result<Leaderboard> {
        // Readers queued behind a refresh must check their own window after taking the lock.
        let mut cached = self.current.lock().await;
        let now = clock();
        let window = now.timestamp_millis().div_euclid(WINDOW_MS);
        if let Some((_, board)) = cached.as_ref().filter(|(saved, _)| *saved == window) {
            return Ok(board.clone());
        }
        let board = Leaderboard {
            updated_at: now.try_to_rfc3339_string().map_err(|_| BAD_DATA)?,
            entries: read.await?,
        };
        *cached = Some((window, board.clone()));
        Ok(board)
    }
}

async fn ranked_entries(app: &Application) -> Result<Vec<LeaderboardEntry>> {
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
    let entries = app
        .store
        .db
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
        (status = 503, description = "The current snapshot could not be built")))]
pub(super) async fn read(State(app): State<App>) -> Result<Json<Leaderboard>> {
    app.leaderboard
        .snapshot(DateTime::now, ranked_entries(&app))
        .await
        .map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_reads_share_the_window_and_failed_refresh_can_recover() {
        let cache = LeaderboardCache::default();
        let calls = std::cell::Cell::new(0);
        let load = || async {
            calls.set(calls.get() + 1);
            tokio::task::yield_now().await;
            Ok(vec![])
        };
        let old = || DateTime::from_millis(5_000);
        let next = || DateTime::from_millis(600_000);

        let (first, simultaneous) =
            tokio::join!(cache.snapshot(old, load()), cache.snapshot(old, load()));
        let first = first.unwrap();
        assert_eq!(first.updated_at, simultaneous.unwrap().updated_at);
        let end_of_window = cache
            .snapshot(|| DateTime::from_millis(599_999), load())
            .await
            .unwrap();
        assert_eq!(first.updated_at, end_of_window.updated_at);
        assert_eq!(calls.get(), 1);

        assert!(cache.snapshot(next, async { Err(BAD_DATA) }).await.is_err());
        let fresh = cache.snapshot(next, load()).await.unwrap();
        assert_eq!(fresh.updated_at, next().try_to_rfc3339_string().unwrap());
        assert!(fresh.entries.is_empty());
        assert_eq!(calls.get(), 2);
    }
}
