use super::*;
use crate::catalog_policy::HonorCategory;
use crate::snapshots::{PeriodicSnapshot, SnapshotSource};
use kameo::message::{Context, Message};
use mongodb::bson::DateTime;
use serde::{Deserialize, Serialize};
use std::{cmp::Reverse, collections::HashMap};
use utoipa::ToSchema;

const LIMIT: usize = 100;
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

pub(super) struct ContributorSource(pub(super) Arc<store::Store>, pub(super) live::Feed);

impl SnapshotSource for ContributorSource {
    type Snapshot = Arc<Leaderboard>;
    const UNAVAILABLE: ApiError = BAD_DATA;
    const TIMING_OPERATION: &'static str = "snapshot_contributors";

    async fn load(&self, at: DateTime) -> Result<Self::Snapshot> {
        let result = self.compute(at).await;
        match &result {
            Ok(snapshot) => self.1.publish(at.timestamp_millis(), snapshot.as_ref()),
            Err(_) => self.1.failed(),
        }
        result
    }
}

impl ContributorSource {
    async fn compute(&self, at: DateTime) -> Result<Arc<Leaderboard>> {
        let updated_at = at.try_to_rfc3339_string().map_err(|_| BAD_DATA)?;
        let rows = tokio::time::timeout(Duration::from_secs(8), async {
            let stamp = honors_projection::stamp(&self.0, "0").await.ok().flatten();
            match self.0.honors_projection.read(&self.0, None, stamp).await {
                Some(rows) => Ok(rows),
                None => proofs::project_catalog(&self.0, true).await,
            }
        })
        .await
        .map_err(|_| BAD_DATA)??;
        Ok(Arc::new(Leaderboard {
            updated_at,
            rankings: rank(rows)?,
        }))
    }
}

pub(crate) struct HonorsChanged;

impl Message<HonorsChanged> for ContributorBoard {
    type Reply = ();

    async fn handle(&mut self, _: HonorsChanged, _: &mut Context<Self, ()>) {
        let at = DateTime::now();
        match self.source.load(at).await {
            Ok(snapshot) => self.replace(snapshot),
            Err(error) => tracing::warn!(event = "honors_snapshot_refresh_failed", code = error.1),
        }
    }
}

impl RecentHighlight {
    fn from_row(row: &proofs::CatalogRow, receipt: &proofs::ProjectionReceipt) -> Result<Self> {
        let title = |locale| {
            proofs::projected_title(&row.problem, locale)
                .or_else(|| {
                    (locale == "en")
                        .then(|| row.problem.get_str("title").ok())
                        .flatten()
                })
                .filter(|title| !title.trim().is_empty())
                .map(str::to_owned)
        };
        Ok(Self {
            problem_id: row.problem_id().to_owned(),
            title_en: title("en"),
            title_zh: title("zh"),
            verdict: receipt.record.verdict,
            category: proofs::projected_category(&row.problem),
            verified_at: proofs::verified_at(receipt.id),
            proof_sha: receipt.record.proof_sha.clone(),
            pull_request_number: receipt.pull_request_number().to_owned(),
            author: receipt.author().ok_or(BAD_DATA)?.clone(),
        })
    }

    fn representative(&self) -> RepresentativeSolution {
        RepresentativeSolution {
            problem_id: self.problem_id.clone(),
            verdict: self.verdict,
            title_en: self.title_en.clone(),
            title_zh: self.title_zh.clone(),
            verified_at: Some(self.verified_at.clone()),
        }
    }
}

#[derive(Default)]
struct AuthorRanking {
    totals: proofs::ProofHonorsTotals,
    login_receipt: Option<Arc<proofs::ProjectionReceipt>>,
    overall: Option<RepresentativeSolution>,
    formalization: Option<RepresentativeSolution>,
    open_resolution: Option<RepresentativeSolution>,
}

