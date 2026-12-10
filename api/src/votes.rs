use super::*;
use crate::catalog_policy::{self as policy, portal::hot_limit};
use crate::snapshots::{PeriodicSnapshot, SnapshotSource};
use crate::{
    auth::{verified_browser_session, VerifiedBrowserSession},
    problems::{
        catalog_collation, problem_identifier_filter, public_problem_id, ready,
        translated_subjects, Literature, Subjects,
    },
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
use tokio::sync::{watch, OnceCell, RwLock};
use utoipa::ToSchema;

const COLLECTION: &str = "proofProblemVotes";
const VOTER_INDEX: &str = "one_vote_per_problem_and_account";
const MAX_CACHED_OPEN: i64 = 5_000;
const UNAVAILABLE: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "catalog_data_unavailable");
const RESOLVED: ApiError = ApiError(StatusCode::CONFLICT, "problem_resolved");

pub struct ProblemVotes {
    first_shared: watch::Sender<bool>,
    collection: OnceCell<Collection<Document>>,
    // Orders durable inserts against successful snapshot reads. Never hold this
    // lock while asking the actor, since a refresh can be waiting for it.
    snapshot_revision: RwLock<u64>,
}

impl Default for ProblemVotes {
    // verus-boundary 593b2ed68f33580047886f736ad2a65ca2a101ab3cad05027cb2f69fb461b5c8 Create the Tokio startup watch, vote collection OnceCell, and local revision lock.
    fn default() -> Self {
        Self {
            first_shared: watch::channel(false).0,
            collection: OnceCell::new(),
            snapshot_revision: RwLock::new(0),
        }
    }
}

impl ProblemVotes {
    /// Wait for the startup computation that all cold requests already share.
    // verus-boundary 856f41a40952e496a0e2b661bf6403b666b171e4a0f7ad9bccacb8fb5db25b80 Await the first successful Kameo snapshot publication through a bounded Tokio watch subscription.
    async fn wait_first_shared(&self) -> Result<()> {
        if *self.first_shared.borrow() {
            return Ok(());
        }
        let mut ready = self.first_shared.subscribe();
        let delivered = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            ready.wait_for(|installed| *installed),
        )
        .await
        .map_err(|_| UNAVAILABLE)?;
        delivered.map(|_| ()).map_err(|_| UNAVAILABLE)
    }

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

#[derive(Clone, Deserialize, Serialize, ToSchema)]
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

// verus-boundary 495b980fd65b9d196ff136a56d6b4b7e6c9782cf9cde2fb1f12de8c9c65b1d58 Read the actor snapshot and merge the current voter's MongoDB ballots using hot_order.
async fn hot(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<LocaleQuery>,
) -> Result<Json<HotProblems>> {
    let voter = read_voter(&app, &headers)?;
    let locale = query.resolve()?;
    // The HTTP request following a WebSocket notification may reach a different replica.
    let published = if headers.get("x-chrono-hot-update").is_some_and(|v| v == "1") {
        app.public_stats.latest_hot().await.and_then(|bytes| {
            let rows: Vec<RankedProblem> = serde_json::from_slice(&bytes).ok()?;
            localized_hot(&rows, locale).ok()
        })
    } else {
        None
    };
    let mut problems = match published {
        Some(rows) => rows,
        None => {
            if app.public_stats.enabled() {
                app.problem_votes.wait_first_shared().await?;
            }
            app.hot_problems
                .ask(GetHot(locale))
                .await
                .map_err(|_| UNAVAILABLE)?
        }
    };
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
    pub(super) shared: bool,
    pub(super) feed: live::Feed,
    pub(super) store: Arc<store::Store>,
    pub(super) catalog: Arc<problems::PublicProblems>,
    pub(super) votes: Arc<ProblemVotes>,
}

pub(super) struct HotSnapshot {
    revision: u64,
    problems: Vec<RankedProblem>,
}

#[derive(Deserialize, Serialize)]
struct RankedProblem {
    problem_id: String,
    published_at: Option<DateTime>,
    vote_count: u64,
    localized: HashMap<String, HotProblem>,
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
    title: Vec<Option<String>>,
    #[serde(flatten)]
    subjects: Subjects,
}

impl SnapshotSource for HotProblemsSource {
    type Snapshot = HotSnapshot;
    const UNAVAILABLE: ApiError = UNAVAILABLE;
    const TIMING_OPERATION: &'static str = "snapshot_hot_problems";

