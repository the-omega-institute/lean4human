//! One review per site, registry, repository and merged paper. No publication credentials here.
use super::*;
use crate::repository_policy as rules;
use axum::{
    body::Bytes,
    extract::{Path, Query},
    response::{IntoResponse, Response},
};
use mongodb::{options::ReturnDocument, IndexModel};

pub(super) const REVIEWS: &str = "publicationReviews";
const CHANGED: ApiError = ApiError(StatusCode::CONFLICT, "publication_review_changed");
const BAD_INPUT: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_publication_review");
const LEASE: i64 = 30 * 60 * 1000;

// verus-boundary 7861385cdb93e3f1c1660e7aa12874522535f541bf179e87b03fe8f8c0f35530 Register the authenticated review and file paths on the Axum router.
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/admin/publication-reviews", get(list))
        .route(
            "/api/v1/admin/publication-reviews/{id}",
            get(read).post(update),
        )
        .route("/api/v1/admin/publication-reviews/{id}/pdf", get(pdf))
        .route("/api/v1/admin/publication-reviews/{id}/tex", get(tex))
}

// verus-boundary 968abb226fe9e4da8b4e89e8febe5535cc96f50bc4d816ef9b092c586aea1f86 Install the MongoDB query indexes at the same boundary as the submission journal.
pub(super) async fn indexes(app: &App) -> Result<()> {
    app.store
        .durable_collection(REVIEWS)
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"origin":1,"service":1,"status":1,"_id":1})
                .build(),
            IndexModel::builder()
                .keys(doc! {"origin":1,"service":1,"repository":1,"createdAt":-1})
                .build(),
            IndexModel::builder().keys(doc! {"edition":1}).build(),
        ])
        .await?;
    Ok(())
}

// verus-boundary c466da0b61b32190affb453d1bb371794f6a570b370ab9a21f488b57e32d9fbc Encode configured site and RDM service in the MongoDB query predicate.
fn scope(app: &App) -> Result<Document> {
    Ok(
        doc! {"origin":site(app)?,"service":app.zenodo.as_ref().map(|v|v.origin.as_str()).unwrap_or("")},
    )
}

// verus-boundary f83beee61a9776ab1c98447ee15e48ddf654e503a54c719ee96a38538b327ae4 Hash the immutable GitHub coordinates and configured registry as the inbox document key.
fn identity(app: &App, w: &Value) -> Result<String> {
    Ok(rdm::digest(&json!([
        site(app)?,
        app.zenodo.as_ref().map(|v| &v.origin),
        w["repository"],
        w["repository_id"],
        w["commit"]
    ])))
}

