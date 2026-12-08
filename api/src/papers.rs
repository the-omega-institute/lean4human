//! Paper inventories are immutable review rounds. An accepted round exposes all its
//! points together. Ballots, visibility and credit change in one MongoDB document.
use super::*;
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
use std::collections::HashSet;
use utoipa::{OpenApi, ToSchema};

const BAD: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_paper_inventory");
const STALE: ApiError = ApiError(StatusCode::CONFLICT, "paper_review_changed");
const DATA: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "invalid_paper_record");
const PAGE: usize = 20;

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
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Inventory {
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
impl Inventory {
    fn validate(&self) -> Result<()> {
        let url = url::Url::parse(&self.source_url).map_err(|_| BAD)?;
        let mut locators = HashSet::new();
        if !checked_text(&self.title, 512)
            || !checked_text(&self.source_url, 2048)
            || url.scheme() != "https"
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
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
        Ok(())
    }
}

async fn collection(a: &App) -> Result<&Collection<Document>> {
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
                unique(doc! {"owner":1,"slot":1}, doc! {"status":"pending"}),
                unique(
                    doc! {"owner":1,"inventoryKey":1},
                    doc! {"inventoryKey":{"$type":"string"}},
                ),
                IndexModel::builder()
                    .keys(doc! {"status":1,"_id":1})
                    .build(),
                IndexModel::builder().keys(doc! {"credits":1}).build(),
            ])
            .await?;
            Ok(c)
        })
        .await
}

