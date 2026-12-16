use super::*;
use crate::catalog_policy::{self as policy, HonorClassification};
use axum::extract::{rejection::QueryRejection, Query};
use futures_util::TryStreamExt;
use mongodb::bson::{deserialize_from_document, doc, Document};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

const PAGE_SIZE: usize = 20;
const BAD_CURSOR: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_contribution_cursor");
const BAD_RECORD: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "contribution_data_unavailable",
);
pub(crate) const BINDING_CHANGED: ApiError =
    ApiError(StatusCode::CONFLICT, "github_binding_changed");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ContributionQuery {
    cursor: Option<String>,
    locale: Option<String>,
}

// verus-boundary 4077e6d90bcb278896a5f6ecb664c08bb84bd9dd6b8b46338ccc7040960c7e7d Decode two text fields from the HTTP cursor and apply cursor_id to each.
fn cursor_pair(cursor: &str) -> Result<(&str, &str)> {
    let pair = cursor.split_once(':').ok_or(BAD_CURSOR)?;
    if [pair.0, pair.1].into_iter().all(|id| {
        policy::cursor_id(
            id.bytes().all(|byte| byte.is_ascii_digit()),
            id.starts_with('0'),
            id.parse::<u64>().is_ok(),
        )
    }) {
        Ok(pair)
    } else {
        Err(BAD_CURSOR)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    repository_id: String,
    repository_url: String,
    problem_id: String,
    title_candidates: Vec<Option<String>>,
    first_accepted: bool,
    verdict: Option<proofs::ProofVerdict>,
    tags: Option<mongodb::bson::Bson>,
    pull_request_number: String,
    #[serde(default, deserialize_with = "proofs::optional_pr_time")]
    pull_request_created_at: Option<String>,
    proof_sha: String,
    run_id: String,
    run_attempt: i64,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Contribution {
    repository_id: String,
    problem_id: String,
    problem_title: String,
    first_accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    verdict: Option<proofs::ProofVerdict>,
    #[serde(flatten)]
    classification: HonorClassification,
    pull_request_number: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    pull_request_created_at: Option<String>,
    proof_sha: String,
    commit_url: String,
    pull_request_url: String,
    run_url: String,
}

impl TryFrom<Row> for Contribution {
    type Error = ApiError;

    // verus-boundary 1344a0b6ad7846b8c581eacb2ba5d45641d716ea4cd6ec124f8c9eb1b36e05cd Convert a MongoDB projection to response fields and validated GitHub URLs.
    fn try_from(row: Row) -> Result<Self> {
        let root = problems::repository_url(&row.repository_url).ok_or(BAD_RECORD)?;
        let problem_id = problems::public_problem_id(row.problem_id).map_err(|_| BAD_RECORD)?;
        Ok(Self {
            commit_url: problems::github_link(&root, ["commit", &row.proof_sha])?,
            pull_request_url: problems::github_link(&root, ["pull", &row.pull_request_number])?,
            run_url: problems::github_link(
                &root,
                [
                    "actions",
                    "runs",
                    &row.run_id,
                    "attempts",
                    &row.run_attempt.to_string(),
                ],
            )?,
            repository_id: row.repository_id,
            problem_title: problems::plain_label(&row.title_candidates, &problem_id),
            problem_id,
            first_accepted: row.first_accepted,
            verdict: row.verdict,
            classification: proofs::projected_category(&doc! {"tags": row.tags}),
            pull_request_number: row.pull_request_number,
            pull_request_created_at: row.pull_request_created_at,
            proof_sha: row.proof_sha,
        })
    }
}

#[derive(Default, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ContributionPage {
    /// The current binding, or null when no GitHub account is linked.
    github_id: Option<String>,
    contributions: Vec<Contribution>,
    next_cursor: Option<String>,
}

// verus-boundary d645a4811617519d7c328fdff2ba766a8922d365ddffd3ee83457b017928f043 Encode the ordered author keys and per-PR receipt and catalog joins as a MongoDB pipeline.
fn pipeline(github_id: &str, after: Option<(&str, &str)>, locale: &str) -> Vec<Document> {
    let mut filter = doc! { "author.githubId": github_id };
    if let Some((repository_id, pull_request_number)) = after {
        filter.insert("$or", [
            doc! { "repositoryId": { "$gt": repository_id } },
            doc! { "repositoryId": repository_id, "pullRequestNumber": { "$gt": pull_request_number } },
        ]);
    }
    // Only keys are needed to order PRs. Verify every receipt of each visited PR
    // before choosing its representative, even when a run predates the latest one.
    let representative = vec![
        doc! { "$match": proofs::author_receipts(github_id) },
        doc! { "$match": { "$expr": { "$and": [
            { "$eq": ["$repositoryId", "$$repo"] },
            { "$eq": ["$pullRequestNumber", "$$pr"] },
        ] } } },
        proofs::author_problem_lookup(doc! {
            "title": 1, "titleCandidates": problems::plain_candidates(locale, "title", "$title"), "repository.url": 1,
            "acceptedSolution": 1, "tags": 1,
        }),
        doc! { "$unwind": "$problem" },
        doc! { "$match": {"problem.title": {"$type": "string", "$ne": ""},
        "$expr": problems::valid_repository_url("$problem.repository.url")} },
        doc! { "$project": {
            "_id": 0,
            "repositoryId": 1, "pullRequestNumber": 1, "pullRequestCreatedAt": 1, "proofSha": 1, "runId": 1, "runAttempt": 1,
            "problemId": "$problem.problemId", "titleCandidates": "$problem.titleCandidates",
            "repositoryUrl": "$problem.repository.url",
            "numericRun": { "$toDecimal": "$runId" },
            "firstAccepted": proofs::accepted_solution("$problem.acceptedSolution.proofId", "$problem.acceptedSolution.mergeSha", "$problem.repository.url"),
            "verdict": 1, "tags": "$problem.tags",
        } },
        doc! { "$sort": { "firstAccepted": -1, "numericRun": -1, "runAttempt": -1, "proofSha": 1, "problemId": 1 } },
        doc! { "$limit": 1 },
    ];
    vec![
        doc! { "$match": filter },
        doc! { "$group": { "_id": { "repositoryId": "$repositoryId", "pullRequestNumber": "$pullRequestNumber" } } },
        doc! { "$sort": { "_id.repositoryId": 1, "_id.pullRequestNumber": 1 } },
        doc! { "$lookup": {
            "from": store::PROOF_RECORDS,
            "let": { "repo": "$_id.repositoryId", "pr": "$_id.pullRequestNumber" },
            "pipeline": representative,
            "as": "proof",
        } },
        // Unwind drops invalid or unpublished groups before counting the lookahead.
        doc! { "$unwind": "$proof" },
        doc! { "$limit": (PAGE_SIZE + 1) as i64 },
        doc! { "$replaceWith": "$proof" },
    ]
}

/// List verified proof contributions for the current browser account's GitHub binding.
#[utoipa::path(get, path = "/api/v1/account/contributions", security(("BrowserSession" = [])),
    params(("cursor" = Option<String>, Query, description = "The previous page's nextCursor"),
        ("locale" = Option<String>, Query, description = "Registered site language for problem titles. Defaults to English.")),
    responses((status = 200, description = "Verified proof contributions for the linked GitHub account", body = ContributionPage),
        (status = 400, description = "Invalid cursor or language"),
        (status = 401, description = "NyxID sign-in required"),
        (status = 409, description = "Account or binding changed"),
        (status = 503, description = "Contribution data unavailable")))]
