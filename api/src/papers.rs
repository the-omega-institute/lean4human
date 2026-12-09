//! Immutable paper inventory rounds and the evidence used to choose each point’s disposition.
pub(crate) mod activity;
pub(crate) mod assignment_io;
mod community;
mod corrections;
pub(crate) mod decision;
mod settings;
pub(crate) use community::{threshold as review_threshold, HonorRestriction};
pub(crate) mod execution;
use super::*;
use publication_policy::revisions::{self, Phase};

impl Phase {
    fn from_stored(raw: &str) -> Self {
        match raw {
            "pending" => Self::Pending,
            "adjudicating" => Self::Adjudicating,
            "changes-requested" => Self::ChangesRequested,
            "blocked" => Self::Blocked,
            "returned" => Self::Returned,
            "withdrawn" => Self::Withdrawn,
            "verified" => Self::Verified,
            "materializing" => Self::Materializing,
            "completed" => Self::Completed,
            _ => Self::Other,
        }
    }
}
use axum::{
    extract::{DefaultBodyLimit, Path, Query},
    http::Method,
};
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, oid::ObjectId, serialize_to_document, Document},
    options::{IndexOptions, ReturnDocument},
    Collection, IndexModel,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use utoipa::{OpenApi, ToSchema};

const BAD: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_paper_inventory");
const STALE: ApiError = ApiError(StatusCode::CONFLICT, "paper_review_changed");
const DATA: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "invalid_paper_record");
const PAGE: usize = 20;
const PUBLIC_STATES: [&str; 6] = [
    "pending",
    "adjudicating",
    "verified",
    "materializing",
    "completed",
    "blocked",
];

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
enum SourceForm {
    ProvedInSource,
    Conjecture,
    OpenQuestion,
    Definition,
    Other,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct PaperPoint {
    locator: String,
    quote: String,
    statement: String,
    form: SourceForm,
    disposition: Disposition,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Inventory {
    /// Persistent citation URL shared by editions of a work, such as a DOI or arXiv abstract URL.
    paper_identity: String,
    /// Immutable earlier round being corrected, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    supersedes: Option<String>,
    /// Public comments on the parent that this version addresses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    addressed_comments: Vec<String>,
    title: String,
    /// HTTPS link to the specific edition used for extraction.
    source_url: String,
    /// Lowercase hexadecimal SHA-256 of the source file.
    source_sha256: String,
    points: Vec<PaperPoint>,
}

fn checked_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
}
fn sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum DispositionKind {
    Create,
    Local,
    External,
    Derived,
    Uncertain,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Disposition {
    kind: DispositionKind,
    /// Independent value, coverage comparison, direct derivation or the open question.
    reason: String,
    /// Catalogues, source editions and theorem identifiers searched, with the observed findings.
    search_evidence: String,
    /// A public problem ID, fixed external URL, or parent locator as chosen by kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    /// The ProblemPublicationContent to be frozen for this new target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication: Option<Value>,
    /// Clause correspondence in the existing ProblemReviewInput proposal format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proposal: Option<Value>,
}

fn source_url(raw: &str) -> Result<url::Url> {
    let u = url::Url::parse(raw).map_err(|_| BAD)?;
    if !checked_text(raw, 2048)
        || raw.chars().any(char::is_control)
        || u.scheme() != "https"
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err(BAD);
    }
    Ok(u)
}
impl Disposition {
    fn validate(&self) -> Result<()> {
        if !checked_text(&self.reason, 4096) || !checked_text(&self.search_evidence, 4096) {
            return Err(BAD);
        }
        let target = self.target.as_deref();
        let valid = match self.kind {
            DispositionKind::Local => target.is_some_and(problem_ids::valid),
            DispositionKind::External => target.is_some_and(|t| source_url(t).is_ok()),
            DispositionKind::Derived => target.is_some_and(|t| checked_text(t, 512)),
            DispositionKind::Create | DispositionKind::Uncertain => target.is_none(),
        };
        if valid {
            Ok(())
        } else {
            Err(BAD)
        }
    }
}

impl Inventory {
    fn validate(&self) -> Result<()> {
        source_url(&self.paper_identity)?;
        source_url(&self.source_url)?;
        let mut locators = HashSet::new();
        if !checked_text(&self.title, 512)
            || !sha256(&self.source_sha256)
            || self.points.is_empty()
            || self.points.len() > 512
            || !self.points.iter().all(|p| {
                checked_text(&p.locator, 512)
                    && checked_text(&p.quote, 8192)
                    && checked_text(&p.statement, 8192)
                    && locators.insert(p.locator.trim().to_lowercase())
            })
        {
            return Err(BAD);
        }
        let by_locator: HashMap<_, _> = self
            .points
            .iter()
            .map(|p| (p.locator.as_str(), p))
            .collect();
        for point in &self.points {
            point.disposition.validate()?;
            let create = point.disposition.kind == DispositionKind::Create;
            if create != point.disposition.publication.is_some()
                || create != point.disposition.proposal.is_some()
            {
                return Err(BAD);
            }
            let mut path = HashSet::new();
            let mut current = point;
            while current.disposition.kind == DispositionKind::Derived {
                if !path.insert(current.locator.as_str()) {
                    return Err(BAD);
                }
                let parent = current.disposition.target.as_deref().ok_or(BAD)?;
                current = by_locator.get(parent).ok_or(BAD)?;
            }
        }
        Ok(())
    }
}

pub(crate) async fn collection(a: &App) -> Result<&Collection<Document>> {
    a.store
        .papers
        .get_or_try_init(|| async {
            let c = a.store.durable_collection("papers");
            let unique = |keys, condition| {
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .unique(true)
                            .partial_filter_expression(condition)
                            .build(),
                    )
                    .build()
            };
            c.create_indexes([
                unique(doc! {"sourceSha256":1}, doc! {"active":true}),
                unique(
                    doc! {"owner":1,"slot":1},
                    doc! {"status":{"$in":["pending","adjudicating"]}},
                ),
                unique(
                    doc! {"owner":1,"inventoryKey":1},
                    doc! {"inventoryKey":{"$type":"string"}},
                ),
                IndexModel::builder()
                    .keys(doc! {"status":1,"_id":1})
                    .build(),
                IndexModel::builder().keys(doc! {"credits":1}).build(),
                IndexModel::builder()
                    .keys(doc! {"owner":1,"_id":-1})
                    .build(),
                IndexModel::builder()
                    .keys(doc! {"votes.account":1,"_id":-1})
                    .build(),
            ])
            .await?;
            corrections::indexes(a, &c).await?;
            community::indexes(a, &c).await?;
            Ok(c)
        })
        .await
}

