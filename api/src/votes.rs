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
    // verus-boundary ff72c2e0e5ae5ad8e7d67fcf34a3f0e23802c0df66286eb36eb0e223864eec8c Initialize the MongoDB vote collection and its unique per-voter index.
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

// verus-boundary ef6b802154960453d13a0a454c3b90cd0bfb2bbcacd34830bb5109dad6c6b712 Serialize the signed account identifiers and hash the result for MongoDB.
fn voter_key(session: &VerifiedBrowserSession) -> String {
    auth::sha256(&json!([session.issuer, session.subject]).to_string())
}

// verus-boundary 1563e67af72c7e137dfad8b120850acd7a659e52a902a4ae43f261e082602ef0 Verify the browser headers and apply voter_view to decide which identity to pass to MongoDB.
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

// verus-boundary 9a8f91552a03ef101058347162fdf4791d3c48368eb115d564d21d8698fa7595 Encode the per-problem vote and viewer summary as a MongoDB aggregation stage.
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

// verus-boundary 1bac752a761355df3e677ddd08ccd24969a7558e5edb9a8716c639ee5aa03e2b Read the actor snapshot and merge the current voter's MongoDB ballots using hot_order.
async fn hot(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<LocaleQuery>,
) -> Result<Json<HotProblems>> {
    let voter = read_voter(&app, &headers)?;
    let locale = query.resolve()?;
    let mut problems = app
        .hot_problems
        .ask(GetHot(locale))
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
            crate::catalog_policy::portal::hot_order(
                a.vote_count,
                b.vote_count,
                a.published_at.cmp(&b.published_at),
                a.problem_id.cmp(&b.problem_id),
            )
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

    // verus-boundary 9d8701fd3b259fc86c3df129b2b35aa9bb5c1c948968d394dc570da982ede10c Read the ranked MongoDB snapshot under the revision lock and signal live readers.
    async fn load(&self, _: DateTime) -> Result<HotSnapshot> {
        self.votes.collection(&self.store.db).await?;
        let catalog = self.catalog.tagged_collection(&self.store).await?;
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

// verus-boundary 677057eef78a030fd9f2e1f6ed3670c63f7009edb6329fed548de1409c4adb86 Execute the ranked public-problem aggregation and decode the returned rows.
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
            problems::display_tag_fields(),
            doc! {"$project": {
                "problemId": 1, "title": 1, "translations": 1, "subjects": 1,
                "tags": 1, "references": 1, "publishedAt": 1
            }},
            doc! {"$unionWith": {"coll": catalog.name(), "pipeline": proofs::settled_catalog_rows()}},
            doc! {"$group": {"_id": "$_id", "candidate": {"$first": "$$ROOT"},
                "settled": {"$max": "$settled"}}},
            doc! {"$match": {"settled": {"$ne": true}}},
            doc! {"$replaceWith": "$candidate"},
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
    // verus-boundary 189cf46652edd28e56b3a9e4d9fb0fb5aca6d75226bac173e48bd16f2bffd1ae Translate a MongoDB row into per-locale hot-problem response values.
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

struct GetHot(&'static str);

impl Message<GetHot> for HotProblemsBoard {
    type Reply = Result<Vec<HotProblem>>;

    // verus-boundary 27b0648a09b947b247213757ce11fe6678753936d58650cf8b0545f143244a4d Copy the requested locale from the current actor snapshot to its bounded response.
    async fn handle(&mut self, locale: GetHot, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        self.latest()
            .ok_or(UNAVAILABLE)?
            .problems
            .iter()
            .take(FEED_LIMIT)
            .map(|row| {
                let mut problem = row.localized.get(locale.0).ok_or(UNAVAILABLE)?.clone();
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

    // verus-boundary 37ce6249eb2df1d3f35657fffc46f9e4254a6df5d4c7b5d921c9bb3900902aa8 Apply the verified vote revision check and ordering to a durable insert reported to the Kameo actor.
    async fn handle(&mut self, vote: RecordVote, _: &mut Context<Self, ()>) {
        let Some(snapshot) = self.latest_mut().filter(|snapshot| {
            crate::catalog_policy::portal::apply_vote_delta(snapshot.revision, vote.revision)
        }) else {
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
                crate::catalog_policy::portal::hot_order(
                    a.vote_count,
                    b.vote_count,
                    a.published_at.cmp(&b.published_at),
                    a.problem_id.cmp(&b.problem_id),
                )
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

    // verus-boundary 03546b3b0da94d1c79d0b3ea0f7a9330f13f86eb862b245afa427ee34f1757ba Remove the resolved ID from the held Kameo snapshot and notify its live readers.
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

// verus-boundary 72a2f9e7b8a4760e19c3e4b1ccb73c4e9d7d034e00442456303a574015add378 Query the MongoDB decision, apply the verified vote policy and invalidate resolved problems.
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
// verus-boundary cf32fdf449d02260e8ebc6dbf174601ce7a4ae306c3ae6eeb3c10bec49753356 Read the authenticated viewer's vote summary from MongoDB and return the HTTP response.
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
// verus-boundary 54ad2a1c67ed19ef5de18872c4ee2c5b681a799abf6fde5daab07e5a78e06c4b Idempotently upsert the ballot in MongoDB and notify the actor when the driver reports an insert.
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

// verus-boundary f9c215d3f449e4036dca6c527b10dd3cc3106bee32440681cf3b4c60b73364e0 Register the Axum problem voting and hot-problem endpoints.
pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/problems/hot", get(hot))
        .route("/api/v1/problems/{problemId}/vote", get(read).put(cast))
}