// verus-boundary ff95060894a952d782a5a8910d8ede732192befb10d1353a4739b6525c234390 Reopen the scoped MongoDB mandate using archive_authorized and current_revision.
pub(super) async fn mandate(app: &App, r: &Receipt) -> Result<()> {
    if let Some(revision) = r.consent_revision {
        if !crate::research_consent::archive_authorized(app, &r.approval.account, revision).await? {
            return Err(DENIED);
        }
    } else if r.approval.work.get("github_pull").is_none()
        && r.representative.is_none()
        && crate::research_consent::current_revision(app, &r.approval.account).await? > 0
    {
        return Err(DENIED);
    }
    Ok(())
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Review {
    #[serde(rename = "_id")]
    id: String,
    #[serde(skip_serializing)]
    edition: String,
    #[serde(skip_serializing)]
    account: String,
    #[serde(skip_serializing)]
    batch: String,
    #[serde(skip_serializing)]
    owner: Option<String>,
    #[serde(skip_serializing)]
    rights: Option<String>,
    problem: String,
    repository: String,
    commit: String,
    title: String,
    version: i64,
    status: String,
    revision: i64,
    created_at: i64,
    updated_at: i64,
    lease_until: Option<i64>,
    reason: Option<String>,
    pull_request: Option<String>,
    doi: Option<String>,
    #[serde(skip_serializing)]
    previous: Option<Value>,
    #[serde(skip_serializing)]
    history: Vec<Value>,
}

impl Review {
    // verus-boundary 27612889bcc2e90f38690924ff1669ac3cf93120976a1f24bb75f6c4b63b5a97 Project private BSON onto queue JSON and compare the lease timestamp with the local clock.
    fn summary(&self, actor: &str) -> Value {
        let mut data = json!(self);
        data["id"] = data["_id"].take();
        data.as_object_mut().unwrap().remove("_id");
        data["previous"] = json!(self.previous);
        data["claimedByMe"] = json!(
            self.owner.as_deref() == Some(actor)
                && self.lease_until.unwrap_or(0) > DateTime::now().timestamp_millis()
        );
        data
    }

    // verus-boundary 1886284162622b0dee5915ceec87de9f45756a8fb89863c9c0240c370982f553 Reload and validate the sealed receipt at its edition key.
    async fn material(&self, app: &App) -> Result<(Receipt, bool)> {
        let (r, enabled) = receipt(app, &self.edition, &self.account).await?;
        if identity(app, &r.approval.work)? != self.id {
            return Err(CHANGED);
        }
        r.validate(app)?;
        Ok((r, enabled))
    }

    // verus-boundary 72495366ad1be515026eb5ec942f522c57b225d0c48c313dca832a591a9c0723 Project immutable materials, GitHub links, authority and history to the administrator response.
    async fn detail(&self, app: &App, actor: &str) -> Result<Json<Value>> {
        let (r, enabled) = self.material(app).await?;
        let w = &r.approval.work;
        let github = w.get("github_pull").is_some();
        let mut output = self.summary(actor);
        let rights = if enabled
            && !matches!(
                self.status.as_str(),
                "rejected" | "returned" | "superseded" | "verified" | "revoked"
            ) {
            right(app, &self.edition, &r).await.ok()
        } else {
            None
        };
        let url = format!("https://github.com/{}", self.repository);
        let release = format!("{url}/releases/download/solution-paper-{}", self.commit);
        output["work"] = w.clone();
        output["pdfUrl"] = json!(format!("{release}/paper.pdf"));
        output["sourceUrl"] = json!(format!("{release}/source.zip"));
        output["texUrl"] = json!(format!("{url}/blob/{}/paper/note.tex", self.commit));
        output["history"] = json!(self.history);
        output["previous"] = json!(self.previous);
        output["rightsReady"] = json!(rights.is_some());
        output["rightsSource"] = json!(if github {
            "github"
        } else if r.consent_revision.is_some() {
            "standing"
        } else {
            "edition"
        });
        output["consentRevision"] = json!(r.consent_revision);
        output["evidence"] = json!(rights.or_else(|| self.rights.clone()));
        if !github {
            output["submitterRef"] = json!(self.account.get(..12));
        }
        output["uploader"] = json!(r.approval.uploader);
        Ok(Json(output))
    }
}

// verus-boundary 8b5e2390aaa6f50d1c6b4e6403b6495702e2227d747c8f3d9a5a31bed44d0280 Upsert one receipt-bound MongoDB review and read back an exact concurrent insertion.
pub(super) async fn admit(
    app: &App,
    b: &Submission,
    id: &str,
    r: &Receipt,
    enabled: bool,
) -> Result<()> {
    let a = &r.approval;
    let w = &a.work;
    let key = identity(app, w)?;
    let now = DateTime::now().timestamp_millis();
    let repo = w["repository"].as_str().ok_or(INVALID)?;
    let commit = w["commit"].as_str().ok_or(INVALID)?;
    let reviews = app.store.durable_collection(REVIEWS);
    let mut earlier = scope(app)?;
    earlier.extend(doc! {"repository":repo,"commit":{"$ne":commit}});
    let previous=reviews.find_one(earlier).sort(doc!{"createdAt":-1}).projection(doc!{"_id":1,"commit":1}).await?
        .map(|d|doc!{"id":d.get_str("_id").unwrap_or_default(),"commit":d.get_str("commit").unwrap_or_default()});
    let mut selector = scope(app)?;
    selector.extend(doc! {"_id":&key,"edition":id,"batch":&b.id});
    let row = doc! {"repository":repo,"commit":commit,"problem":w["problem"].as_str().ok_or(INVALID)?,
    "pull":w["github_pull"].as_i64(),"account":&b.account,"title":w["title"].as_str().ok_or(INVALID)?,"previous":previous,
    "pdf":w["pdf"]["sha256"].as_str().ok_or(INVALID)?,"source":w["source"]["sha256"].as_str().ok_or(INVALID)?,
    "version":w["current_version"].as_i64().ok_or(INVALID)?,"status":if enabled{"pending"}else{"revoked"},
    "revision":1i64,"createdAt":now,"updatedAt":now,"history":[]};
    match reviews
        .update_one(selector.clone(), doc! {"$setOnInsert":row})
        .upsert(true)
        .await
    {
        Err(e) if store::duplicate_key(&e) => {
            if reviews.find_one(selector).await?.is_none() {
                return Err(CHANGED);
            }
        }
        Err(e) => return Err(e.into()),
        _ => {}
    }
    if !enabled {
        revoke(app, id).await?;
    }
    Ok(())
}

// verus-boundary c8b8b2f0f375de2d2bf143aa2ccf311ec1b6268464666990508f75be18632ca7 Restrict invalidation to earlier GitHub paper commits in this service.
pub(crate) async fn supersede(app: &App, repo: &str, commit: &str) -> Result<()> {
    if app.zenodo.is_none() {
        return Ok(());
    }
    let mut filter = scope(app)?;
    filter.extend(doc!{"repository":repo,"commit":{"$ne":commit},"status":{"$in":["pending","needs_evidence","claimed","approved","publishing"]}});
    stop(app, filter, "superseded").await
}

// verus-boundary 4981e5d2f997c2be7a9c83c051cbc888bf86ae20353148b0a68b161e62a21366 Conditionally clear the lease and bump matching review revisions in MongoDB.
async fn stop(app: &App, filter: Document, status: &str) -> Result<()> {
    let now = DateTime::now().timestamp_millis();
    app.store.durable_collection(REVIEWS).update_many(filter,
        doc!{"$set":{"status":status,"updatedAt":now},"$unset":{"leaseUntil":"","owner":""},"$inc":{"revision":1i64}}).await?;
    Ok(())
}

// verus-boundary 8e24ea16780e1059b1abcd6be22f02f85bffa2059790645dd7ae933f733b2193 Project the withdrawal onto unfinished MongoDB reviews for this site and receipt.
pub(super) async fn revoke(app: &App, id: &str) -> Result<()> {
    stop(app,doc!{"origin":site(app)?,"edition":id,"status":{"$nin":["verified","revoked","uncertain"]}},"revoked").await
}

// verus-boundary 343588d0cd3ea0917a1587dd379ab0a1aa179a9270c91f695614132f023d1522 Read only the status of the exact public repository commit and file hashes.
pub(crate) async fn public_status(
    app: &App,
    repo: &str,
    commit: &str,
    pdf_digest: &str,
    source: &str,
) -> Result<Option<String>> {
    let mut filter = scope(app)?;
    filter.extend(doc! {"repository":repo,"commit":commit,"pdf":pdf_digest,"source":source});
    let row = app
        .store
        .durable_collection(REVIEWS)
        .find_one(filter)
        .projection(doc! {"status":1})
        .await?;
    Ok(row.and_then(|r| {
        r.get_str("status")
            .ok()
            .filter(|s| *s != "verified")
            .map(str::to_owned)
    }))
}

#[derive(Debug, PartialEq)]
enum Instruction {
    Authorized(String),
    Withdrawn,
    Missing,
}

// verus-boundary 6d12e4d33a04f93b8fc3d0cca473335f35211684e308cc69cc95e6a87c147795 Decode original GitHub instruction lines and apply github_delegation to authenticated author and head facts.
fn instruction(w: &Value, comments: &[Value]) -> Instruction {
    let mut approval = None;
    let mut withdrawn = false;
    for comment in comments {
        let author = comment["user"]["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .map(|id| id.to_string());
        if author.as_deref().is_none_or(|a| w["github_submitter"] != a) {
            continue;
        }
        let Some(body) = comment["body"].as_str() else {
            continue;
        };
        let mut lines = body.trim_end().lines();
        let Some(first) = lines.next() else { continue };
        let tail = lines.collect::<Vec<_>>();
        if !tail.is_empty()
            && !(tail.len() == 4
                && tail[0].is_empty()
                && tail[1].starts_with("<!-- chrono-agent:v6 event=")
                && tail[2].starts_with("**Agent** ")
                && tail[3].starts_with("<!-- /chrono-agent:v6 event="))
        {
            continue;
        }
        if first == "/lean4human withdraw-doi" {
            withdrawn = true;
            continue;
        }
        let fields = first.split(' ').collect::<Vec<_>>();
        let ["/lean4human", "authorize-doi", head, digest] = fields.as_slice() else {
            continue;
        };
        if rules::github_delegation(
            w["repository_id"].is_string(),
            w["github_pull"].as_u64().is_some_and(|v| v > 0),
            author.is_some(),
            w["github_head"] == *head && head.len() == 40 && proofs::sha(head),
            proofs::evidence_id(proofs::EvidenceId::Digest, digest),
            withdrawn,
        ) {
            if approval.as_ref().is_some_and(|v| v != digest) {
                return Instruction::Missing;
            }
            approval = Some(digest.to_string());
        }
    }
    if withdrawn {
        Instruction::Withdrawn
    } else if let Some(evidence) = approval {
        Instruction::Authorized(evidence)
    } else {
        Instruction::Missing
    }
}

// verus-boundary d2571e534c41f9f5c0c8b9d7451f4813d83219a3cd096d61e86040c6f5ec67c2 Bind the archive evidence to the account mandate or original GitHub comment and persist observed withdrawals.
async fn right(app: &App, id: &str, r: &Receipt) -> Result<String> {
    let w = &r.approval.work;
    if w.get("github_pull").is_none() {
        mandate(app, r).await?;
        return Ok(r.approval.evidence.clone());
    }
    let comments = solution_paper::instructions(app, w).await?;
    match instruction(w, &comments) {
        Instruction::Authorized(e) => Ok(e),
        Instruction::Missing => Err(DENIED),
        Instruction::Withdrawn => {
            app.store
                .durable_collection(EDITIONS)
                .update_one(doc! {"_id":id}, doc! {"$set":{"revoked":true}})
                .await?;
            revoke(app, id).await?;
            Err(DENIED)
        }
    }
}

// verus-boundary 815503445a9da073f936b6092ea14619b3444ac817b3c5af376db099e116e172 Resolve the opaque review ID only inside the configured site and service.
async fn load(app: &App, id: &str) -> Result<Review> {
    let mut filter = scope(app)?;
    filter.insert("_id", id);
    app.store
        .durable_collection(REVIEWS)
        .clone_with_type::<Review>()
        .find_one(filter)
        .await?
        .ok_or(MISSING)
}

struct Reviewer {
    subject: String,
    actor: String,
    disclosure: Option<String>,
}

// verus-boundary 3d70bec0738ef932528dff311099052033be5a440c35e2355b4b20075f6eac32 Verify NyxID delegation, administrator membership and Casbin permissions before publication_reviewer and private disclosure storage.
async fn reviewer(app: &App, h: &HeaderMap, method: Method) -> Result<Reviewer> {
    let org = app.organization_id.as_deref().ok_or(MISSING)?;
    let agent = auth::proxy_request(h);
    let (subject, granted) = if agent {
        let sub = auth::monitoring_administrator(app, h, org).await?;
        let granted = permissions::allowed(
            app,
            org,
            permissions::Principal::AgentRole("admin"),
            &permissions::REVIEW_PUBLICATIONS,
            None,
        )
        .await?;
        (sub, granted)
    } else {
        let (_, actor) = permissions::administrator(app, h, &method).await?;
        if !h.contains_key("x-chrono-expected-subject")
            || h.get_all("sec-fetch-site")
                .iter()
                .any(|v| v != "same-origin" && v != "none")
            || (h.contains_key("origin") && app.browser.as_ref().ok_or(DENIED)?.origin(h).is_err())
        {
            return Err(DENIED);
        }
        auth::expected_subject(h, Some(&actor.user.subject), false, true)?;
        (actor.user.subject, false)
    };
    if !rules::publication_reviewer(true, agent, granted) {
        return Err(DENIED);
    }
    let disclosure = if agent && method == Method::POST {
        let issuer = auth::Actor::verified_account_registration_issuer(app).await?;
        agent_disclosures::authenticated(app, h, issuer, &subject).await?;
        Some(
            h.get("x-l4h-internal-disclosure")
                .ok_or(DENIED)?
                .to_str()
                .map_err(|_| DENIED)?
                .to_owned(),
        )
    } else {
        None
    };
    let channel = if agent { "agent" } else { "browser" };
    Ok(Reviewer {
        actor: format!("{channel}:{subject}"),
        subject,
        disclosure,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Search {
    status: Option<String>,
    problem: Option<String>,
    before: Option<String>,
    edition: Option<String>,
}

#[utoipa::path(get,path="/api/v1/admin/publication-reviews",operation_id="listPublicationReviews",
    security(("NyxIDProxy"=[],"NyxIDDelegation"=[]),("BrowserSession"=[])),
    params(("status"=Option<String>,Query),("problem"=Option<String>,Query),("before"=Option<String>,Query),("edition"=Option<String>,Query)),
    responses((status=200,description="Site and registry scoped reviews with nextCursor"),(status=403,description="Administrator and explicit agent grant required")))]
// verus-boundary 8d017d6405142f885f713cd799533581fda80e8817337fb019684b357adc6e81 Apply bounded cursor pagination to the scoped MongoDB inbox and return queue projections.
pub(crate) async fn list(
    State(app): State<App>,
    h: HeaderMap,
    Query(q): Query<Search>,
) -> Result<Json<Value>> {
    let who = reviewer(&app, &h, Method::GET).await?;
    let mut filter = scope(&app)?;
    if let Some(s) = q.status {
        filter.insert("status", s);
    }
    if let Some(p) = q.problem {
        filter.insert("problem", p);
    }
    if let Some(c) = q.before {
        filter.insert("_id", doc! {"$gt":c});
    }
    match q.edition.as_deref() {
        None => {}
        Some("first") => {
            filter.extend(doc! {"version":1i64,"previous":null});
        }
        Some("revision") => {
            filter.extend(doc! {"$or":[{"version":{"$gt":1i64}},{"previous":{"$ne":null}}]});
        }
        _ => return Err(BAD_INPUT),
    }
    let mut rows = app
        .store
        .durable_collection(REVIEWS)
        .clone_with_type::<Review>()
        .find(filter)
        .sort(doc! {"_id":1})
        .limit(31)
        .await?;
    let mut items = Vec::new();
    let mut cursor = Value::Null;
    while let Some(row) = rows.try_next().await? {
        if items.len() == 30 {
            cursor = items
                .last()
                .map(|v: &Value| v["id"].clone())
                .ok_or(CHANGED)?;
            break;
        }
        items.push(row.summary(&who.actor))
    }
    Ok(Json(
        json!({"subject":who.subject,"items":items,"nextCursor":cursor}),
    ))
}

#[utoipa::path(get,path="/api/v1/admin/publication-reviews/{id}",operation_id="readPublicationReview",
    security(("NyxIDProxy"=[],"NyxIDDelegation"=[]),("BrowserSession"=[])),params(("id"=String,Path)),
    responses((status=200,description="Bound release, private review history and current rights evidence")))]
// verus-boundary 2440ee3bae9915998388c42e4c4d5730a158134106f66539ddc53e713e72ee26 Authenticate the request and return one private review detail.
pub(crate) async fn read(
    State(app): State<App>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>> {
    let who = reviewer(&app, &h, Method::GET).await?;
    load(&app, &id).await?.detail(&app, &who.actor).await
}

// verus-boundary c9c78744f75b56f306727c2401b5d93f609866fed0dd554080992fc5db28f24e Read the verified originals and emit a private no-store binary HTTP response.
async fn file(app: &App, h: &HeaderMap, id: &str, manuscript: bool) -> Result<Response> {
    reviewer(app, h, Method::GET).await?;
    let review = load(app, id).await?;
    let (r, _) = review.material(app).await?;
    let (pdf_bytes, _, tex_bytes) =
        solution_paper::review_files(app, &r.approval.work, &review.account).await?;
    let (mime, body): (&str, Bytes) = if manuscript {
        ("application/pdf", pdf_bytes)
    } else {
        ("text/plain; charset=utf-8", tex_bytes)
    };
    Ok((
        [
            ("content-type", mime),
            ("cache-control", "private, no-store"),
            ("x-content-type-options", "nosniff"),
        ],
        body,
    )
        .into_response())
}

#[utoipa::path(get,path="/api/v1/admin/publication-reviews/{id}/pdf",operation_id="readPublicationReviewPdf",
    security(("NyxIDProxy"=[],"NyxIDDelegation"=[]),("BrowserSession"=[])),params(("id"=String,Path)),
    responses((status=200,description="Verified PDF bytes",content_type="application/pdf")))]
