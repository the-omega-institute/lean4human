use super::*;
use crate::catalog_policy as policy;
use crate::snapshots::{PeriodicSnapshot, SnapshotSource};
use crate::{
    auth::{verified_browser_session, VerifiedBrowserSession},
    problems::{
        catalog_collation, problem_identifier_filter, public_problem_id, ready, translated,
        translated_subjects, Literature, Subjects,
    },
    proofs::{decision_verdict, with_proof_decision},
};
use axum::extract::{Path, Query};
use futures_util::TryStreamExt;
use kameo::message::{Context, Message};
use mongodb::{
    bson::{doc, oid::ObjectId, DateTime, Document},
    options::{CollectionOptions, Hint, IndexOptions, WriteConcern},
    Collection, Database, IndexModel,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{OnceCell, RwLock};
use utoipa::ToSchema;

const COLLECTION: &str = "proofProblemVotes";
const VOTER_INDEX: &str = "one_vote_per_problem_and_account";
const FEED_LIMIT: usize = 20;
const MAX_CACHED_OPEN: i64 = 5_000;
const UNAVAILABLE: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "catalog_data_unavailable");
const RESOLVED: ApiError = ApiError(StatusCode::CONFLICT, "problem_resolved");

#[derive(Default)]
pub struct ProblemVotes {
    collection: OnceCell<Collection<Document>>,
    // Orders durable inserts against successful snapshot reads. Never hold this
    // lock while asking the actor, since a refresh can be waiting for it.
    snapshot_revision: RwLock<u64>,
}

impl ProblemVotes {
    async fn collection(&self, db: &Database) -> Result<&Collection<Document>> {
        self.collection
            .get_or_try_init(|| async {
                let votes = db.collection_with_options(
                    COLLECTION,
                    CollectionOptions::builder()
                        .write_concern(WriteConcern::majority())
                        .build(),
                );
                votes
                    .create_index(
                        IndexModel::builder()
                            .keys(doc! {"problemId": 1, "voter": 1})
                            .options(
                                IndexOptions::builder()
                                    .name(VOTER_INDEX.to_owned())
                                    .unique(true)
                                    .collation(catalog_collation())
                                    .build(),
                            )
                            .build(),
                    )
                    .await?;
                Ok(votes)
            })
            .await
    }
}

fn voter_key(session: &VerifiedBrowserSession) -> String {
    auth::sha256(&json!([session.issuer, session.subject]).to_string())
}

fn read_voter(app: &App, headers: &HeaderMap) -> Result<Option<String>> {
    let session = verified_browser_session(app, headers);
    match policy::voter_view(
        headers.contains_key("x-chrono-expected-subject"),
        session.is_ok(),
    ) {
        policy::VoterView::Account | policy::VoterView::AuthenticationError => {
            Ok(Some(voter_key(&session?.1)))
        }
        policy::VoterView::Anonymous => Ok(None),
    }
}

#[derive(Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct VoteSummary {
    vote_count: u64,
    voted: bool,
}

fn group_votes(voter: Option<String>) -> Document {
    doc! {"$group": {
        "_id": "$problemId", "voteCount": {"$sum": 1},
        "voted": {"$max": {"$eq": ["$voter", voter]}}
    }}
}

#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct HotProblem {
    problem_id: String,
    #[serde(skip)]
    published_at: Option<DateTime>,
    title: String,
    #[serde(flatten)]
    subjects: Subjects,
    tags: Vec<crate::tags::Tag>,
    vote_count: u64,
    voted: bool,
    literature: Literature,
}

#[derive(Serialize, ToSchema)]
struct HotProblems {
    problems: Vec<HotProblem>,
}

