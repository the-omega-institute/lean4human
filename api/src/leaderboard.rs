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

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct RepresentativeSolution {
    problem_id: String,
    verdict: proofs::ProofVerdict,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct CategoryEntry {
    github_id: String,
    login: String,
    /// Number of first accepted solutions in this category.
    count: i64,
    /// The most recently verified first solution in this category (ties use ascending problem ID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    representative: Option<RepresentativeSolution>,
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

pub(super) type ContributorBoard = PeriodicSnapshot<ContributorSource>;

pub(super) struct ContributorSource(pub(super) Database, pub(super) live::Feed);

impl SnapshotSource for ContributorSource {
    type Snapshot = Leaderboard;
    const UNAVAILABLE: ApiError = BAD_DATA;
    const TIMING_OPERATION: &'static str = "snapshot_contributors";

    async fn load(&self, at: DateTime) -> Result<Leaderboard> {
        let result = self.compute(at).await;
        match &result {
            Ok(snapshot) => self.1.publish(at.timestamp_millis(), snapshot),
            Err(_) => self.1.failed(),
        }
        result
    }
}

impl ContributorSource {
    async fn compute(&self, at: DateTime) -> Result<Leaderboard> {
        let updated_at = at.try_to_rfc3339_string().map_err(|_| BAD_DATA)?;
        let rankings = tokio::time::timeout(Duration::from_secs(8), ranked_entries(&self.0))
            .await
            .map_err(|_| BAD_DATA)??;
        Ok(Leaderboard {
            updated_at,
            rankings,
        })
    }
}

// Each verified receipt already belongs to exactly one ready target. Prefer this
// category, then use the same verification timestamp as the public inscription.
// category_ranking only exposes the result for authors with a positive count.
fn representative(category: &str) -> Document {
    doc! {"$top": {
        "sortBy": {category: -1, "verifiedAt": -1, "problemId": 1},
        "output": {"problemId": "$problemId", "verdict": "$verdict"}
    }}
}

fn category_ranking(count: &str, representative: &str) -> Vec<Document> {
    vec![
        doc! {"$match": {count: {"$gt": 0}}},
        doc! {"$sort": {count: -1, "numericId": 1}},
        doc! {"$limit": LIMIT},
        doc! {"$project": {"_id": 0, "githubId": "$_id", "login": 1, "count": format!("${count}"), "representative": representative}},
    ]
}

async fn ranked_entries(database: &Database) -> Result<Rankings> {
    let mut published = problems::ready();
    published.insert("acceptedSolution.proofId", doc! {"$type": "objectId"});
    let form_keys = doc! {"$map": {
        "input": {"$filter": {
            "input": {"$cond": [{"$isArray": "$catalog.tags"}, "$catalog.tags", []]},
            "as": "tag", "cond": {"$eq": ["$$tag.category", "form"]}
        }},
        "as": "tag", "in": "$$tag.key"
    }};
    let mut stages = vec![doc! {"$match": published}];
    stages.extend(proofs::contributor_receipts());
    stages.extend([
        doc! {"$project": {
            "author": 1, "verdict": 1, "problemId": "$catalog.problemId",
            "verifiedAt": {"$toDate": "$_id"},
            "numericRun": {"$toDecimal": "$runId"},
            "runAttempt": 1,
            "formKeys": form_keys
        }},
        doc! {"$set": {
            "provedInSource": {"$in": [PROVED_IN_SOURCE, "$formKeys"]},
            "openInSource": {"$or": [
                {"$in": ["open-question", "$formKeys"]}, {"$in": ["conjecture", "$formKeys"]}
            ]}
        }},
        doc! {"$set": {
            "isFormalization": {"$and": ["$provedInSource", {"$not": ["$openInSource"]}]},
            "isOpenResolution": {"$and": ["$openInSource", {"$not": ["$provedInSource"]}]}
        }},
        doc! {"$group": {
            "_id": "$author.githubId",
            "acceptedSolutions": {"$sum": 1_i64},
            "formalizations": {"$sum": {"$cond": ["$isFormalization", 1_i64, 0_i64]}},
            "openResolutions": {"$sum": {"$cond": ["$isOpenResolution", 1_i64, 0_i64]}},
            "formalizationExample": representative("isFormalization"),
            "openResolutionExample": representative("isOpenResolution"),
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
            "formalizations": category_ranking("formalizations", "$formalizationExample"),
            "openResolutions": category_ranking("openResolutions", "$openResolutionExample")
        }},
    ]);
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