struct Participant {
    key: String,
    github: Option<String>,
}
async fn participant(
    a: &App,
    h: &HeaderMap,
    method: Method,
    reviewer: bool,
) -> Result<Participant> {
    let (issuer, subject) = auth::paper_principal(a, h, &method, reviewer).await?;
    let key = account_key(&issuer, &subject);
    let github = a
        .github
        .identity_for(&issuer, &subject)
        .await?
        .map(|bound| bound.github_id);
    if reviewer && github.is_none() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "paper_reviewer_binding_required",
        ));
    }
    Ok(Participant { key, github })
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
fn view(row: &Document) -> Result<Value> {
    let mut data = summary(row)?;
    for field in ["sourceUrl", "sourceSha256", "points"] {
        data[field] = serde_json::to_value(row.get(field).ok_or(DATA)?).map_err(|_| DATA)?;
    }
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

#[utoipa::path(get,path="/api/v1/papers",operation_id="listAcceptedPapers",params(("before"=Option<String>, Query)),responses((status=200,description="Accepted paper inventories, newest first")))]
async fn list(State(a): State<App>, Query(q): Query<Page>) -> Result<Json<Value>> {
    Ok(Json(
        page(collection(&a).await?, doc! {"status":"accepted"}, q).await?,
    ))
}
#[utoipa::path(get,path="/api/v1/papers/{id}",operation_id="readPaperInventory",params(("id"=String,Path)),security((),("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Paper with all points in source order. Unaccepted rounds are visible only to the submitter.")))]
async fn read(State(a): State<App>, h: HeaderMap, Path(raw): Path<String>) -> Result<Json<Value>> {
    let row = collection(&a)
        .await?
        .find_one(doc! {"_id":parse_id(&raw)?})
        .await?
        .ok_or(MISSING)?;
    let mut data;
    if row.get_str("status").ok() != Some("accepted") {
        let (issuer, sub) = auth::paper_principal(&a, &h, &Method::GET, false)
            .await
            .map_err(|err| {
                if err.0 == StatusCode::UNAUTHORIZED {
                    MISSING
                } else {
                    err
                }
            })?;
        if row.get_str("owner").ok() != Some(account_key(&issuer, &sub).as_str()) {
            return Err(MISSING);
        }
        data = view(&row)?;
        if row.get_str("status").ok() != Some("pending") {
            data["feedback"] = json!(row
                .get_array("votes")
                .map_err(|_| DATA)?
                .iter()
                .filter_map(|v| v.as_document()?.get_document("report").ok())
                .collect::<Vec<_>>());
            data["moderationReason"] = json!(row.get_str("reason").ok());
        }
    } else {
        data = view(&row)?;
    }
    Ok(Json(data))
}
fn slots(points: u64) -> i32 {
    if points >= 3 {
        2
    } else {
        1
    }
}
#[utoipa::path(get,path="/api/v1/account/papers",operation_id="readMyPaperContributions",params(("before"=Option<String>, Query)),security(("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Own submissions, earned paper credits and pending slot limit")))]
async fn mine(State(a): State<App>, h: HeaderMap, Query(q): Query<Page>) -> Result<Json<Value>> {
    let (issuer, sub) = auth::paper_principal(&a, &h, &Method::GET, false).await?;
    let key = account_key(&issuer, &sub);
    let c = collection(&a).await?;
    let points = c.count_documents(doc! {"credits":&key}).await?;
    let mut data = page(c, doc! {"owner":key}, q).await?;
    data["credits"] = json!(points);
    data["pendingLimit"] = json!(slots(points));
    Ok(Json(data))
}

#[utoipa::path(post,path="/api/v1/papers",operation_id="submitPaperInventory",request_body=Inventory,security(("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Frozen inventory and review state"),(status=409,description="Source version already submitted"),(status=429,description="Pending submission limit reached")))]
async fn submit(
    State(a): State<App>,
    h: HeaderMap,
    Json(input): Json<Inventory>,
) -> Result<Json<Value>> {
    let who = participant(&a, &h, Method::POST, false).await?;
    input.validate()?;
    let key = auth::sha256(&serde_json::to_string(&input).map_err(|_| BAD)?);
    let c = collection(&a).await?;
    let mut row = serialize_to_document(&input).map_err(|_| BAD)?;
    row.extend(
        doc! {"_id":ObjectId::new(),"owner":&who.key,"ownerGitHub":who.github, "inventoryKey":&key,
        "status":"pending","active":true,"pointCount":input.points.len() as i32,
        "votes":[],"credits":[],"approvals":0,"objections":0},
    );
    let points = c.count_documents(doc! {"credits":&who.key}).await?;
    for slot in 0..slots(points) {
        row.insert("slot", slot);
        match c.insert_one(&row).await {
            Ok(_) => return Ok(Json(view(&row)?)),
            Err(e) if store::duplicate_key(&e) => {
                if let Some(own) = c
                    .find_one(doc! {"owner":&who.key,"inventoryKey":&key})
                    .await?
                {
                    return Ok(Json(view(&own)?));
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

fn eligible(who: &Participant) -> Result<Document> {
    let github = who.github.as_deref().ok_or(DENIED)?;
    Ok(
        doc! {"status":"pending","owner":{"$ne":&who.key},"ownerGitHub":{"$ne":github},
        "votes.account":{"$ne":&who.key},"votes.github":{"$ne":github}},
    )
}
async fn next(c: &Collection<Document>, who: &Participant) -> Result<Option<Document>> {
    Ok(c.find_one(eligible(who)?).sort(doc! {"_id":1}).await?)
}
#[utoipa::path(get,path="/api/v1/papers/review-task",operation_id="getIndependentPaperReview",security(("NyxIDProxy"=[])),responses((status=200,description="Oldest eligible immutable inventory or null. Read the original independently, check every locator and check the whole paper for omissions.")))]
async fn task(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>> {
    let who = participant(&a, &h, Method::GET, true).await?;
    Ok(Json(
        json!({"paper":next(collection(&a).await?, &who).await?.as_ref().map(view).transpose()?}),
    ))
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct PointCheck {
    locator: String,
    faithful: bool,
    /// Cite the source passage and explain agreement or the specific discrepancy.
    evidence: String,
}
#[derive(Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PaperReport {
    /// Immutable inventory ID returned by getIndependentPaperReview.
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
fn approves(report: &PaperReport, row: &Document) -> Result<bool> {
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
    for (p, check) in points.iter().zip(&report.checks) {
        let locator = p
            .as_document()
            .and_then(|p| p.get_str("locator").ok())
            .ok_or(DATA)?;
        if locator != check.locator || !checked_text(&check.evidence, 2048) {
            return Err(BAD);
        }
    }
    Ok(report.complete && report.checks.iter().all(|p| p.faithful))
}

#[utoipa::path(post,path="/api/v1/papers/reviews",operation_id="reviewPaperInventory",request_body=PaperReport,security(("NyxIDProxy"=[])),responses((status=200,description="Ballot recorded"),(status=409,description="Assignment changed or a different ballot was already recorded")))]
async fn review(
    State(a): State<App>,
    h: HeaderMap,
    Json(report): Json<PaperReport>,
) -> Result<Json<Value>> {
    let who = participant(&a, &h, Method::POST, true).await?;
    record(collection(&a).await?, &who, report).await
}
async fn record(
    c: &Collection<Document>,
    who: &Participant,
    report: PaperReport,
) -> Result<Json<Value>> {
    let oid = parse_id(&report.paper_id)?;
    let report_doc = serialize_to_document(&report).map_err(|_| BAD)?;
    // At most five distinct ballots can change a pending round before a majority of three.
    for _ in 0..=5 {
        let Some(row) = next(c, who)
            .await?
            .filter(|r| r.get_object_id("_id").ok() == Some(oid))
        else {
            // A simultaneous identical request may already have consumed the assignment.
            let prior = c
                .find_one(doc! {"_id":oid,"votes.account":&who.key})
                .projection(doc! {"votes":{"$elemMatch":{"account":&who.key}}})
                .await?
                .ok_or(STALE)?;
            let saved = prior
                .get_array("votes")
                .ok()
                .and_then(|v| v.first())
                .and_then(|v| v.as_document())
                .and_then(|v| v.get_document("report").ok());
            return if saved == Some(&report_doc) {
                Ok(Json(json!({"recorded": true})))
            } else {
                Err(STALE)
            };
        };
        let yes = approves(&report, &row)?;
        let approvals = row.get_i32("approvals").map_err(|_| DATA)?;
        let objections = row.get_i32("objections").map_err(|_| DATA)?;
        let decision = publication_policy::paper_decision(
            (approvals + i32::from(yes)) as usize,
            (objections + i32::from(!yes)) as usize,
        );
        let mut set = doc! {};
        use publication_policy::PaperDecision;
        match decision {
            PaperDecision::Accepted => {
                let mut credits = vec![row.get_str("owner").map_err(|_| DATA)?, who.key.as_str()];
                for ballot in row.get_array("votes").map_err(|_| DATA)? {
                    credits.push(
                        ballot
                            .as_document()
                            .ok_or(DATA)?
                            .get_str("account")
                            .map_err(|_| DATA)?,
                    );
                }
                set.extend(doc! {"status":"accepted","credits":credits});
            }
            PaperDecision::ChangesRequested => {
                set.extend(doc! {"status":"changes-requested","active":false});
            }
            PaperDecision::Pending => {}
        }
        let mut filter = eligible(who)?;
        filter.extend(doc! {"_id":oid,"approvals":approvals,"objections":objections});
        let field = if yes { "approvals" } else { "objections" };
        let update = doc! {"$set":set, "$inc":{field:1},"$push":{"votes":{"account":&who.key,
        "github":who.github.as_deref(), "report":&report_doc}}};
        if c.update_one(filter, update).await?.matched_count == 1 {
            return Ok(Json(json!({"recorded":true})));
        }
    }
    Err(STALE)
}
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Moderation {
    reason: String,
}
#[utoipa::path(post,path="/api/v1/admin/papers/{id}/return",operation_id="returnPaperForCorrection",params(("id"=String,Path)),request_body=Moderation,security(("BrowserSession"=[]),("NyxIDProxy"=[], "NyxIDDelegation"=[]),("NyxIDProxy"=[], "NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),responses((status=200,description="Withdraw the inventory and its credits with a recorded reason")))]
async fn moderate(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Json(input): Json<Moderation>,
) -> Result<Json<Value>> {
    let actor = auth::publisher(&a, &h, Method::POST, &permissions::MODERATE_PAPERS).await?;
    if !checked_text(&input.reason, 2048) {
        return Err(BAD);
    }
    let row = collection(&a).await?.find_one_and_update(doc!{"_id":parse_id(&raw)?,"active":true},
        doc!{"$set":{"status":"returned","active":false,"credits":[],"reason":input.reason,"moderatedBy":actor.subject}})
        .return_document(ReturnDocument::After).await?.ok_or(STALE)?;
    Ok(Json(summary(&row)?))
}

#[derive(OpenApi)]
#[openapi(
    paths(list, read, mine, submit, task, review, moderate),
    components(schemas(Inventory, PaperPoint, SourceForm, PaperReport, PointCheck, Moderation))
)]
pub(crate) struct PaperCatalog;
pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/papers", get(list).post(submit))
        .route("/api/v1/papers/{id}", get(read))
        .route("/api/v1/account/papers", get(mine))
        .route("/api/v1/papers/review-task", get(task))
        .route("/api/v1/papers/reviews", post(review))
        .route("/api/v1/admin/papers/{id}/return", post(moderate))
        .layer(DefaultBodyLimit::max(1024 * 1024))
}