async fn hot(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<LocaleQuery>,
) -> Result<Json<HotProblems>> {
    let voter = read_voter(&app, &headers)?;
    let locale = query.resolve()?;
    // A notification and its HTTP reread can land on different replicas.
    let revision = if headers.get("x-chrono-hot-update").is_some_and(|v| v == "1") {
        Some(crate::stats::hot_revision(&app.store.db).await?)
    } else {
        None
    };
    let mut problems = app
        .hot_problems
        .ask(GetHot { locale, revision })
        .await
        .map_err(|_| UNAVAILABLE)?;
    if let Some(voter) = voter.filter(|_| !problems.is_empty()) {
        let ids: Vec<_> = problems.iter().map(|problem| &problem.problem_id).collect();
        let mut votes: HashMap<_, _> = app
            .problem_votes
            .collection(&app.store.db)
            .await?
            .aggregate([
                doc! {"$match": {"problemId": {"$in": ids}}},
                group_votes(Some(voter)),
            ])
            .with_type::<ProblemBallot>()
            .hint(Hint::Name(VOTER_INDEX.to_owned()))
            .collation(catalog_collation())
            .max_time(crate::problems::MAX_TIME)
            .await?
            .map_ok(|row| (row.problem_id, row.summary))
            .try_collect()
            .await?;
        for problem in &mut problems {
            let summary = votes.remove(&problem.problem_id).unwrap_or_default();
            problem.vote_count = summary.vote_count;
            problem.voted = summary.voted;
        }
        problems.sort_unstable_by(|a, b| {
            b.vote_count
                .cmp(&a.vote_count)
                .then_with(|| b.published_at.cmp(&a.published_at))
                .then_with(|| b.problem_id.cmp(&a.problem_id))
        });
    }
    Ok(Json(HotProblems { problems }))
}

#[derive(Deserialize)]
struct ProblemBallot {
    #[serde(rename = "_id")]
    problem_id: String,
    #[serde(flatten)]
    summary: VoteSummary,
}

pub(super) type HotProblemsBoard = PeriodicSnapshot<HotProblemsSource>;

pub(super) struct HotProblemsSource {
    pub(super) feed: live::Feed,
    pub(super) store: Arc<store::Store>,
    pub(super) catalog: Arc<problems::PublicProblems>,
    pub(super) votes: Arc<ProblemVotes>,
}

pub(super) struct HotSnapshot {
    revision: u64,
    problems: Vec<RankedProblem>,
}

struct RankedProblem {
    problem_id: String,
    published_at: Option<DateTime>,
    vote_count: u64,
    localized: HashMap<&'static str, HotProblem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HotRow {
    problem_id: String,
    published_at: Option<DateTime>,
    vote_count: u64,
    tags: Vec<crate::tags::Tag>,
    #[serde(default)]
    references: Vec<crate::publishing::Reference>,
    localized: HashMap<String, HotDisplay>,
}

#[derive(Deserialize)]
struct HotDisplay {
    title: String,
    #[serde(flatten)]
    subjects: Subjects,
}

impl SnapshotSource for HotProblemsSource {
    type Snapshot = HotSnapshot;
    const UNAVAILABLE: ApiError = UNAVAILABLE;
    const TIMING_OPERATION: &'static str = "snapshot_hot_problems";

    async fn load(&self, _: DateTime) -> Result<HotSnapshot> {
        self.votes.collection(&self.store.db).await?;
        let catalog = self.catalog.collection(&self.store).await?;
        let mut revision = self.votes.snapshot_revision.write().await;
        let problems = ranked_problems(catalog).await?;
        *revision += 1;
        self.feed.invalidate();
        Ok(HotSnapshot {
            revision: *revision,
            problems,
        })
    }
}

async fn ranked_problems(catalog: &Collection<Document>) -> Result<Vec<RankedProblem>> {
    let localized: Document = LOCALES
        .locales
        .iter()
        .map(|locale| {
            let code = &locale.code;
            (
                code.clone(),
                doc! {
                    "title": translated(code, "title", "$title"),
                    "subjectKeys": {"$ifNull": ["$subjects", []]},
                    "subjects": translated_subjects(code)
                }
                .into(),
            )
        })
        .collect();
    let rows: Vec<HotRow> = catalog
        .aggregate([
            doc! {"$match": ready()},
            with_proof_decision(),
            doc! {"$match": {"proofConclusion.0": {"$exists": false}}},
            doc! {"$project": {
                "_id": 0, "problemId": 1, "title": 1, "translations": 1, "subjects": 1,
                "tags": 1, "references": 1, "publishedAt": 1
            }},
            doc! {"$lookup": {
                "from": COLLECTION, "localField": "problemId", "foreignField": "problemId",
                "pipeline": [{"$count": "voteCount"}],
                "as": "votes"
            }},
            doc! {"$set": {
                "voteCount": {"$ifNull": [{"$arrayElemAt": ["$votes.voteCount", 0]}, 0]}
            }},
            doc! {"$sort": {"voteCount": -1, "publishedAt": -1, "problemId": -1}},
            doc! {"$limit": MAX_CACHED_OPEN},
            doc! {"$project": {
                "problemId": 1, "publishedAt": 1, "voteCount": 1, "references": 1,
                "tags": {"$ifNull": ["$tags", []]}, "localized": localized
            }},
        ])
        .with_type()
        .collation(catalog_collation())
        .max_time(crate::problems::MAX_TIME)
        .await?
        .try_collect()
        .await?;
    rows.into_iter().map(RankedProblem::from_row).collect()
}