// verus-boundary 7f44002fb7fbd61950afb669b4616a3629469ea59ec9c0fc76d0fd87e9e54729 Read the verified browser's GitHub binding around the MongoDB query and apply contribution_access.
pub(crate) async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    query: std::result::Result<Query<ContributionQuery>, QueryRejection>,
) -> Result<Json<ContributionPage>> {
    let (_, session) = auth::verified_browser_session(&app, &headers)?;
    let Query(query) = query.map_err(|_| BAD_CURSOR)?;
    let locale = LocaleQuery {
        locale: query.locale,
    }
    .resolve()?;
    let after = query.cursor.as_deref().map(cursor_pair).transpose()?;
    let linked = app.github.identity(&session).await?;
    if matches!(
        policy::contribution_access(linked.is_some(), policy::BindingObservation::BeforeRead),
        policy::ContributionAccess::Empty
    ) {
        return Ok(Json(ContributionPage::default()));
    }
    let binding = linked.ok_or(BINDING_CHANGED)?;
    let records = app.store.durable_collection(store::PROOF_RECORDS);
    let mut rows: Vec<Document> = records
        .aggregate(pipeline(&binding.github_id, after, locale))
        .collation(problems::catalog_collation())
        .max_time(Duration::from_secs(3))
        .await?
        .try_collect()
        .await?;
    let observed = app.github.identity(&session).await?;
    let same_account = observed
        .as_ref()
        .is_some_and(|current| current.github_id == binding.github_id);
    if !matches!(
        policy::contribution_access(true, policy::BindingObservation::AfterRead { same_account }),
        policy::ContributionAccess::Publish
    ) {
        return Err(BINDING_CHANGED);
    }
    let cursor_row = crate::pagination::retain_page(&mut rows, PAGE_SIZE);
    let contributions: Vec<Contribution> = rows
        .into_iter()
        .map(|row| {
            let row = deserialize_from_document::<Row>(row).map_err(|_| BAD_RECORD)?;
            Contribution::try_from(row)
        })
        .collect::<Result<_>>()?;
    let next_cursor = cursor_row.map(|index| {
        let last = &contributions[index];
        format!("{}:{}", last.repository_id, last.pull_request_number)
    });
    Ok(Json(ContributionPage {
        github_id: Some(binding.github_id),
        contributions,
        next_cursor,
    }))
}