fn account_key(issuer: &str, subject: &str) -> String {
    auth::sha256(&json!([issuer, subject]).to_string())
}
fn id(row: &Document) -> Result<String> {
    Ok(row.get_object_id("_id").map_err(|_| DATA)?.to_hex())
}
fn parse_id(raw: &str) -> Result<ObjectId> {
    ObjectId::parse_str(raw).map_err(|_| MISSING)
}

fn summary(row: &Document) -> Result<Value> {
    Ok(
        json!({"id":id(row)?, "title":row.get_str("title").map_err(|_|DATA)?,
        "status":row.get_str("status").map_err(|_|DATA)?, "pointCount":row.get_i32("pointCount").map_err(|_|DATA)?}),
    )
}
// Appended inside the conditional state update. A losing writer or replay cannot add an event.
fn milestone(status: &str) -> Document {
    doc! {"status":status, "at":mongodb::bson::DateTime::now()}
}

fn review_history(row: &Document) -> Result<Value> {
    let Some(stored) = row.get("votes") else {
        return Ok(Value::Null);
    };
    let votes = stored.as_array().ok_or(DATA)?;
    let (mut supports, mut objections) = (0_i64, 0_i64);
    let mut days = BTreeMap::<String, (i64, i64)>::new();
    for vote in votes {
        let vote = vote.as_document().ok_or(DATA)?;
        let Some(approved) = vote.get("approved") else {
            continue;
        };
        let approved = approved.as_bool().ok_or(DATA)?;
        supports += i64::from(approved);
        objections += i64::from(!approved);
        if let Some(recorded) = vote.get("recordedAt") {
            let at = recorded
                .as_datetime()
                .ok_or(DATA)?
                .try_to_rfc3339_string()
                .map_err(|_| DATA)?;
            let (date, _) = at.split_once('T').ok_or(DATA)?;
            let day = days.entry(date.to_owned()).or_default();
            day.0 += i64::from(approved);
            day.1 += i64::from(!approved);
        }
    }

    // The first ballot format stored its outcome only in these two atomic round counters.
    let count = votes.len() as i64;
    if supports + objections < count {
        let (Ok(yes), Ok(no)) = (row.get_i32("approvals"), row.get_i32("objections")) else {
            return Ok(Value::Null);
        };
        let (yes, no) = (i64::from(yes), i64::from(no));
        if yes < supports || no < objections || yes + no != count {
            return Ok(Value::Null);
        }
        (supports, objections) = (yes, no);
    }
    let days: Vec<_> = days.into_iter().map(|(date, (supports, objections))|
        json!({"date":date,"supports":supports,"objections":objections})).collect();
    Ok(json!({"supports":supports,"objections":objections,"days":days}))
}