    // verus-boundary 1b9f5cc9ad00d28e5492847669de83b0759ae7ca81a8440927ecb950ec026e65 Expose the configured snapshot scheduler mode to the Kameo startup adapter.
    fn shared(&self) -> bool {
        self.shared
    }

    // verus-boundary d2e39b75783fa90d97026b400b32e7b7847ffa3a7919147bc90cc99bcb25d593 Read the ranked MongoDB snapshot under the revision lock and signal live readers.
    async fn load(&self, _: DateTime) -> Result<HotSnapshot> {
        self.votes.collection(&self.store.db).await?;
        let catalog = self.catalog.tagged_collection(&self.store).await?;
        let mut revision = self.votes.snapshot_revision.write().await;
        let problems = ranked_problems(catalog, None, MAX_CACHED_OPEN).await?;
        *revision += 1;
        self.feed.invalidate();
        Ok(HotSnapshot {
            revision: *revision,
            problems,
        })
    }
}

// verus-boundary b9c4744ad5f496d6d39268e607a7bf182678e3d237d1a615e5fdd9c448fc4db4 Execute the ranked public-problem aggregation and decode the returned rows.
async fn ranked_problems(
    catalog: &Collection<Document>,
    touched: Option<&[String]>,
    limit: i64,
) -> Result<Vec<RankedProblem>> {
    let localized: Document = LOCALES
        .locales
        .iter()
        .map(|locale| {
            let code = &locale.code;
            (
                code.clone(),
                doc! {
                    "title": problems::plain_candidates(code, "title", "$title"),
                    "subjectKeys": {"$ifNull": ["$subjects", []]},
                    "subjects": translated_subjects(code)
                }
                .into(),
            )
        })
        .collect();
    let mut candidates = ready();
    let mut settled = proofs::settled_catalog_rows();
    if let Some(ids) = touched {
        let by_id = doc! {"$in": ids.to_vec()};
        candidates.insert("problemId", by_id.clone());
        settled.insert(0, doc! {"$match": {"problemId": by_id}});
    }
    let rows: Vec<HotRow> = catalog
        .aggregate([
            doc! {"$match": candidates},
            problems::display_tag_fields(),
            doc! {"$project": {
                "problemId": 1, "title": 1, "translations": 1, "subjects": 1,
                "tags": 1, "references": 1, "publishedAt": 1
            }},
            doc! {"$unionWith": {"coll": catalog.name(), "pipeline": settled}},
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
            doc! {"$limit": limit},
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
    // verus-boundary cd9a491af3add772f95c67fcb6b6984a0a97b8491d150d0b037e22c574199f21 Translate a MongoDB row into per-locale hot-problem response values.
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
                code.to_owned(),
                HotProblem {
                    problem_id: problem_id.clone(),
                    published_at: row.published_at,
                    title: problems::plain_label(&display.title, &problem_id),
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

/// The baseline covers every unchanged candidate that could still be in the top 20.
/// Changed ballots are absolute per-problem counts from MongoDB, including off-board IDs.
// verus-boundary eccb872eb5bb0068f833f04814e618cfd4cf4834f46eec71a6e149fd3c6ed821 Read the full or selected MongoDB rows, check vote_refresh_complete, and encode the ordered top_hot prefix for the shared snapshot.
pub(super) async fn build_shared(app: &App, change: Option<(&[u8], &[String])>) -> Result<Vec<u8>> {
    app.problem_votes.collection(&app.store.db).await?;
    let catalog = app.public_problems.tagged_collection(&app.store).await?;
    if let Some((bytes, ids)) = change {
        if let Ok(mut rows) = serde_json::from_slice::<Vec<RankedProblem>>(bytes) {
            let changed = ranked_problems(catalog, Some(ids), ids.len().max(1) as i64).await?;
            let complete = ids.iter().all(|id| {
                let count = |row: &RankedProblem| &row.problem_id == id;
                crate::catalog_policy::portal::vote_refresh_complete(
                    rows.iter().find(|r| count(r)).map(|r| r.vote_count),
                    changed.iter().find(|r| count(r)).map(|r| r.vote_count),
                )
            });
            if complete {
                rows.retain(|r| !ids.contains(&r.problem_id));
                rows.extend(changed);
                rows.sort_unstable_by(|a, b| {
                    crate::catalog_policy::portal::hot_order(
                        a.vote_count,
                        b.vote_count,
                        a.published_at.cmp(&b.published_at),
                        a.problem_id.cmp(&b.problem_id),
                    )
                });
                crate::catalog_policy::portal::top_hot(&mut rows);
                return serde_json::to_vec(&rows).map_err(|_| UNAVAILABLE);
            }
        }
    }
    let rows = ranked_problems(catalog, None, hot_limit() as i64).await?;
    serde_json::to_vec(&rows).map_err(|_| UNAVAILABLE)
}

struct ApplyShared(Vec<RankedProblem>);

impl Message<ApplyShared> for HotProblemsBoard {
    type Reply = ();

    // verus-boundary ab2be3c6a9c19c646db42edd20fc2b38e85cea1403e21091d5d222337b21a75b Replace the actor snapshot from the fenced shared publication and wake local WebSocket readers.
    async fn handle(&mut self, shared: ApplyShared, _: &mut Context<Self, ()>) {
        self.replace(HotSnapshot {
            revision: 0,
            problems: shared.0,
        });
        self.source.votes.first_shared.send_if_modified(|ready| {
            let first = !*ready;
            *ready = true;
            first
        });
        self.source.feed.invalidate();
    }
}

// verus-boundary 3ab653b11b5f2e4667190ae3681d73e859417159306d305456c5023ecbf458fd Decode the shared public rows and install them through the Kameo mailbox.
pub(super) async fn apply_shared(app: &App, bytes: &[u8]) -> Result<()> {
    let rows = serde_json::from_slice(bytes).map_err(|_| UNAVAILABLE)?;
    app.hot_problems
        .ask(ApplyShared(rows))
        .await
        .map_err(|_| UNAVAILABLE)
}

struct GetHot(&'static str);

impl Message<GetHot> for HotProblemsBoard {
    type Reply = Result<Vec<HotProblem>>;

    // verus-boundary 6eeae6a3f3a52040a9b5dc87d12917fdbd6472d3bf128bd979504a0281c0d577 Copy the requested locale from the current actor snapshot to its bounded response.
    async fn handle(&mut self, locale: GetHot, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        let snapshot = self.latest().ok_or(UNAVAILABLE)?;
        localized_hot(&snapshot.problems, locale.0)
    }
}

// verus-boundary f9f55c81bbef77b38c10d74b448ee284a0df244d53f3c5a222c3b9db88b31f93 Copy the verified hot_limit prefix into the requested locale, preserving MongoDB ordering fields for the account overlay.
fn localized_hot(rows: &[RankedProblem], locale: &str) -> Result<Vec<HotProblem>> {
    rows.iter()
        .take(hot_limit())
        .map(|row| {
            let mut problem = row.localized.get(locale).ok_or(UNAVAILABLE)?.clone();
            // Shared snapshots may predate display-field validation.
            if crate::publishing::readable_plain(&problem.title).is_none() {
                problem.title = display_locales(locale)
                    .filter_map(|code| row.localized.get(code))
                    .find_map(|entry| crate::publishing::readable_plain(&entry.title))
                    .unwrap_or(&row.problem_id)
                    .to_owned();
            }
            problem.subjects = problem.subjects.public();
            problem.tags.retain_mut(problems::public_tag);
            problem.literature.public_text();
            problem.vote_count = row.vote_count;
            problem.published_at = row.published_at;
            Ok(problem)
        })
        .collect()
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

// verus-boundary 964f6eb59e6d9702884ee6d82843a2bc3e3b90b73e610b7d71c27da024cb0e16 Query the MongoDB decision, apply the verified vote policy and invalidate resolved problems.
async fn require_open_problem(app: &App, problem_id: &str) -> Result<()> {
    let mut filter = problems::published_evidence();
    filter.extend(problem_identifier_filter(problem_id).ok_or(MISSING)?);
    let catalog = app.public_problems.evidence_collection(&app.store).await?;
    let problem = catalog
        .find_one(filter)
        .projection(doc! {"_id":0,"resolved":{"$ne":["$publicEvidence.status","unproved"]}})
        .collation(catalog_collation())
        .max_time(crate::problems::MAX_TIME)
        .await?;
    let resolved = problem
        .map(|row| row.get_bool("resolved").map_err(|_| UNAVAILABLE))
        .transpose()?;
    match policy::vote(resolved) {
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
// verus-boundary efbc872e5db15c6dc915b7dc863feb76c95d8ccde42b4b2e16a42fc95c9e8911 Idempotently upsert the ballot in MongoDB and notify the actor when the driver reports an insert.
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
    if updated.upserted_id.is_some() && app.public_stats.enabled() {
        app.public_stats.voted(&problem_id).await;
    } else if updated.upserted_id.is_some() {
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
