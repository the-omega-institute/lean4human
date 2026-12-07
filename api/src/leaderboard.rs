use super::*;
use crate::snapshots::{GetSnapshot, PeriodicSnapshot, SnapshotSource};
use crate::tags::PROVED_IN_SOURCE;
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, DateTime, Document},
    Database,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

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

#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Leaderboard {
    /// UTC time at which this successful read began.
    #[schema(format = DateTime)]
    updated_at: String,
    entries: Vec<LeaderboardEntry>,
}

pub(super) type ContributorBoard = PeriodicSnapshot<ContributorSource>;

pub(super) struct ContributorSource(pub(super) Database);

impl SnapshotSource for ContributorSource {
    type Snapshot = Leaderboard;
    const UNAVAILABLE: ApiError = BAD_DATA;

    async fn load(&self, at: DateTime) -> Result<Leaderboard> {
        let updated_at = at.try_to_rfc3339_string().map_err(|_| BAD_DATA)?;
        let entries = tokio::time::timeout(Duration::from_secs(8), ranked_entries(&self.0))
            .await
            .map_err(|_| BAD_DATA)??;
        Ok(Leaderboard {
            updated_at,
            entries,
        })
    }
}

async fn ranked_entries(database: &Database) -> Result<Vec<LeaderboardEntry>> {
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
        doc! {"$sort": {"acceptedSolutions": -1, "numericId": 1}},
        doc! {"$limit": LIMIT},
        doc! {"$project": {
            "_id": 0, "githubId": "$_id", "login": 1, "acceptedSolutions": 1,
            "formalizations": 1, "openResolutions": 1
        }},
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
        .ask(GetSnapshot)
        .await
        .map(Json)
        .map_err(|_| BAD_DATA)
}