// verus-boundary 87f611f52bae30a059944478529750e44cd1e9d7461861c0a6557b9ee9e4b1cb Forward the authenticated PDF request to the verified file reader.
pub(crate) async fn pdf(
    State(app): State<App>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    file(&app, &h, &id, true).await
}

#[utoipa::path(get,path="/api/v1/admin/publication-reviews/{id}/tex",operation_id="readPublicationReviewTex",
    security(("NyxIDProxy"=[],"NyxIDDelegation"=[]),("BrowserSession"=[])),params(("id"=String,Path)),
    responses((status=200,description="Verified manuscript source",content_type="text/plain")))]
// verus-boundary 8a557791d3a63f36f7d8802e891a057946b4d473c581e2f3337843ca10adf5ad Forward the authenticated source request to the verified file reader.
pub(crate) async fn tex(
    State(app): State<App>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response> {
    file(&app, &h, &id, false).await
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct ReviewDecision {
    revision: i64,
    request_id: String,
    /// claim, release, return, hold, reject, approve or cancel.
    action: String,
    reason: Option<String>,
    evidence: Option<String>,
    rights_verified: Option<bool>,
    pull_request: Option<String>,
}

impl ReviewDecision {
    // verus-boundary 109b5f92354078d09bafc08c314bd96a1423d82a88f3fc25761f314b7950daaa Decode the request UUID, evidence and pull URL, and supply lease and action facts to review_transition.
    fn transition(&self, row: &Review, actor: &str, now: i64) -> Result<&'static str> {
        let action = self.action.as_str();
        if !uuid::Uuid::parse_str(&self.request_id)
            .is_ok_and(|u| u.get_version_num() == 4 && u.to_string() == self.request_id)
            || [&self.reason, &self.evidence]
                .into_iter()
                .flatten()
                .any(|s| s.trim().is_empty() || s.chars().count() > 2000)
            || (matches!(action, "hold" | "reject" | "return" | "cancel") && self.reason.is_none())
            || (action == "approve"
                && (self.evidence.is_none() || self.rights_verified != Some(true)))
        {
            return Err(BAD_INPUT);
        }
        if let Some(pr) = &self.pull_request {
            if action != "return"
                || !pr
                    .strip_prefix(&format!("https://github.com/{}/pull/", row.repository))
                    .is_some_and(|s| s.parse::<u64>().is_ok_and(|v| v > 0 && v.to_string() == s))
            {
                return Err(BAD_INPUT);
            }
        }
        let claimed = row.status == "claimed";
        let live = claimed && row.lease_until.unwrap_or_default() > now;
        if !rules::review_transition(
            self.revision == row.revision,
            action == "claim",
            matches!(row.status.as_str(), "pending" | "needs_evidence") || (claimed && !live),
            matches!(action, "release" | "return" | "hold" | "reject" | "approve"),
            live && row.owner.as_deref() == Some(actor),
            action == "cancel",
            matches!(row.status.as_str(), "approved" | "publishing"),
            action == "return" && self.pull_request.is_some(),
            row.status == "returned",
        ) {
            return Err(CHANGED);
        }
        Ok(match action {
            "claim" => "claimed",
            "release" => "pending",
            "hold" => "needs_evidence",
            "reject" => "rejected",
            "return" => "returned",
            "approve" => "approved",
            "cancel" => "revoked",
            _ => return Err(BAD_INPUT),
        })
    }
}

// verus-boundary 33c241fcd91415861b1148642268abac6946cf7645659fa92493b6ed18def3e4 Mark the exact unfinished batch runnable and signal the existing worker.
async fn queue(app: &App, batch: &str, edition: &str) -> Result<()> {
    let res=app.store.durable_collection(BATCHES)
        .update_one(doc!{"_id":batch,"origin":site(app)?,"platform":REVIEWED,"editions":edition,"done":{"$ne":true}},
         doc!{"$set":{"queued":true}}).await?;
    if res.matched_count == 1 {
        app.zenodo_wakeup.notify_one();
    }
    Ok(())
}

// verus-boundary c04463b9e26a2ee1f4149ab298e981c3d1f123bdf8be07c4aa6749165ca9924a Validate original files and evidence and atomically persist review_transition with its idempotent action receipt.
async fn decide(
    app: &App,
    row: Review,
    who: &Reviewer,
    command: ReviewDecision,
) -> Result<Json<Value>> {
    let digest = rdm::digest(&json!([who.actor, command]));
    if let Some(previous) = row
        .history
        .iter()
        .find(|h| h["requestId"] == command.request_id)
    {
        if previous["digest"] != digest {
            return Err(CHANGED);
        }
        if command.action == "approve" && row.status == "approved" {
            queue(app, &row.batch, &row.edition).await?;
        }
        let mut response = row.detail(app, &who.actor).await?;
        response["receipt"] = previous.clone();
        return Ok(response);
    }
    let mut now = DateTime::now().timestamp_millis();
    let next = command.transition(&row, &who.actor, now)?;
    let mut set = doc! {"status":next,"owner":null,"leaseUntil":null,"reason":&command.reason,"pullRequest":&command.pull_request};
    if next == "approved" {
        let (r, enabled) = row.material(app).await?;
        if !enabled {
            return Err(CHANGED);
        }
        let w = &r.approval.work;
        solution_paper::originals(app, w, &row.account)
            .await
            .map_err(|_| CHANGED)?;
        let rights = right(app, &row.edition, &r).await?;
        if ledger::lineage(app, w).await?["version"] != row.version {
            return Err(CHANGED);
        }
        set.insert("rights", &rights);
        set.insert(
            "approval",
            rdm::digest(&json!([row.id, row.edition, row.batch, rights, digest])),
        );
        now = DateTime::now().timestamp_millis();
        command.transition(&row, &who.actor, now)?;
    }
    if next == "claimed" {
        set.insert("owner", &who.actor);
        set.insert("leaseUntil", now + LEASE);
    }
    set.insert("updatedAt", now);
    let event = doc! {"action":&command.action,"requestId":&command.request_id,"digest":&digest,"actor":&who.actor,
    "reason":&command.reason,"pullRequest":&command.pull_request,"at":now,"revision":row.revision+1,
    "evidence":&command.evidence,"rightsVerified":command.rights_verified,"disclosure":&who.disclosure};
    let mut filter = scope(app)?;
    filter.extend(
        doc! {"_id":&row.id,"revision":row.revision,"edition":&row.edition,"status":&row.status},
    );
    if row.status == "claimed" && command.action != "claim" {
        filter.insert("leaseUntil", doc! {"$gt":now});
    }
    let saved = app
        .store
        .durable_collection(REVIEWS)
        .clone_with_type::<Review>()
        .find_one_and_update(
            filter,
            doc! {"$set":set,"$inc":{"revision":1i64},"$push":{"history":event}},
        )
        .return_document(ReturnDocument::After)
        .await?;
    let result = if let Some(saved) = saved {
        saved
    } else {
        let latest = load(app, &row.id).await?;
        if !latest
            .history
            .iter()
            .any(|h| h["requestId"] == command.request_id && h["digest"] == digest)
        {
            return Err(CHANGED);
        }
        latest
    };
    if result.status == "approved" {
        queue(app, &row.batch, &row.edition).await?;
    }
    let mut output = result.detail(app, &who.actor).await?;
    output["receipt"] = result
        .history
        .iter()
        .find(|h| h["digest"] == digest)
        .cloned()
        .ok_or(CHANGED)?;
    Ok(output)
}

#[utoipa::path(post,path="/api/v1/admin/publication-reviews/{id}",operation_id="updatePublicationReview",
    security(("NyxIDProxy"=[],"NyxIDDelegation"=[]),("BrowserSession"=[])),params(("id"=String,Path)),request_body=ReviewDecision,
    responses((status=200,description="Review with the original action receipt"),(status=409,description="Different edition, stale revision, lease or request conflict")))]
