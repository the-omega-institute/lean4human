use super::*;
use crate::{
    auth::VerifiedBrowserSession,
    catalog_policy::{self as policy, HonorCategory, MilestoneKind, MilestoneVisibility},
    contributions::BINDING_CHANGED,
    papers::activity::PaperHonors,
    proofs::ProofHonorsTotals,
};
use futures_util::TryStreamExt;
use mongodb::bson::{doc, DateTime};
use serde::{Deserialize, Serialize};
use std::future::Future;
use utoipa::ToSchema;

const BAD_DATA: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "honors_data_unavailable");

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LatestEvidence {
    repository_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    problem_id: Option<String>,
    pull_request_number: String,
    proof_sha: String,
    verdict: proofs::ProofVerdict,
    #[schema(format = DateTime)]
    verified_at: String,
}

#[derive(Default, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProofHonors {
    linked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    github_id: Option<String>,
    verified_pull_requests: u64,
    #[serde(flatten)]
    totals: ProofHonorsTotals,
    #[serde(skip_serializing_if = "Option::is_none")]
    latest_evidence: Option<LatestEvidence>,
}

#[derive(Serialize, ToSchema)]
pub(crate) struct HonorMilestone {
    kind: MilestoneKind,
    visibility: MilestoneVisibility,
    #[schema(format = DateTime)]
    at: Option<String>,
}

impl HonorMilestone {
    pub(crate) fn new(kind: MilestoneKind, at: Option<DateTime>) -> Result<Self> {
        Ok(Self {
            kind,
            visibility: policy::milestone_visibility(kind),
            at: at
                .map(|value| value.try_to_rfc3339_string())
                .transpose()
                .map_err(|_| BAD_DATA)?,
        })
    }
}

