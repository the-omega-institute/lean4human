use super::*;
use crate::{catalog_policy::HonorClassification, proofs::ProofHonorsTotals};
use axum::extract::{
    rejection::{PathRejection, QueryRejection},
    Path, Query,
};
use kameo::{
    message::{Context, Message},
    Actor,
};
use mongodb::bson::{doc, Bson, DateTime, Document, Timestamp};
use serde::{Deserialize, Serialize};
use std::{cmp::Reverse, collections::HashMap};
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

// verus-boundary 4ccadf4e722c23228739ccb323e36db4ceb502685d864fba8e49d83f70fcd086 Parse a URL cursor, validate its components with contributor_cursor and create a BSON date.
fn parse_before(cursor: &str) -> Result<(DateTime, &str)> {
    let (at, problem_id) = cursor.split_once(':').ok_or(BAD_QUERY)?;
    let millis = at.parse::<i64>().map_err(|_| BAD_QUERY)?;
    if !crate::catalog_policy::portal::contributor_cursor(
        millis,
        at == "0",
        proofs::decimal(at),
        crate::problem_ids::valid(problem_id),
    ) {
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
    #[serde(flatten)]
    classification: HonorClassification,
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

pub(crate) struct IndexedWork {
    pub(crate) problem_id: String,
    pub(crate) receipt: Arc<proofs::ProjectionReceipt>,
    pub(crate) classification: HonorClassification,
    decision: proofs::ProofVerdict,
    repository: url::Url,
}

impl IndexedWork {
    // verus-boundary 5f29b65285afda32902014d64a2f97e5886bb5a8e8844e0f50c3ba04fa54d09b Project an ObjectId timestamp and the public problem ID to the index ordering tuple.
    fn cursor(&self) -> (Reverse<DateTime>, &str) {
        (Reverse(self.receipt.id.timestamp()), &self.problem_id)
    }
}

pub(crate) struct ContributorIndex {
    login: Option<String>,
    pub(crate) summary: ProofHonorsTotals,
    pub(crate) works: Vec<IndexedWork>,
    pub(crate) receipts: Vec<Arc<proofs::ProjectionReceipt>>,
}

impl ContributorIndex {
    // verus-boundary 7fd33354053bc7693c225316114d2a48243b6aa975596cf59ca3f97b86803ee2 Reads the author's receipt projection and builds ordered works and verified honors totals, returning the profile data error on overflow.
    async fn load(store: &store::Store, github_id: &str, stamp: Option<Timestamp>) -> Result<Self> {
        let (receipts, rows) = proofs::author_catalog(store, github_id, stamp).await?;
        let mut works = Vec::new();
        let mut summary = ProofHonorsTotals::default();
        for row in rows {
            let (Some(decision), Some(receipt), Some(repository)) =
                (row.decision, row.accepted.as_ref(), row.repository())
            else {
                continue;
            };
            let classification = proofs::projected_category(&row.problem);
            summary = summary
                .with_receipt(classification, receipt.record.verdict)
                .ok_or(BAD_DATA)?;
            works.push(IndexedWork {
                problem_id: row.problem_id().to_owned(),
                receipt: receipt.clone(),
                classification,
                decision,
                repository,
            });
        }
        if !summary.consistent() {
            return Err(BAD_DATA);
        }
        works.sort_unstable_by(|a, b| a.cursor().cmp(&b.cursor()));
        let login = works
            .iter()
            .max_by(|a, b| a.receipt.login_order().cmp(&b.receipt.login_order()))
            .and_then(|work| work.receipt.author())
            .map(|author| author.login.clone());
        Ok(Self {
            login,
            summary,
            works,
            receipts,
        })
    }
}

pub(crate) struct ReadAuthor(pub(crate) String);
pub(crate) struct InvalidateProfiles;

#[derive(Actor)]
pub(crate) struct ContributorProfiles {
    store: Arc<store::Store>,
    stamp: Option<Timestamp>,
    profiles: HashMap<String, Arc<ContributorIndex>>,
}

impl ContributorProfiles {
    // verus-boundary 9f78d6ea4bcc9d653441d3f38ebe9da7230eed025a4336b48c63bdddd36c56c1 Initialize the actor's MongoDB handle and its empty profile cache.
    pub(crate) fn new(store: Arc<store::Store>) -> Self {
        Self {
            store,
            stamp: None,
            profiles: HashMap::new(),
        }
    }

    // verus-boundary 07afed4bd64f2c0018fef12c2f4b757c9ecf8a97b9863c8f3b13a3d3740452c1 Observe the MongoDB stamp, apply profile_cache_hit and refresh the actor's cached index.
    async fn read(&mut self, github_id: String) -> Result<Arc<ContributorIndex>> {
        let stamp = honors_projection::stamp(&self.store, &github_id).await?;
        if crate::catalog_policy::portal::profile_cache_hit(stamp.is_some(), stamp == self.stamp) {
            if let Some(index) = self.profiles.get(&github_id) {
                return Ok(index.clone());
            }
        } else {
            // Standalone MongoDB has no replica operation time. Read its
            // projections directly so external writes still take effect.
            self.profiles.clear();
            self.stamp = stamp;
        }
        let index = Arc::new(ContributorIndex::load(&self.store, &github_id, stamp).await?);
        if stamp.is_some() {
            if self.profiles.len() == 1024 {
                self.profiles.clear();
            }
            self.profiles.insert(github_id, index.clone());
        }
        Ok(index)
    }
}

impl Message<ReadAuthor> for ContributorProfiles {
    type Reply = Result<Arc<ContributorIndex>>;

    // verus-boundary 6ccfd2eb540188ab593719118b3a33c0b7e0256b5aa8d0221f3cc76b26410c8a Forward a Kameo author query to the profile reader and return its reply.
    async fn handle(
        &mut self,
        author: ReadAuthor,
        _: &mut Context<Self, Self::Reply>,
    ) -> Self::Reply {
        tokio::time::timeout(Duration::from_secs(8), self.read(author.0))
            .await
            .map_err(|_| BAD_DATA)?
    }
}

impl Message<InvalidateProfiles> for ContributorProfiles {
    type Reply = ();

    // verus-boundary 1805da43eada2a4141bf5e7dc407d5b902d131be9961a045c54a9b09f061adc1 Drop cached profile handles when the projection actor sends an invalidation.
    async fn handle(&mut self, _: InvalidateProfiles, _: &mut Context<Self, ()>) {
        self.profiles.clear();
    }
}

// verus-boundary 08bcd4c46d8991b7744cc56751bda040395d675d9aeed4a83225ee1dc514f01a Extract the contribution SHA and kind from a stored BSON literature reference.
fn contribution_reference(problem: &Document) -> Option<(&str, &str)> {
    let reference = problem
        .get_array("references")
        .ok()?
        .iter()
        .filter_map(Bson::as_document)
        .find(|reference| {
            reference.get_str("role").is_ok() && reference.get_document("contribution").is_ok()
        })?
        .get_document("contribution")
        .ok()?;
    Some((
        reference.get_str("proofSha").ok()?,
        reference.get_str("kind").ok()?,
    ))
}

// verus-boundary 304a7ae8e10e2326536559c7e17994d1ceb9199e45d638235e20781ae2078776 Join MongoDB records and use credited_contribution and public_literature to project the public page.
async fn page_works(
    store: &store::Store,
    locale: &str,
    works: &[IndexedWork],
) -> Result<Vec<ContributorWork>> {
    if works.is_empty() {
        return Ok(Vec::new());
    }
    let mut filter = problems::ready();
    filter.insert(
        "problemId",
        doc! {"$in": works.iter().map(|work| &work.problem_id).collect::<Vec<_>>(), "$type": "string"},
    );
    let mut projection = proofs::problem_projection(false);
    projection.extend(doc! {
        "title": 1, "translations.en.title": 1, "translations.zh.title": 1,
        "publishedAt": 1, "references": 1,
    });
    let rows = proofs::flat_find(&store.problems_with_decisions(), filter, projection).await?;
    let problems: HashMap<_, _> = rows
        .iter()
        .filter_map(|row| Some((row.get_str("problemId").ok()?, row)))
        .collect();

    // Literature annotations identify a closing receipt by proof SHA, which
    // may differ from the first accepted receipt.
    let mut additional = Vec::new();
    let mut claims = HashMap::new();
    for work in works {
        let problem = problems.get(work.problem_id.as_str()).ok_or(BAD_DATA)?;
        let Some((sha, kind)) = contribution_reference(problem) else {
            continue;
        };
        if !matches!(kind, "open-resolution" | "special-case")
            && !(work.decision == proofs::ProofVerdict::Proved
                && matches!(kind, "formalized-proof" | "independent-proof"))
        {
            continue;
        }
        claims.insert(work.problem_id.as_str(), sha);
        if work.receipt.record.proof_sha != sha || work.receipt.record.verdict != work.decision {
            additional.push(doc! {"repositoryId": &work.receipt.repository_id, "proofSha": sha});
        }
    }
    let other_receipts = if additional.is_empty() {
        Vec::new()
    } else {
        proofs::flat_find(
            &store.durable_collection(store::PROOF_RECORDS),
            doc! {"$or": additional},
            proofs::receipt_projection(),
        )
        .await?
        .iter()
        .filter_map(proofs::ProjectionReceipt::read)
        .collect()
    };

    works
        .iter()
        .map(|work| {
            let problem = problems[work.problem_id.as_str()];
            let verified = claims.get(work.problem_id.as_str()).copied().filter(|sha| {
                let matches = |receipt: &proofs::ProjectionReceipt| {
                    crate::catalog_policy::portal::credited_contribution(
                        receipt.record.proof_sha == *sha,
                        receipt.record.verdict == work.decision,
                        proofs::receipt_matches(problem, receipt),
                    )
                };
                matches(&work.receipt) || other_receipts.iter().any(matches)
            });
            let title = display_locales(locale)
                .filter_map(|code| proofs::projected_title(problem, code))
                .find(|title| !title.is_empty())
                .or_else(|| problem.get_str("title").ok())
                .unwrap_or(&work.problem_id)
                .to_owned();
            let literature = problems::projected_literature(problem, locale, verified)?;
            let has_literature = crate::catalog_policy::portal::public_literature(
                !literature.roles.is_empty(),
                literature.origin.is_some(),
                literature.contribution.is_some(),
            );
            Ok(ContributorWork {
                problem_id: work.problem_id.clone(),
                title,
                status: work.receipt.record.verdict,
                classification: work.classification,
                published_at: problem.get_datetime("publishedAt").ok().and_then(|date| {
                    time::OffsetDateTime::from_unix_timestamp_nanos(
                        i128::from(date.timestamp_millis()) * 1_000_000,
                    )
                    .ok()
                    .map(|at| {
                        format!(
                            "{}T{:02}:{:02}:{:02}.{:03}Z",
                            at.date(),
                            at.hour(),
                            at.minute(),
                            at.second(),
                            at.millisecond()
                        )
                    })
                }),
                literature: has_literature.then_some(literature),
                inscription: work.receipt.inscription(&work.repository),
            })
        })
        .collect()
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
// verus-boundary e5b2cde9401a2417b38541239b56f28ffad8d620e125afdeb8f40c2ae5af2988 Decode the HTTP query using page_limit and load its indexed projection from the profile actor.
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
    if !crate::catalog_policy::portal::page_limit(limit) {
        return Err(BAD_QUERY);
    }
    let before = query.before.as_deref().map(parse_before).transpose()?;
    let index = app
        .contributor_profiles
        .ask(ReadAuthor(github_id.clone()))
        .await
        .map_err(|_| BAD_DATA)?;
    read_profile(&app.store, github_id, locale, limit, before, &index)
        .await
        .map(Json)
}

// verus-boundary 21a3ab0bbe6a96933516b56d2f1b68b6ffca2957ea1d0cf59ceb49a4bee74f87 Load the authoritative first-solution records from MongoDB and project the latest public work.
pub(crate) async fn og_profile(
    store: &store::Store,
    github_id: &str,
    locale: &str,
) -> Result<PublicContributorProfile> {
    let index = ContributorIndex::load(store, github_id, None).await?;
    read_profile(store, github_id.to_owned(), locale, 1, None, &index).await
}

// verus-boundary 1b1dd21970220ef207d4a9ba6c8f529e1580b9ea21c55bcd52e174ef549dbc5b Apply the verified page bounds to an indexed projection and read the localized works from MongoDB.
async fn read_profile(
    store: &store::Store,
    github_id: String,
    locale: &str,
    limit: usize,
    before: Option<(DateTime, &str)>,
    index: &ContributorIndex,
) -> Result<PublicContributorProfile> {
    let login = index.login.clone().ok_or(NOT_FOUND)?;
    let start = before.map_or(0, |(at, id)| {
        index
            .works
            .partition_point(|work| work.cursor() <= (Reverse(at), id))
    });
    let end = crate::catalog_policy::portal::page_end(start, limit, index.works.len());
    let next_before = (end < index.works.len()).then(|| {
        let last = &index.works[end - 1];
        format!(
            "{}:{}",
            last.receipt.id.timestamp().timestamp_millis(),
            last.problem_id
        )
    });
    let works = page_works(store, locale, &index.works[start..end]).await?;
    Ok(PublicContributorProfile {
        github_id,
        login,
        summary: index.summary.clone(),
        works,
        next_before,
    })
}