// verus-boundary 03c3f5262aad5ed8c44c166f469b887e09101e0626315e686af724f8db2440ee Dispatch the authenticated HTTP decision to the durable review operation.
pub(crate) async fn update(
    State(app): State<App>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<ReviewDecision>,
) -> Result<Json<Value>> {
    let who = reviewer(&app, &h, Method::POST).await?;
    decide(&app, load(&app, &id).await?, &who, input).await
}

/// The edition digest includes site, account, uploader, mandate, series, proof, both files and all metadata.
// verus-boundary 2045eac117fa31af2f23f5d0ea4d11ad0b5db41198524e1a8f88677bd9fe8331 Revalidate the sealed review and mandate through deposit_permitted and conditionally acquire the exact MongoDB revision.
pub(super) async fn authorize(app: &App, b: &Submission, r: &Receipt) -> Result<()> {
    let w = &r.approval.work;
    let row = load(app, &identity(app, w)?).await?;
    if r.registry.as_ref() != app.zenodo.as_ref().map(|o| &o.origin) || r.registry.is_none() {
        return Err(DENIED);
    }
    let id = r.id();
    let evidence = right(app, &id, r).await?;
    let event = row.history.last().ok_or(DENIED)?;
    let seal = rdm::digest(&json!([row.id, id, b.id, evidence, event["digest"]]));
    let mut filter = scope(app)?;
    filter.extend(doc!{"_id":&row.id,"edition":&id,"batch":&b.id,"account":&b.account,"revision":row.revision,
        "approval":&seal,"rights":&evidence,"status":{"$in":["approved","publishing"]}});
    let (_, enabled) = receipt(app, &id, &b.account).await?;
    if !rules::deposit_permitted(
        row.batch == b.id && row.edition == id && r.approval.uploader == b.uploader,
        w["commit"] == row.commit && w["current_version"] == row.version,
        enabled,
        row.rights.as_deref() == Some(&evidence),
        event["action"] == "approve"
            && event["rightsVerified"] == true
            && event["evidence"].is_string(),
        matches!(row.status.as_str(), "approved" | "publishing"),
    ) {
        return Err(DENIED);
    }
    let changed = app
        .store
        .durable_collection(REVIEWS)
        .update_one(filter, doc! {"$set":{"status":"publishing"}})
        .await?;
    if changed.matched_count != 1 {
        return Err(CHANGED);
    }
    Ok(())
}