fn rank(mut rows: Vec<proofs::CatalogRow>) -> Result<Rankings> {
    rows.retain(|row| row.accepted.is_some());
    rows.sort_unstable_by(|a, b| {
        let order = |row: &proofs::CatalogRow| {
            Reverse(row.accepted.as_ref().map(|receipt| receipt.id.timestamp()))
        };
        order(a)
            .cmp(&order(b))
            .then_with(|| a.problem_id().cmp(b.problem_id()))
    });

    let mut authors: HashMap<u64, AuthorRanking> = HashMap::new();
    let mut recent = Vec::with_capacity(3);
    let mut total = proofs::ProofHonorsTotals::default();
    for row in rows {
        let receipt = row.accepted.as_ref().ok_or(BAD_DATA)?;
        let highlight = RecentHighlight::from_row(&row, receipt)?;
        let id = highlight.author.github_id.parse().map_err(|_| BAD_DATA)?;
        let author = authors.entry(id).or_default();
        author.totals.add(highlight.category, highlight.verdict);
        total.add(highlight.category, highlight.verdict);
        if author
            .login_receipt
            .as_ref()
            .is_none_or(|last| last.login_order() < receipt.login_order())
        {
            author.login_receipt = Some(receipt.clone());
        }
        author
            .overall
            .get_or_insert_with(|| highlight.representative());
        match highlight.category {
            HonorCategory::Formalization => {
                author
                    .formalization
                    .get_or_insert_with(|| highlight.representative());
            }
            HonorCategory::OpenResolution => {
                author
                    .open_resolution
                    .get_or_insert_with(|| highlight.representative());
            }
            HonorCategory::Uncategorized => {}
        }
        if recent.len() < 3 {
            recent.push(highlight);
        }
    }
    if !total.consistent() {
        return Err(BAD_DATA);
    }
    let mut rankings = Rankings {
        totals: Some(LeaderboardTotals {
            discoverers: authors.len() as u64,
            accepted_solutions: total.accepted_solutions,
            formalizations: total.formalizations,
            open_resolutions: total.open_resolutions,
            uncategorized: total.uncategorized,
        }),
        recent_highlights: Some(recent),
        ..Default::default()
    };
    for (id, author) in authors {
        let github_id = id.to_string();
        let login = author
            .login_receipt
            .as_deref()
            .and_then(proofs::ProjectionReceipt::author)
            .ok_or(BAD_DATA)?
            .login
            .clone();
        let formalizations = author.totals.formalizations as i64;
        let open_resolutions = author.totals.open_resolutions as i64;
        if let Some(representative) = author.formalization {
            rankings.formalizations.push(CategoryEntry {
                github_id: github_id.clone(),
                login: login.clone(),
                count: formalizations,
                representative: Some(representative),
            });
        }
        if let Some(representative) = author.open_resolution {
            rankings.open_resolutions.push(CategoryEntry {
                github_id: github_id.clone(),
                login: login.clone(),
                count: open_resolutions,
                representative: Some(representative),
            });
        }
        rankings.entries.push(LeaderboardEntry {
            github_id,
            login,
            accepted_solutions: author.totals.accepted_solutions as i64,
            formalizations,
            open_resolutions,
            representative: author.overall,
        });
    }
    fn key(count: i64, id: &str) -> (Reverse<i64>, usize, &str) {
        (Reverse(count), id.len(), id)
    }
    rankings.entries.sort_unstable_by(|a, b| {
        key(a.accepted_solutions, &a.github_id).cmp(&key(b.accepted_solutions, &b.github_id))
    });
    rankings.entries.truncate(LIMIT);
    for entries in [&mut rankings.formalizations, &mut rankings.open_resolutions] {
        entries
            .sort_unstable_by(|a, b| key(a.count, &a.github_id).cmp(&key(b.count, &b.github_id)));
        entries.truncate(LIMIT);
    }
    Ok(rankings)
}

/// Rank public proof contributors by first accepted solutions, refreshed in ten-minute UTC windows.
#[utoipa::path(get, path = "/api/v1/leaderboard", operation_id = "getContributorLeaderboard",
    responses((status = 200, description = "Independent top 100 contributors per category by positive count, plus the overall top 100. Ties are ordered by ascending numeric GitHub ID.", body = Leaderboard),
        (status = 503, description = "The first successful snapshot is not yet available")))]
pub(super) async fn read(State(app): State<App>) -> Result<impl IntoResponse> {
    let snapshot = app.leaderboard_feed.snapshot().ok_or(BAD_DATA)?;
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        snapshot,
    ))
}
