use super::*;
use crate::{catalog_policy::HonorCategory, proofs::ProofHonorsTotals};
use axum::extract::{
    rejection::{PathRejection, QueryRejection},
    Path, Query,
};
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, DateTime},
    options::ReadConcern,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

const BAD_QUERY: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_contributor_query");
const BAD_DATA: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "contributor_data_unavailable",
);
const NOT_FOUND: ApiError = ApiError(StatusCode::NOT_FOUND, "contributor_not_found");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContributorQuery {
    before: Option<String>,
    limit: Option<String>,
    locale: Option<String>,
}

fn parse_before(cursor: &str) -> Result<(DateTime, &str)> {
    let (at, problem_id) = cursor.split_once(':').ok_or(BAD_QUERY)?;
    let millis = at.parse::<i64>().map_err(|_| BAD_QUERY)?;
    if (at != "0" && !proofs::decimal(at))
        || millis > i64::from(u32::MAX) * 1000
        || !crate::problem_ids::valid(problem_id)
    {
        return Err(BAD_QUERY);
    }
    Ok((DateTime::from_millis(millis), problem_id))
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ContributorWork {
    problem_id: String,
    title: String,
    status: proofs::ProofVerdict,
    category: HonorCategory,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    published_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    literature: Option<problems::Literature>,
    inscription: proofs::ProofInscription,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublicContributorProfile {
    github_id: String,
    login: String,
    summary: ProofHonorsTotals,
    works: Vec<ContributorWork>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_before: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkRow {
    problem_id: String,
    title: String,
    repository_url: String,
    published_at: Option<String>,
    verified_at: DateTime,
    verdict: proofs::ProofVerdict,
    category: HonorCategory,
    #[serde(flatten)]
    literature: problems::LiteratureRow,
    proof: proofs::AcceptedProofRow,
}

impl WorkRow {
    fn public(self, locale: &str) -> Result<ContributorWork> {
        let repository = problems::repository_url(&self.repository_url).ok_or(BAD_DATA)?;
        let literature = self.literature.public(locale);
        let has_literature = !literature.roles.is_empty()
            || literature.origin.is_some()
            || literature.contribution.is_some();
        Ok(ContributorWork {
            problem_id: problems::public_problem_id(self.problem_id)?,
            title: self.title,
            status: self.verdict,
            category: self.category,
            published_at: self.published_at,
            literature: has_literature.then_some(literature),
            inscription: self.proof.into_inscription(&repository),
        })
    }
}

#[derive(Deserialize)]
struct SummaryRow {
    login: String,
    #[serde(flatten)]
    totals: ProofHonorsTotals,
}

#[derive(Deserialize)]
struct ProfileRow {
    summary: Vec<SummaryRow>,
    works: Vec<WorkRow>,
}

#[utoipa::path(get, path = "/api/v1/contributors/{githubId}", operation_id = "getPublicContributorProfile",
    params(
        ("githubId" = String, Path, description = "Canonical positive decimal GitHub user ID"),
        ("before" = Option<String>, Query, description = "Exclusive cursor from nextBefore"),
        ("limit" = Option<u8>, Query, description = "Page size from 1 to 50. Defaults to 20."),
        ("locale" = Option<String>, Query, description = "Registered site language for problem titles and literature. Defaults to English.")
    ),
    responses(
        (status = 200, description = "Current first accepted solutions attributed to the GitHub user", body = PublicContributorProfile),
        (status = 400, description = "Invalid contributor ID or query"),
        (status = 404, description = "No current first accepted solutions"),
        (status = 503, description = "Contributor data unavailable")
    ))]
pub(crate) async fn read(
    State(app): State<App>,
    path: std::result::Result<Path<String>, PathRejection>,
    query: std::result::Result<Query<ContributorQuery>, QueryRejection>,
) -> Result<Json<PublicContributorProfile>> {
    let Path(github_id) = path.map_err(|_| invalid("invalid_contributor_id"))?;
    if !proofs::decimal(&github_id) {
        return Err(invalid("invalid_contributor_id"));
    }
    let Query(query) = query.map_err(|_| BAD_QUERY)?;
    let locale = LocaleQuery {
        locale: query.locale,
    }
    .resolve()
    .map_err(|_| BAD_QUERY)?;
    let limit = match query.limit.as_deref() {
        None => 20,
        Some(value) if proofs::decimal(value) => value.parse::<usize>().map_err(|_| BAD_QUERY)?,
        _ => return Err(BAD_QUERY),
    };
    if !(1..=50).contains(&limit) {
        return Err(BAD_QUERY);
    }
    let before = query.before.as_deref().map(parse_before).transpose()?;
    let mut works = Vec::new();
    if let Some((at, problem_id)) = before {
        works.push(doc! {"$match": {"$or": [
            {"verifiedAt": {"$lt": at}},
            {"verifiedAt": at, "problem.problemId": {"$gt": problem_id}},
        ]}});
    }
    works.extend([
        doc! {"$sort": {"verifiedAt": -1, "problem.problemId": 1}},
        doc! {"$limit": (limit + 1) as i64},
        doc! {"$project": {
            "_id": 0, "problemId": "$problem.problemId", "title": "$problem.title",
            "repositoryUrl": "$problem.repository.url", "publishedAt": "$problem.publishedAt",
            "references": "$problem.references", "verifiedContribution": "$problem.verifiedContribution",
            "verifiedAt": 1, "category": 1, "verdict": 1,
            "proof": {"_id": "$_id", "verdict": "$verdict", "proofSha": "$proofSha",
                "author": {"githubId": "$author.githubId", "login": "$author.login"},
                "pullRequestNumber": "$pullRequestNumber", "pullRequestCreatedAt": "$pullRequestCreatedAt",
                "runId": "$runId", "runAttempt": "$runAttempt", "trureturingRevision": "$trureturingRevision"},
        }},
    ]);
    let mut stages = vec![doc! {"$match": proofs::author_receipts(&github_id)}];
    stages.extend(proofs::accepted_author_receipts(
        doc! {
            "title": {"$ifNull":[problems::translated(locale, "title", "$title"), "$problemId"]},
            "repository.url": 1, "acceptedSolution": 1, "tags": 1,
            "publishedAt": problems::publication_time(), "references": 1,
            "verifiedContribution": {"$arrayElemAt": ["$contributionReceipt", 0]},
        },
        [proofs::with_contribution_receipt()],
    ));
    let mut totals = ProofHonorsTotals::accumulators();
    totals.extend(doc! {"_id": null, "login": {"$top": {
        "sortBy": {"numericRun": -1, "runAttempt": -1, "author.login": 1},
        "output": "$author.login",
    }}});
    stages.extend([
        doc! {"$set": {"numericRun": {"$toDecimal": "$runId"}}},
        doc! {"$facet": {"summary": [{"$group": totals}], "works": works}},
    ]);

    let records = app.store.durable_collection(store::PROOF_RECORDS);
    let mut row = records
        .aggregate(stages)
        .with_type::<ProfileRow>()
        .collation(problems::catalog_collation())
        .read_concern(ReadConcern::majority())
        .max_time(Duration::from_secs(3))
        .await?
        .try_next()
        .await?
        .ok_or(BAD_DATA)?;
    let summary = row.summary.pop().ok_or(NOT_FOUND)?;
    if !summary.totals.consistent() {
        return Err(BAD_DATA);
    }
    let next_before = crate::pagination::retain_page(&mut row.works, limit).map(|index| {
        let last = &row.works[index];
        format!(
            "{}:{}",
            last.verified_at.timestamp_millis(),
            last.problem_id
        )
    });
    Ok(Json(PublicContributorProfile {
        github_id,
        login: summary.login,
        summary: summary.totals,
        works: row
            .works
            .into_iter()
            .map(|work| work.public(locale))
            .collect::<Result<_>>()?,
        next_before,
    }))
}