// verus-boundary f16b78c7c07d80e50fed28cae1d3d7910671de12e0901db338ffce70220f7fa3 Project the durable publication result onto the matching review without undoing withdrawals.
pub(super) async fn finish(app: &App, id: &str, status: &str, doi: Option<&str>) -> Result<()> {
    let mut filter = scope(app)?;
    filter.insert("edition", id);
    let mut updates = doc! {"updatedAt":DateTime::now().timestamp_millis()};
    if let Some(doi) = doi {
        updates.extend(doc! {"status":"verified","doi":doi});
        filter.insert("status", doc! {"$ne":"verified"});
    } else {
        filter.insert("status", "publishing");
        updates.insert(
            "status",
            if status == "uncertain" || status == "checking" {
                "uncertain"
            } else {
                "approved"
            },
        );
    }
    app.store
        .durable_collection(REVIEWS)
        .update_one(filter, doc! {"$set":updates,"$inc":{"revision":1i64}})
        .await?;
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/publication_review.rs"]
mod tests;

// verus-boundary 712cce86b501c331bbac94ec2b316702508323da703afbb4dfb7300e008ffb09 Read only account-scoped review status and public coordinates for a single batch.
pub(super) async fn statuses(app: &App, b: &Submission) -> Result<HashMap<String, Document>> {
    let mut filter = scope(app)?;
    filter.extend(doc! {"batch":&b.id,"account":&b.account});
    let mut cursor = app
        .store
        .durable_collection(REVIEWS)
        .find(filter)
        .projection(doc! {"edition":1,"status":1,"doi":1,"pull":1,"repository":1,"service":1})
        .await?;
    let mut result = HashMap::new();
    while let Some(row) = cursor.try_next().await? {
        result.insert(
            row.get_str("edition").map_err(|_| CONFLICT)?.to_owned(),
            row,
        );
    }
    Ok(result)
}
