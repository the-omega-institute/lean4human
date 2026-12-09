use super::*;
use crate::{
    auth::VerifiedBrowserSession,
    catalog_policy::{self as policy, HonorCategory, MilestoneKind, MilestoneVisibility},
    contributions::BINDING_CHANGED,
    papers::activity::PaperHonors,
    proofs::ProofHonorsTotals,
};
use mongodb::bson::DateTime;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, future::Future};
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
    // verus-boundary 905a4e91cb1a4136db785ba22213ab3f3568f802960189a52057995ce9d61a7d Encode the BSON timestamp in RFC 3339 and attach the visibility returned by milestone_visibility.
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

// verus-boundary 478fa26b79238f939de51f4e8b4f28e61ec92f373f86a0ff88211e0da5599f26 Read the contributor actor index and project receipts, dated milestones and totals into the account response.
pub(super) async fn proof_honors(
    app: &App,
    github_id: &str,
) -> Result<(ProofHonors, Vec<HonorMilestone>)> {
    use MilestoneKind::*;
    let index = app
        .contributor_profiles
        .ask(crate::contributors::ReadAuthor(github_id.to_owned()))
        .await
        .map_err(|_| BAD_DATA)?;
    let pull_requests: HashSet<_> = index
        .receipts
        .iter()
        .map(|receipt| (&receipt.repository_id, receipt.pull_request_number()))
        .collect();
    let latest_evidence = index
        .receipts
        .iter()
        .max_by_key(|receipt| receipt.id)
        .map(|receipt| LatestEvidence {
            repository_id: receipt.repository_id.clone(),
            problem_id: receipt.problem_id.clone(),
            pull_request_number: receipt.pull_request_number().to_owned(),
            proof_sha: receipt.record.proof_sha.clone(),
            verdict: receipt.record.verdict,
            verified_at: proofs::verified_at(receipt.id),
        });
    let first_in = |category| {
        index
            .works
            .iter()
            .rev()
            .find(|work| Some(work.classification.category) == category)
            .map(|work| work.receipt.id.timestamp())
    };
    let mut milestones = Vec::new();
    for (kind, at) in [
        (
            FirstVerifiedProof,
            index.receipts.iter().map(|row| row.id.timestamp()).min(),
        ),
        (
            FirstAcceptedSolution,
            index.works.last().map(|row| row.receipt.id.timestamp()),
        ),
        (
            FirstOpenResolution,
            first_in(Some(HonorCategory::OpenResolution)),
        ),
        (
            FirstFormalization,
            first_in(Some(HonorCategory::Formalization)),
        ),
    ] {
        if let Some(at) = at {
            milestones.push(HonorMilestone::new(kind, Some(at))?);
        }
    }
    Ok((
        ProofHonors {
            linked: true,
            github_id: Some(github_id.to_owned()),
            verified_pull_requests: pull_requests.len() as u64,
            totals: index.summary.clone(),
            latest_evidence,
        },
        milestones,
    ))
}

/// Publish both summaries only while the binding observed before either read still matches.
// verus-boundary 6234688731925da7eaba51cae6effbde7d524c09eb6cff04cf72f8bee8153701 Read both projections and recheck the current GitHub binding with contribution_access before returning JSON.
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

// verus-boundary 2ae86baaec22633d3f14e92f2aa59a30c886c1ead44ab72e1ee5da91e172bfe5 Authenticate the HTTP request and dispatch the account's proof and paper reads.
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
// verus-boundary e8874e740d386f608a23bb3b3604f1ed1cbfa0abe6959b30e0b5a17d77bf4e41 Attach the HTTP no-store response header to the account honors reply.
pub(crate) async fn read(State(app): State<App>, headers: HeaderMap) -> impl IntoResponse {
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        account_honors(&app, &headers).await,
    )
}
