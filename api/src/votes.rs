use super::*;
use crate::catalog_policy as policy;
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
use mongodb::{
    bson::{doc, oid::ObjectId, Document},
    options::{CollectionOptions, IndexOptions, WriteConcern},
    Collection, Database, IndexModel,
};
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;
use utoipa::ToSchema;

const COLLECTION: &str = "proofProblemVotes";
const FEED_LIMIT: i64 = 20;
const RESOLVED: ApiError = ApiError(StatusCode::CONFLICT, "problem_resolved");

#[derive(Default)]
pub struct ProblemVotes {
    collection: OnceCell<Collection<Document>>,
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
                                    .name("one_vote_per_problem_and_account".to_owned())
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
        "_id": null, "voteCount": {"$sum": 1},
        "voted": {"$max": {"$eq": ["$voter", voter]}}
    }}
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct HotProblem {
    problem_id: String,
    title: String,
    #[serde(flatten)]
    subjects: Subjects,
    tags: Vec<crate::tags::Tag>,
    vote_count: u64,
    voted: bool,
    #[serde(default, skip_serializing)]
    #[schema(ignore)]
    references: Vec<crate::publishing::Reference>,
    #[serde(skip_deserializing)]
    literature: Literature,
}

#[derive(Serialize, ToSchema)]
struct HotProblems {
    problems: Vec<HotProblem>,
}

/// List up to 20 unresolved published problems by vote count and publication time.
#[utoipa::path(get, path = "/api/v1/problems/hot", operation_id = "listHotProblems",
    security((), ("BrowserSession" = [])),
    params(("locale" = Option<String>, Query, description = "Registered site language for titles and subject labels. Defaults to English. Missing fields use English, then the original text."),
        ("X-Chrono-Expected-Subject" = Option<String>, Header, description = "When supplied, require the browser session to match this encoded NyxID subject")),
    responses((status = 200, description = "Ranked unresolved published problems", body = HotProblems), (status = 400, description = "Invalid language query"), (status = 401, description = "Expected browser session is missing"), (status = 409, description = "Browser account changed"), (status = 503, description = "Catalog unavailable"))
)]
async fn hot(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<LocaleQuery>,
) -> Result<Json<HotProblems>> {
    let voter = read_voter(&app, &headers)?;
    let locale = query.resolve()?;
    app.problem_votes.collection(&app.store.db).await?;
    let catalog = app.public_problems.collection(&app.store).await?;
    let mut problems: Vec<HotProblem> = catalog
        .aggregate([
            doc! {"$match": ready()},
            with_proof_decision(),
            doc! {"$match": {"proofConclusion.0": {"$exists": false}}},
            doc! {"$project": {
                "_id": 0, "problemId": 1, "title": translated(locale, "title", "$title"),
                "subjectKeys": {"$ifNull": ["$subjects", []]}, "subjects": translated_subjects(locale), "tags": {"$ifNull": ["$tags", []]}, "references": 1, "publishedAt": 1
            }},
            doc! {"$lookup": {
                "from": COLLECTION, "localField": "problemId", "foreignField": "problemId",
                "pipeline": [group_votes(voter)],
                "as": "votes"
            }},
            doc! {"$set": {
                "voteCount": {"$ifNull": [{"$arrayElemAt": ["$votes.voteCount", 0]}, 0]},
                "voted": {"$ifNull": [{"$arrayElemAt": ["$votes.voted", 0]}, false]}
            }},
            doc! {"$sort": {"voteCount": -1, "publishedAt": -1, "problemId": -1}},
            doc! {"$limit": FEED_LIMIT},
            doc! {"$unset": ["votes", "publishedAt"]},
        ])
        .with_type()
        .collation(catalog_collation())
        .max_time(crate::problems::MAX_TIME)
        .await?
        .try_collect()
        .await?;
    for problem in &mut problems {
        problem.literature = crate::publishing::literature(&problem.references, locale, None);
        problem
            .literature
            .append_tags(&mut problem.tags, crate::problems::ProofStatus::Unproved);
        problem.problem_id = public_problem_id(std::mem::take(&mut problem.problem_id))?;
    }
    Ok(Json(HotProblems { problems }))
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
        policy::Vote::Resolved => Err(RESOLVED),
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
    votes
        .update_one(
            doc! {"problemId": problem_id, "voter": voter_key(&session)},
            doc! {"$setOnInsert": {"_id": ObjectId::new()}},
        )
        .upsert(true)
        .collation(catalog_collation())
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(utoipa::OpenApi)]
#[openapi(
    paths(hot, read, cast),
    components(schemas(HotProblems, HotProblem, VoteSummary))
)]
pub struct VoteCatalog;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/problems/hot", get(hot))
        .route("/api/v1/problems/{problemId}/vote", get(read).put(cast))
}