impl RankedProblem {
    fn from_row(row: HotRow) -> Result<Self> {
        let problem_id = public_problem_id(row.problem_id)?;
        let mut localized = HashMap::new();
        let mut displays = row.localized;
        for locale in &LOCALES.locales {
            let code = locale.code.as_str();
            let display = displays.remove(code).ok_or(UNAVAILABLE)?;
            let literature = crate::publishing::literature(&row.references, code, None);
            let mut tags = row.tags.clone();
            literature.append_tags(&mut tags, crate::problems::ProofStatus::Unproved);
            localized.insert(
                code,
                HotProblem {
                    problem_id: problem_id.clone(),
                    published_at: row.published_at,
                    title: display.title,
                    subjects: display.subjects,
                    tags,
                    vote_count: row.vote_count,
                    voted: false,
                    literature,
                },
            );
        }
        Ok(Self {
            problem_id,
            published_at: row.published_at,
            vote_count: row.vote_count,
            localized,
        })
    }
}

struct GetHot {
    locale: &'static str,
    revision: Option<i64>,
}

impl Message<GetHot> for HotProblemsBoard {
    type Reply = Result<Vec<HotProblem>>;

    async fn handle(&mut self, get: GetHot, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        if let Some(revision) = get.revision {
            self.refresh_changed(revision, DateTime::now()).await?;
        }
        self.latest()
            .ok_or(UNAVAILABLE)?
            .problems
            .iter()
            .take(FEED_LIMIT)
            .map(|row| {
                let mut problem = row.localized.get(get.locale).ok_or(UNAVAILABLE)?.clone();
                problem.vote_count = row.vote_count;
                Ok(problem)
            })
            .collect()
    }
}

struct RecordVote {
    problem_id: String,
    revision: u64,
}

impl Message<RecordVote> for HotProblemsBoard {
    type Reply = ();

    async fn handle(&mut self, vote: RecordVote, _: &mut Context<Self, ()>) {
        let Some(snapshot) = self
            .latest_mut()
            .filter(|snapshot| snapshot.revision == vote.revision)
        else {
            // A later successful refresh already counted this durable insert.
            return;
        };
        if let Some(problem) = snapshot
            .problems
            .iter_mut()
            .find(|row| row.problem_id == vote.problem_id)
        {
            problem.vote_count += 1;
            snapshot.problems.sort_unstable_by(|a, b| {
                b.vote_count
                    .cmp(&a.vote_count)
                    .then_with(|| b.published_at.cmp(&a.published_at))
                    .then_with(|| b.problem_id.cmp(&a.problem_id))
            });
            self.source.feed.invalidate();
        }
    }
}

pub(super) struct MarkResolved {
    pub(super) problem_id: String,
}

impl Message<MarkResolved> for HotProblemsBoard {
    type Reply = ();

    async fn handle(&mut self, resolved: MarkResolved, _: &mut Context<Self, ()>) {
        if let Some(snapshot) = self.latest_mut() {
            let old_len = snapshot.problems.len();
            snapshot
                .problems
                .retain(|row| row.problem_id != resolved.problem_id);
            if snapshot.problems.len() != old_len {
                self.source.feed.invalidate();
            }
        }
    }
}