fn submitted_at(row: &Document) -> Result<String> {
    row.get_object_id("_id")
        .map_err(|_| DATA)?
        .timestamp()
        .try_to_rfc3339_string()
        .map_err(|_| DATA)
}

pub(crate) fn history(row: &Document) -> Result<Value> {
    let mut milestones = Vec::new();
    if let Some(stored) = row.get("milestones") {
        for event in stored.as_array().ok_or(DATA)? {
            let event = event.as_document().ok_or(DATA)?;
            let status = event.get_str("status").map_err(|_| DATA)?;
            let at = event
                .get_datetime("at")
                .map_err(|_| DATA)?
                .try_to_rfc3339_string()
                .map_err(|_| DATA)?;
            milestones.push(json!({"status":status,"at":at}));
        }
    }
    Ok(
        json!({"submittedAt":submitted_at(row)?,"review":review_history(row)?,"milestones":milestones}),
    )
}

fn view(row: &Document) -> Result<Value> {
    let mut data = summary(row)?;
    for field in ["sourceUrl", "sourceSha256", "points"] {
        data[field] = serde_json::to_value(row.get(field).ok_or(DATA)?).map_err(|_| DATA)?;
    }
    if let Some(points) = data["points"].as_array_mut() {
        for (point, record) in points
            .iter_mut()
            .zip(row.get_array("points").map_err(|_| DATA)?)
        {
            if point["disposition"]["kind"] == "create" {
                point["reviewMaterial"] =
                    publishing::paper_review::material(row, record.as_document().ok_or(DATA)?)?;
            }
        }
    }
    for field in [
        "paperIdentity",
        "supersedes",
        "addressedComments",
        "planResults",
        "blockedReason",
        "blockedLocator",
    ] {
        if let Some(value) = row.get(field) {
            data[field] = serde_json::to_value(value).map_err(|_| DATA)?;
        }
    }
    data["approvalThreshold"] = json!(community::threshold(row)?);
    Ok(data)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    before: Option<String>,
}
async fn page(c: &Collection<Document>, mut filter: Document, q: Page) -> Result<Value> {
    if let Some(before) = q.before {
        filter.insert("_id", doc! {"$lt":parse_id(&before)?});
    }
    let mut rows: Vec<Document> = c
        .find(filter)
        .projection(doc! {"title":1,"status":1,"pointCount":1})
        .sort(doc! {"_id":-1})
        .limit(PAGE as i64 + 1)
        .await?
        .try_collect()
        .await?;
    let next = pagination::retain_page(&mut rows, PAGE)
        .map(|i| id(&rows[i]))
        .transpose()?;
    Ok(json!({"papers":rows.iter().map(summary).collect::<Result<Vec<_>>>()?, "nextCursor":next}))
}