#[derive(Serialize, ToSchema)]
pub(crate) struct AccountHonors {
    proofs: ProofHonors,
    papers: PaperHonors,
    milestones: Vec<HonorMilestone>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerifiedRows {
    count: u64,
    first_at: DateTime,
    latest: LatestEvidence,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcceptedRows {
    #[serde(flatten)]
    totals: ProofHonorsTotals,
    first_at: DateTime,
    first_open: Option<DateTime>,
    first_formalization: Option<DateTime>,
}

#[derive(Deserialize)]
struct ProofRows {
    verified: Vec<VerifiedRows>,
    accepted: Vec<AcceptedRows>,
}

pub(super) async fn proof_honors(
    app: &App,
    github_id: &str,
) -> Result<(ProofHonors, Vec<HonorMilestone>)> {
    use MilestoneKind::*;
    let records = app.store.durable_collection(store::PROOF_RECORDS);
    let mut accepted = proofs::accepted_author_receipts(
        doc! {"acceptedSolution": 1, "repository.url": 1, "tags": 1},
        [],
    )
    .to_vec();
    let earliest = |category: HonorCategory| {
        doc! {"$min": {"$cond": [
            {"$eq": ["$category", category.as_str()]}, "$verifiedAt", null,
        ]}}
    };
    let mut totals = ProofHonorsTotals::accumulators();
    totals.extend(doc! {
        "_id": null, "firstAt": {"$min": "$verifiedAt"},
        "firstOpen": earliest(HonorCategory::OpenResolution),
        "firstFormalization": earliest(HonorCategory::Formalization),
    });
    accepted.push(doc! {"$group": totals});
    let mut rows = records
        .aggregate([
            doc! {"$match": proofs::author_receipts(github_id)},
            doc! {"$facet": {
                "verified": [
                    {"$set": {"verifiedAt": {"$toDate": "$_id"}}},
                    {"$group": {"_id": {"repositoryId": "$repositoryId", "pullRequestNumber": "$pullRequestNumber"},
                        "firstAt": {"$min": "$verifiedAt"},
                        "latest": {"$top": {"sortBy": {"_id": -1}, "output": {
                            "id": "$_id", "repositoryId": "$repositoryId", "pullRequestNumber": "$pullRequestNumber",
                            "problemId": "$problemId", "proofSha": "$proofSha", "verdict": "$verdict",
                            "verifiedAt": proofs::verification_time("$verifiedAt"),
                        }}}
                    }},
                    {"$group": {"_id": null, "count": {"$sum": 1_i64}, "firstAt": {"$min": "$firstAt"},
                        "latest": {"$top": {"sortBy": {"latest.id": -1}, "output": "$latest"}}}},
                ],
                "accepted": accepted,
            }},
        ])
        .with_type::<ProofRows>()
        .collation(problems::catalog_collation())
        .max_time(Duration::from_secs(3))
        .await?
        .try_next()
        .await?
        .ok_or(BAD_DATA)?;

    let mut honors = ProofHonors {
        linked: true,
        github_id: Some(github_id.to_owned()),
        ..ProofHonors::default()
    };
    let mut milestones = Vec::new();
    if let Some(verified) = rows.verified.pop() {
        honors.verified_pull_requests = verified.count;
        honors.latest_evidence = Some(verified.latest);
        milestones.push(HonorMilestone::new(
            FirstVerifiedProof,
            Some(verified.first_at),
        )?);
    }
    if let Some(accepted) = rows.accepted.pop() {
        honors.totals = accepted.totals;
        milestones.push(HonorMilestone::new(
            FirstAcceptedSolution,
            Some(accepted.first_at),
        )?);
        for (kind, at) in [
            (FirstOpenResolution, accepted.first_open),
            (FirstFormalization, accepted.first_formalization),
        ] {
            if let Some(at) = at {
                milestones.push(HonorMilestone::new(kind, Some(at))?);
            }
        }
    }
    if !honors.totals.consistent() {
        return Err(BAD_DATA);
    }
    Ok((honors, milestones))
}

/// Publish both summaries only while the binding observed before either read still matches.
pub(super) async fn collect_honors<ProofRead>(
    app: &App,
    session: &VerifiedBrowserSession,
    read_proofs: impl FnOnce(String) -> ProofRead,
    read_papers: impl Future<Output = Result<(PaperHonors, Vec<HonorMilestone>)>>,
) -> Result<Json<AccountHonors>>
where
    ProofRead: Future<Output = Result<(ProofHonors, Vec<HonorMilestone>)>>,
{
    let binding_before = app.github.binding(session).await?;
    let initially_bound = binding_before.is_some();
    let access =
        policy::contribution_access(initially_bound, policy::BindingObservation::BeforeRead);
    let ((proofs, mut milestones), (papers, paper_milestones)) = tokio::try_join!(
        async {
            match (access, &binding_before) {
                (policy::ContributionAccess::Query, Some(binding)) => {
                    read_proofs(binding.github_id.clone()).await
                }
                (policy::ContributionAccess::Empty, None) => Ok(Default::default()),
                _ => Err(BINDING_CHANGED),
            }
        },
        read_papers,
    )?;
    milestones.extend(paper_milestones);
    let same_account = app.github.binding(session).await? == binding_before;
    if !matches!(
        policy::contribution_access(
            initially_bound,
            policy::BindingObservation::AfterRead { same_account }
        ),
        policy::ContributionAccess::Publish
    ) {
        return Err(BINDING_CHANGED);
    }
    Ok(Json(AccountHonors {
        proofs,
        papers,
        milestones,
    }))
}

async fn account_honors(app: &App, headers: &HeaderMap) -> Result<Json<AccountHonors>> {
    let (_, session) = auth::verified_browser_session(app, headers)?;
    collect_honors(
        app,
        &session,
        |id| async move { proof_honors(app, &id).await },
        papers::activity::honors(app, &session.issuer, &session.subject),
    )
    .await
}

#[utoipa::path(get, path = "/api/v1/account/honors", operation_id = "readMyAccountHonors",
    security(("BrowserSession" = [])),
    responses(
        (status = 200, description = "Private proof and paper honors for the current browser account", body = AccountHonors,
            headers(("Cache-Control" = String, description = "no-store"))),
        (status = 401, description = "Browser sign-in required"),
        (status = 409, description = "Account or GitHub binding changed"),
        (status = 503, description = "Honors data unavailable")
    ))]
pub(crate) async fn read(State(app): State<App>, headers: HeaderMap) -> impl IntoResponse {
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        account_honors(&app, &headers).await,
    )
}