async fn require_open_problem(app: &App, problem_id: &str) -> Result<()> {
    let mut filter = ready();
    filter.extend(problem_identifier_filter(problem_id).ok_or(MISSING)?);
    let catalog = app.public_problems.collection(&app.store).await?;
    let problem = catalog
        .aggregate([
            doc! {"$match": filter},
            with_proof_decision(),
            doc! {"$project": {"_id": 0, "verdict": decision_verdict()}},
        ])
        .collation(catalog_collation())
        .max_time(crate::problems::MAX_TIME)
        .await?
        .try_next()
        .await?;
    match policy::vote(problem.as_ref().map(|ready| ready.contains_key("verdict"))) {
        policy::Vote::Missing => Err(MISSING),
        policy::Vote::Resolved => {
            let _ = app
                .hot_problems
                .tell(MarkResolved {
                    problem_id: problem_id.to_owned(),
                })
                .await;
            Err(RESOLVED)
        }
        policy::Vote::Cast => Ok(()),
    }
}

/// Read the ballot for one unresolved published problem.
#[utoipa::path(get, path = "/api/v1/problems/{problemId}/vote", operation_id = "getProblemVote",
    security((), ("BrowserSession" = [])),
    params(
        ("problemId" = String, Path, description = "Exact-case canonical proposition identifier"),
        ("X-Chrono-Expected-Subject" = Option<String>, Header, description = "When supplied, require the browser session to match this encoded NyxID subject")
    ),
    responses((status = 200, description = "Total votes and whether this browser account voted", body = VoteSummary), (status = 401, description = "Expected browser session is missing"), (status = 404, description = "No published problem for this identifier"), (status = 409, description = "Problem resolved or browser account changed"), (status = 503, description = "Catalog unavailable"))
)]
async fn read(
    State(app): State<App>,
    Path(problem_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<VoteSummary>> {
    let voter = read_voter(&app, &headers)?;
    require_open_problem(&app, &problem_id).await?;
    let votes = app.problem_votes.collection(&app.store.db).await?;
    let summary = votes
        .aggregate([
            doc! {"$match": {"problemId": problem_id}},
            group_votes(voter),
        ])
        .with_type::<VoteSummary>()
        .collation(catalog_collation())
        .max_time(crate::problems::MAX_TIME)
        .await?
        .try_next()
        .await?
        .unwrap_or_default();
    Ok(Json(summary))
}

/// Cast the current browser account's one vote for an unresolved published problem.
#[utoipa::path(put, path = "/api/v1/problems/{problemId}/vote", operation_id = "castProblemVote",
    security(("BrowserSession" = [])),
    params(
        ("problemId" = String, Path, description = "Exact-case canonical proposition identifier"),
        ("Origin" = String, Header, description = "The portal origin"),
        ("X-Chrono-Expected-Subject" = Option<String>, Header, description = "The encoded NyxID subject shown to the voter")
    ),
    responses((status = 204, description = "Vote recorded or already present"), (status = 401, description = "Sign in required"), (status = 403, description = "Origin does not match"), (status = 404, description = "No published problem for this identifier"), (status = 409, description = "Problem resolved or browser account changed"), (status = 503, description = "Catalog unavailable"))
)]
async fn cast(
    State(app): State<App>,
    Path(problem_id): Path<String>,
    headers: HeaderMap,
) -> Result<StatusCode> {
    let (browser, session) = verified_browser_session(&app, &headers)?;
    browser.origin(&headers)?;
    require_open_problem(&app, &problem_id).await?;
    let votes = app.problem_votes.collection(&app.store.db).await?;
    let snapshot_revision = app.problem_votes.snapshot_revision.read().await;
    let updated = votes
        .update_one(
            doc! {"problemId": &problem_id, "voter": voter_key(&session)},
            doc! {"$setOnInsert": {"_id": ObjectId::new()}},
        )
        .upsert(true)
        .collation(catalog_collation())
        .await?;
    let revision = *snapshot_revision;
    drop(snapshot_revision);
    if updated.upserted_id.is_some() {
        crate::stats::record(&app.store.db, crate::stats::Change::Hot).await;
        let _ = app
            .hot_problems
            .ask(RecordVote {
                problem_id,
                revision,
            })
            .await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(utoipa::OpenApi)]
#[openapi(
    paths(read, cast),
    components(schemas(HotProblems, HotProblem, VoteSummary))
)]
pub struct VoteCatalog;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/problems/hot", get(hot))
        .route("/api/v1/problems/{problemId}/vote", get(read).put(cast))
}