#[utoipa::path(get,path="/api/v1/papers",operation_id="listAcceptedPapers",params(("before"=Option<String>, Query)),responses((status=200,description="Public paper inventories, newest round first, including submissions awaiting independent review and rounds under adjudication. Each entry reports its current status.")))]
async fn list(State(a): State<App>, Query(q): Query<Page>) -> Result<Json<Value>> {
    Ok(Json(
        page(collection(&a).await?, corrections::public_filter(), q).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/papers/{id}",operation_id="readPaperInventory",params(("id"=String,Path)),security((),("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Public inventory with its current status and all points in source order. Versioned changes requested and superseded inventories remain publicly readable. Withdrawn and moderated inventories are readable only by their submitter. History contains the round creation time (submittedAt), recorded transitions (milestones with status and at), and review totals (supports, objections, and days grouped by UTC date). Missing review evidence is null. Undated receipts contribute only to totals. Reviewer reports, assignments and private feedback are excluded from public reads.")))]
async fn read(State(a): State<App>, h: HeaderMap, Path(raw): Path<String>) -> Result<Json<Value>> {
    let row = collection(&a)
        .await?
        .find_one(doc! {"_id":parse_id(&raw)?})
        .await?
        .ok_or(MISSING)?;
    let public = PUBLIC_STATES.contains(&row.get_str("status").map_err(|_| DATA)?);
    let authenticated = h.contains_key("x-nyxid-identity-token")
        || h.contains_key("cookie")
        || h.contains_key("authorization")
        || h.contains_key("x-chrono-expected-subject");
    let caller = if authenticated {
        match auth::paper_principal(&a, &h, &Method::GET, false).await {
            Ok((issuer, sub, _)) => Some(account_key(&issuer, &sub)),
            Err(e)
                if e.0 == StatusCode::UNAUTHORIZED
                    && !h.contains_key("x-chrono-expected-subject") =>
            {
                None
            }
            Err(e) => return Err(e),
        }
    } else {
        None
    };
    let is_owner = caller
        .as_deref()
        .is_some_and(|v| row.get_str("owner").ok() == Some(v));
    if !public && !is_owner && !corrections::comments_public(&row) {
        return Err(MISSING);
    }
    let mut data = view(&row)?;
    data["history"] = history(&row)?;
    data["isOwner"] = json!(is_owner);
    let status = row.get_str("status").map_err(|_| DATA)?;
    data["canWithdraw"] = json!(
        is_owner
            && revisions::withdrawable(
                Phase::from_stored(status),
                row.contains_key("decisionSlot"),
                row.get_str("decisionWork").ok() == Some("select")
            )
    );
    if row.contains_key("decisionSlot") && status == "changes-requested" {
        data["revisionFindings"] = corrections::revision_findings(&row)?;
    }
    data["canProposeRevision"] = json!(corrections::can_revise(&row));
    data["canComment"] = json!(corrections::comments_public(&row));
    if row.contains_key("decisionSlot") {
        data["contributor"] = json!(corrections::contributor(
            row.get_str("owner").map_err(|_| DATA)?
        ));
    }
    data["canReportConcern"] = json!(match caller.as_deref() {
        Some(key) => community::can_report_concern(&a, &row, key).await?,
        None => false,
    });
    if is_owner
        && matches!(
            row.get_str("status"),
            Ok("changes-requested" | "returned" | "blocked")
        )
    {
        data["feedback"] = json!(row
            .get_array("votes")
            .map_err(|_| DATA)?
            .iter()
            .filter_map(|v| v.as_document()?.get_document("report").ok())
            .collect::<Vec<_>>());
        data["moderationReason"] = json!(row.get_str("reason").ok());
    }
    Ok(Json(data))
}
#[utoipa::path(get,path="/api/v1/account/papers",operation_id="readMyPaperContributions",params(("before"=Option<String>, Query)),security(("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Own submissions, earned paper credits and pending slot limit")))]
async fn mine(State(a): State<App>, h: HeaderMap, Query(q): Query<Page>) -> Result<Json<Value>> {
    let (issuer, sub, _) = auth::paper_principal(&a, &h, &Method::GET, false).await?;
    let key = account_key(&issuer, &sub);
    let c = collection(&a).await?;
    let points = community::credits(c, &key).await?;
    let mut data = page(c, doc! {"owner":&key}, q).await?;
    data["credits"] = json!(points);
    data["pendingLimit"] = json!(community::submission_limit(&a, &key, points).await?);
    data["governance"] = community::account_status(&a, &key).await?;
    Ok(Json(data))
}

// A concurrent winner may have been elected between the admission check and insert.
// Return the saved decision on the first response and on an idempotent replay.
async fn submission_receipt(a: &App, row: &Document) -> Result<Json<Value>> {
    if row.contains_key("decisionSlot")
        && community::REVIEWABLE.contains(&row.get_str("status").map_err(|_| DATA)?)
    {
        let id = row.get_object_id("_id").map_err(|_| DATA)?;
        decision::apply(a, id).await?;
        let saved = collection(a)
            .await?
            .find_one(doc! {"_id":id})
            .await?
            .ok_or(STALE)?;
        return Ok(Json(view(&saved)?));
    }
    Ok(Json(view(row)?))
}

#[utoipa::path(post,path="/api/v1/papers",operation_id="submitPaperInventory",request_body=Inventory,security(("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Frozen inventory and review state"),(status=409,description="Source version already submitted"),(status=429,description="Pending submission limit reached")))]
async fn submit(
    State(a): State<App>,
    h: HeaderMap,
    Json(mut input): Json<Inventory>,
) -> Result<Json<Value>> {
    let (issuer, sub, attribution) = auth::paper_principal(&a, &h, &Method::POST, false).await?;
    let owner = account_key(&issuer, &sub);
    input.paper_identity = source_url(&input.paper_identity)?.to_string();
    if let Some(prior) = input.supersedes.as_mut() {
        *prior = parse_id(prior)?.to_hex();
    }
    input.validate()?;
    let key = auth::sha256(&serde_json::to_string(&input).map_err(|_| BAD)?);
    let c = collection(&a).await?;
    if let Some(existing) = c
        .find_one(doc! {"owner":&owner,"inventoryKey":&key})
        .await?
    {
        return submission_receipt(&a, &existing).await;
    }
    let mut decision_slot = input.source_sha256.clone();
    let mut inherited_authors = Vec::new();
    if let Some(prior) = &input.supersedes {
        let previous = c.find_one(doc!{"_id":parse_id(prior)?, "paperIdentity":&input.paper_identity, "sourceSha256":&input.source_sha256}).await?.ok_or(STALE)?;
        let status = previous.get_str("status").map_err(|_| DATA)?;
        let owner = previous.get_str("owner").ok() == Some(&owner);
        if !revisions::may_revise(
            Phase::from_stored(status),
            previous.contains_key("decisionSlot"),
            owner,
        ) {
            return Err(STALE);
        }
        decision_slot = match revisions::revision_slot(
            decision::owns(&a, &previous).await?,
            previous.get_bool("active").ok() == Some(true),
        ) {
            revisions::RevisionSlot::Closed => return Err(STALE),
            revisions::RevisionSlot::New => {
                auth::sha256(&json!([input.source_sha256, prior]).to_string())
            }
            revisions::RevisionSlot::Continue => previous
                .get_str("decisionSlot")
                .unwrap_or(&input.source_sha256)
                .to_string(),
        };
        inherited_authors = community::authors(c, &previous).await?;
    }
    let comment_authors = corrections::addressed_authors(&a, &input).await?;
    let initial = revisions::new_review(settings::approval_threshold(&a).await?).ok_or(DATA)?;
    let mut row = serialize_to_document(&input).map_err(|_| BAD)?;
    row.extend(
        doc! {"_id":ObjectId::new(),"owner":&owner,"submissionChannel":attribution, "inventoryKey":&key,
        "status":"pending","active":false,"pointCount":input.points.len() as i32,
        "votes":[],"credits":[],"approvals":initial.approvals,"objections":initial.objections},
    );

    row.insert("decisionSlot", &decision_slot);
    row.insert("decisionWork", "admit");
    row.insert("approvalThreshold", initial.threshold);
    let mut authors = publication_policy::paper_version_authors(
        inherited_authors,
        owner.clone(),
        comment_authors.clone(),
    );
    authors.sort();
    authors.dedup();
    row.insert("reviewAuthors", authors);
    if !comment_authors.is_empty() {
        row.insert("commentAuthors", comment_authors);
    }
    // Validate the exact output a reviewer will receive before committing a round.
    view(&row)?;
    let points = community::credits(c, &owner).await?;
    let limit = community::submission_limit(&a, &owner, points).await?;
    if limit == 0 {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "paper_participation_restricted",
        ));
    }
    let occupied = doc! {"sourceSha256":&input.source_sha256,"active":true};
    if decision::winner(&a, &decision_slot).await?.is_some()
        || c.find_one(occupied)
            .projection(doc! {"_id":1})
            .await?
            .is_some()
    {
        return Err(ApiError(StatusCode::CONFLICT, "paper_version_exists"));
    }
    for slot in 0..limit {
        row.insert("slot", slot);
        match c.insert_one(&row).await {
            Ok(_) => {
                summer::tracing::info!(event = "paper_version_submitted", round_id = %id(&row)?,
                    approval_threshold = community::threshold(&row)?, points = input.points.len());
                return submission_receipt(&a, &row).await;
            }
            Err(e) if store::duplicate_key(&e) => {
                if let Some(own) = c
                    .find_one(doc! {"owner":&owner,"inventoryKey":&key})
                    .await?
                {
                    return submission_receipt(&a, &own).await;
                }
                if c.find_one(doc! {"active":true,"sourceSha256":&input.source_sha256})
                    .projection(doc! {"_id":1})
                    .await?
                    .is_some()
                {
                    return Err(ApiError(StatusCode::CONFLICT, "paper_version_exists"));
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(ApiError(
        StatusCode::TOO_MANY_REQUESTS,
        "paper_pending_limit",
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[serde(rename_all = "camelCase")]
struct PointCheck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_digest: Option<String>,
    /// Independent ProblemReviewInput audit of the assigned canonical Lean target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    audit: Option<Value>,
    locator: String,
    faithful: bool,
    /// Independent comparison with existing work and the proposed disposition.
    disposition: Disposition,
    /// Cite the source passage and explain agreement or the specific discrepancy.
    evidence: String,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PaperReport {
    assignment_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    objection_response: Option<String>,
    /// Immutable inventory ID returned by claimIndependentPaperReview.
    paper_id: String,
    /// Independently computed digest. Use null and explain in coverage if the source is inaccessible.
    source_sha256: Option<String>,
    /// True only after checking all sections, including appendices, for omissions.
    complete: bool,
    /// Sections examined and any missing formalization targets.
    coverage: String,
    /// In inventory order. If the actual file digest differs, return an empty list and explain in coverage.
    checks: Vec<PointCheck>,
}
fn approves(report: &PaperReport, row: &Document, reviewer: &str) -> Result<bool> {
    if !checked_text(&report.coverage, 8192)
        || report
            .source_sha256
            .as_deref()
            .is_some_and(|hash| !sha256(hash))
    {
        return Err(BAD);
    }
    if Some(row.get_str("sourceSha256").map_err(|_| DATA)?) != report.source_sha256.as_deref() {
        return if !report.complete && report.checks.is_empty() {
            Ok(false)
        } else {
            Err(BAD)
        };
    }
    let points = row.get_array("points").map_err(|_| DATA)?;
    if points.len() != report.checks.len() {
        return Err(BAD);
    }
    let mut supports = report.complete;
    for (p, check) in points.iter().zip(&report.checks) {
        check.disposition.validate()?;
        if check.disposition.publication.is_some() || check.disposition.proposal.is_some() {
            return Err(BAD);
        }
        let point = p.as_document().ok_or(DATA)?;
        let saved: Disposition = mongodb::bson::deserialize_from_document(
            point.get_document("disposition").map_err(|_| DATA)?.clone(),
        )
        .map_err(|_| DATA)?;
        supports = publication_policy::paper_point_support(
            supports,
            check.faithful,
            saved.kind != DispositionKind::Uncertain,
            saved.kind == check.disposition.kind,
            saved.target == check.disposition.target,
        );
        if check.faithful
            && saved.kind == DispositionKind::Create
            && saved.kind == check.disposition.kind
        {
            publishing::paper_review::check(
                row,
                point,
                reviewer,
                check.source_digest.as_deref(),
                check.target_digest.as_deref(),
                check.audit.as_ref(),
            )?;
        }
        let locator = point.get_str("locator").map_err(|_| DATA)?;
        if locator != check.locator || !checked_text(&check.evidence, 2048) {
            return Err(BAD);
        }
    }
    Ok(supports)
}

fn has_uncertain(row: &Document) -> Result<bool> {
    for p in row.get_array("points").map_err(|_| DATA)? {
        let d = p
            .as_document()
            .ok_or(DATA)?
            .get_document("disposition")
            .map_err(|_| DATA)?;
        if d.get_str("kind").map_err(|_| DATA)? == "uncertain" {
            return Ok(true);
        }
    }
    Ok(false)
}

#[utoipa::path(post,path="/api/v1/papers/{id}/withdraw",operation_id="withdrawPaperRound",params(("id"=String,Path)),security(("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Withdraw before irreversible execution")))]
async fn withdraw(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
) -> Result<Json<Value>> {
    let (issuer, subject, _) = auth::paper_principal(&a, &h, &Method::POST, false).await?;
    let permitted = |versioned| {
        PUBLIC_STATES
            .iter()
            .copied()
            .filter(|state| revisions::withdrawable(Phase::from_stored(state), versioned, false))
            .collect::<Vec<_>>()
    };
    let saved=collection(&a).await?.find_one_and_update(doc!{"_id":parse_id(&raw)?,"owner":account_key(&issuer,&subject),"decisionWork":{"$ne":"select"},"$or":[{"status":{"$in":permitted(true)}},{"status":{"$in":permitted(false)},"decisionSlot":{"$exists":false}}]},
        doc!{"$set":{"status":"withdrawn","active":false,"credits":[]},"$pull":{"tickets":community::cancellable_tickets(mongodb::bson::DateTime::now())},"$push":{"milestones":milestone("withdrawn")}}).return_document(ReturnDocument::After).await?.ok_or(STALE)?;
    Ok(Json(summary(&saved)?))
}
#[derive(OpenApi)]
#[openapi(
    paths(
        list,
        read,
        mine,
        submit,
        withdraw,
        activity::read,
        activity::review,
        settings::read,
        settings::update,
        corrections::list,
        corrections::post_comment,
        corrections::read_comment,
        corrections::versions
    ),
    components(schemas(
        Inventory,
        PaperPoint,
        SourceForm,
        Disposition,
        DispositionKind,
        PaperReport,
        PointCheck,
        settings::ReviewSettings,
        corrections::CommentInput
    ))
)]
pub(crate) struct PaperCatalog;
pub(crate) fn openapi() -> utoipa::openapi::OpenApi {
    PaperCatalog::openapi().merge_from(community::CommunityCatalog::openapi())
}
pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/papers", get(list).post(submit))
        .route("/api/v1/papers/{id}", get(read))
        .route("/api/v1/account/papers", get(mine))
        .route("/api/v1/account/agent-activity", get(activity::read))
        .route(
            "/api/v1/account/agent-activity/{roundId}/review",
            get(activity::review),
        )
        .route("/api/v1/papers/{id}/withdraw", post(withdraw))
        .route(
            "/api/v1/admin/papers/settings",
            get(settings::read).put(settings::update),
        )
        .route(
            "/api/v1/papers/{id}/comments",
            get(corrections::list).post(corrections::post_comment),
        )
        .route("/api/v1/papers/{id}/versions", get(corrections::versions))
        .route(
            "/api/v1/papers/{id}/comments/{commentId}",
            get(corrections::read_comment),
        )
        .merge(community::routes())
        .layer(DefaultBodyLimit::max(1024 * 1024))
}
