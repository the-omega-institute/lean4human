use super::*;
use crate::catalog_policy::HonorCategory;
use crate::snapshots::{GetSnapshot, PeriodicSnapshot, SnapshotSource};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    representative: Option<RepresentativeSolution>,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct RepresentativeSolution {
    problem_id: String,
    verdict: proofs::ProofVerdict,
    #[serde(
        default,
        deserialize_with = "nonblank_title",
        skip_serializing_if = "Option::is_none"
    )]
    title_en: Option<String>,
    #[serde(
        default,
        deserialize_with = "nonblank_title",
        skip_serializing_if = "Option::is_none"
    )]
    title_zh: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    verified_at: Option<String>,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct RecentHighlight {
    problem_id: String,
    #[serde(
        default,
        deserialize_with = "nonblank_title",
        skip_serializing_if = "Option::is_none"
    )]
    title_en: Option<String>,
    #[serde(
        default,
        deserialize_with = "nonblank_title",
        skip_serializing_if = "Option::is_none"
    )]
    title_zh: Option<String>,
    verdict: proofs::ProofVerdict,
    category: HonorCategory,
    #[schema(format = DateTime)]
    verified_at: String,
    proof_sha: String,
    pull_request_number: String,
    author: proofs::ProofAuthor,
}

fn nonblank_title<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(input)?.filter(|title| !title.trim().is_empty()))
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct LeaderboardTotals {
    discoverers: u64,
    accepted_solutions: u64,
    formalizations: u64,
    open_resolutions: u64,
    uncategorized: u64,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recent_highlights: Option<Vec<RecentHighlight>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    totals: Option<LeaderboardTotals>,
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

fn example() -> Document {
    doc! {
        "problemId": "$problemId", "verdict": "$verdict",
        "titleEn": "$titleEn", "titleZh": "$titleZh",
        "verifiedAt": proofs::verification_time("$verifiedAt"),
    }
}

fn representative(category: Option<&str>) -> Document {
    let mut sort = Document::new();
    if let Some(category) = category {
        sort.insert(category, -1);
    }
    sort.extend(doc! {"verifiedAt": -1, "problemId": 1});
    doc! {"$top": {"sortBy": sort, "output": example()}}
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
    let mut stages = vec![doc! {"$match": published}];
    stages.extend(proofs::contributor_receipts());
    let mut highlight = example();
    // Retain the BSON date for the global sort and format it after the limit.
    highlight.extend(
        doc! {"verifiedAt": "$verifiedAt", "category": "$category", "proofSha": "$proofSha",
        "pullRequestNumber": "$pullRequestNumber",
        "author": {"githubId": "$author.githubId", "login": "$author.login"}},
    );
    let mut group = proofs::ProofHonorsTotals::accumulators();
    group.extend(doc! {
        "_id": "$author.githubId",
        "overallExample": representative(None),
        "formalizationExample": representative(Some("isFormalization")),
        "openResolutionExample": representative(Some("isOpenResolution")),
        "recent": {"$topN": {"n": 3, "sortBy": {"verifiedAt": -1, "problemId": 1}, "output": highlight}},
        "login": {"$top": {
            "sortBy": {"numericRun": -1, "runAttempt": -1, "author.login": 1},
            "output": "$author.login"
        }},
    });
    let mut totals = doc! {"_id": null, "discoverers": {"$sum": 1_i64}};
    for field in proofs::ProofHonorsTotals::FIELDS {
        totals.insert(field, doc! {"$sum": format!("${field}")});
    }
    stages.extend([
        doc! {"$project": {
            "author": 1, "verdict": 1, "problemId": "$catalog.problemId",
            "verifiedAt": {"$toDate": "$_id"},
            "titleEn": {"$ifNull": ["$catalog.translations.en.title", "$catalog.title"]},
            "titleZh": "$catalog.translations.zh.title",
            "numericRun": {"$toDecimal": "$runId"}, "runAttempt": 1,
            "proofSha": 1, "pullRequestNumber": 1,
            "category": proofs::honor_category("$catalog.tags"),
        }},
        doc! {"$set": {
            "isFormalization": {"$eq": ["$category", HonorCategory::Formalization.as_str()]},
            "isOpenResolution": {"$eq": ["$category", HonorCategory::OpenResolution.as_str()]},
        }},
        doc! {"$group": group},
        doc! {"$set": {"numericId": {"$toDecimal": "$_id"}}},
        doc! {"$facet": {
            "entries": [
                {"$sort": {"acceptedSolutions": -1, "numericId": 1}},
                {"$limit": LIMIT},
                {"$project": {
                    "_id": 0, "githubId": "$_id", "login": 1, "acceptedSolutions": 1,
                    "formalizations": 1, "openResolutions": 1, "representative": "$overallExample"
                }}
            ],
            "formalizations": category_ranking("formalizations", "$formalizationExample"),
            "openResolutions": category_ranking("openResolutions", "$openResolutionExample"),
            "recentHighlights": [
                {"$unwind": "$recent"}, {"$replaceWith": "$recent"},
                {"$sort": {"verifiedAt": -1, "problemId": 1}}, {"$limit": 3},
                {"$set": {"verifiedAt": proofs::verification_time("$verifiedAt")}},
            ],
            "totalsRows": [{"$group": totals}],

        }},
    ]);
    #[derive(Deserialize)]
    struct TotalsRow {
        discoverers: u64,
        #[serde(flatten)]
        proof: proofs::ProofHonorsTotals,
    }

    #[derive(Deserialize)]
    struct ResultRow {
        #[serde(flatten)]
        rankings: Rankings,
        #[serde(rename = "totalsRows")]
        totals_rows: Vec<TotalsRow>,
    }

    let mut row = database
        .collection::<Document>("proofProblems")
        .aggregate(stages)
        .with_type::<ResultRow>()
        .collation(problems::catalog_collation())
        .max_time(Duration::from_secs(3))
        .await?
        .try_next()
        .await?
        .ok_or(BAD_DATA)?;
    let (discoverers, proof) = row
        .totals_rows
        .pop()
        .map(|row| (row.discoverers, row.proof))
        .unwrap_or_default();
    if !proof.consistent() {
        return Err(BAD_DATA);
    }
    row.rankings.totals = Some(LeaderboardTotals {
        discoverers,
        accepted_solutions: proof.accepted_solutions,
        formalizations: proof.formalizations,
        open_resolutions: proof.open_resolutions,
        uncategorized: proof.uncategorized,
    });
    Ok(row.rankings)
}

/// Rank public proof contributors by first accepted solutions, refreshed in ten-minute UTC windows.
#[utoipa::path(get, path = "/api/v1/leaderboard", operation_id = "getContributorLeaderboard",
    responses((status = 200, description = "Independent top 100 contributors per category by positive count, plus the overall top 100. Ties are ordered by ascending numeric GitHub ID.", body = Leaderboard),
        (status = 503, description = "The first successful snapshot is not yet available")))]
pub(super) async fn read(
    State(board): State<ActorRef<ContributorBoard>>,
) -> Result<Json<Leaderboard>> {
    board.ask(GetSnapshot).await.map(Json).map_err(|_| BAD_DATA)
}
