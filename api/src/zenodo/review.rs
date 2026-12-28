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

// verus-boundary d4d6727c3795ae6b1c6911c50aea9f5f50b6eb5481c571d53f8d0a892e5f7902 Install the MongoDB query indexes at the same boundary as the submission journal.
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
        .max_time(std::time::Duration::from_secs(30))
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

// verus-boundary 855b4e17605c257d9f50e8c6f09ed8024a3a17592b2fdd4565e6c0858e50d82d Reopen the scoped MongoDB mandate using archive_authorized and current_revision.
pub(super) async fn mandate(app: &App, r: &Receipt) -> Result<()> {
    if let Some(revision) = r.consent_revision {
        if !crate::research_consent::archive_authorized(app, &r.approval.account, revision).await? {
            return Err(DENIED);
        }
    } else if r.single_edition != Some(true)
        && r.approval.work.get("github_pull").is_none()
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
    execution_status: Option<String>,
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

    // verus-boundary f905f345a646fa88cdd827afe09ffb5782f01d1b4488c53da8a9f51df32a3e9c Project immutable materials, GitHub links, authority and history to the administrator response.
    async fn detail(&self, app: &App, actor: &str) -> Result<Json<Value>> {
        let (r, enabled) = self.material(app).await?;
        let w = &r.approval.work;
        let github = w.get("github_pull").is_some();
        let active = !matches!(
            self.status.as_str(),
            "rejected" | "returned" | "superseded" | "verified" | "revoked"
        );
        let rights = if active && enabled {
            right(app, &self.edition, &r).await.ok()
        } else {
            None
        };
        // The GitHub check can durably revoke this very review. Return the saved
        // revision without looking up the comment twice or mixing two mandates.
        let current;
        let row = if active && (!enabled || (github && rights.is_none())) {
            current = load(app, &self.id).await?;
            if current.edition != self.edition
                || current.batch != self.batch
                || current.account != self.account
            {
                return Err(CHANGED);
            }
            &current
        } else {
            self
        };
        let mut output = row.summary(actor);
        let url = format!("https://github.com/{}", row.repository);
        let release = format!("{url}/releases/download/solution-paper-{}", self.commit);
        output["work"] = w.clone();
        output["pdfUrl"] = json!(format!("{release}/paper.pdf"));
        output["sourceUrl"] = json!(format!("{release}/source.zip"));
        output["texUrl"] = json!(format!("{url}/blob/{}/paper/note.tex", self.commit));
        output["history"] = json!(row.history);
        output["rightsReady"] = json!(rights.is_some());
        output["rightsSource"] = json!(if github {
            "github"
        } else if r.consent_revision.is_some() {
            "standing"
        } else {
            "edition"
        });
        output["consentRevision"] = json!(r.consent_revision);
        output["evidence"] = json!(rights.or_else(|| row.rights.clone()));
        if !github {
            output["submitterRef"] = json!(row.account.get(..12));
        }
        output["uploader"] = json!(r.approval.uploader);
        Ok(Json(output))
    }
}

// verus-boundary 6dafa8f8ba3db3aecae03614fd1ac6d476706972df68c787ed35918198f334f0 Upsert one receipt-bound MongoDB review and read back an exact concurrent insertion.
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
    let run_number = if app.zenodo.is_some() {
        solution_paper::review_run(app, w).await?
    } else {
        0
    };
    let mut earlier = scope(app)?;
    earlier.extend(doc! {"repository":repo,"commit":{"$ne":commit}});
    let previous=reviews.find_one(earlier).sort(doc!{"createdAt":-1}).projection(doc!{"_id":1,"commit":1}).await?
        .map(|d|doc!{"id":d.get_str("_id").unwrap_or_default(),"commit":d.get_str("commit").unwrap_or_default()});
    let mut selector = scope(app)?;
    selector.extend(doc! {"_id":&key,"edition":id,"batch":&b.id});
    let row = doc! {"runNumber":run_number,"repository":repo,"commit":commit,"problem":w["problem"].as_str().ok_or(INVALID)?,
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
                return converge(app, b, id, r, &key).await;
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

// verus-boundary e552d39b095bab4c3e43030c65f275b7e6c66d81d0ba3b81a8c8310cc690096f Restrict invalidation to earlier GitHub paper commits in this service.
pub(crate) async fn supersede(app: &App, repo: &str, commit: &str, run_number: i64) -> Result<()> {
    if app.zenodo.is_none() {
        return Ok(());
    }
    let mut filter = scope(app)?;
    filter.extend(doc!{"repository":repo,"commit":{"$ne":commit},"runNumber":{"$lt":run_number},"status":{"$in":["pending","needs_evidence","claimed","approved","publishing"]}});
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

// verus-boundary 428c0034c7dc1f8701175709df5212a18c1ccc263fcb9732925f8f3087e5e90e Decode original GitHub instruction lines and apply github_delegation to authenticated author and head facts.
fn instruction(w: &Value, comments: &[Value]) -> Instruction {
    let mut approval = None;
    let mut withdrawn = false;
    let mut conflict = false;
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
        if comment["created_at"] != comment["updated_at"] {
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
                conflict = true;
            }
            approval = Some(digest.to_string());
        }
    }
    if withdrawn {
        Instruction::Withdrawn
    } else if conflict {
        Instruction::Missing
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

// verus-boundary 2a6d30c2283685d9bcef96169a107ba2ef8671399ba4b25034579d2db2067fa8 Verify NyxID delegation, administrator membership and Casbin permissions before publication_reviewer and private disclosure storage.
async fn reviewer(app: &App, h: &HeaderMap, method: Method) -> Result<Reviewer> {
    let org = app.organization_id.as_deref().ok_or(MISSING)?;
    let agent = auth::proxy_request(h);
    let (subject, granted) = if agent {
        let (sub, assertion) = auth::delegated_administrator(app, h, org).await?;
        let granted = permissions::allowed(
            app,
            org,
            permissions::Principal::AgentRole("admin"),
            &permissions::REVIEW_PUBLICATIONS,
            Some(&assertion),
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
    /// claim, release, return, hold, reject, approve, cancel or resume the original job.
    action: String,
    reason: Option<String>,
    evidence: Option<String>,
    rights_verified: Option<bool>,
    /// Exact rights evidence digest read before this decision.
    expected_rights_digest: Option<String>,
    pull_request: Option<String>,
}

impl ReviewDecision {
    // verus-boundary a5c4417b9bf9b84723ad13556079382a6edc8792ff575853a63b695ed4e6e9f6 Decode the request UUID, evidence and pull URL, and supply lease and action facts to review_transition.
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
                && (self.evidence.is_none()
                    || self.rights_verified != Some(true)
                    || self
                        .expected_rights_digest
                        .as_deref()
                        .is_none_or(|d| !proofs::evidence_id(proofs::EvidenceId::Digest, d))))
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
        if action == "resume"
            && rules::retry_publication(
                self.revision == row.revision,
                matches!(row.status.as_str(), "publishing" | "approved" | "uncertain"),
                matches!(
                    row.execution_status.as_deref(),
                    Some("blocked" | "duplicate" | "uncertain" | "checking")
                ),
            )
        {
            return Ok("resume");
        }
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

// verus-boundary 7b24c3a496a1d5a27056ffa1e47f98327654589244910cf8406a1b5c00663a8c Validate original files and evidence and atomically persist review_transition with its idempotent action receipt.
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
        if (command.action == "approve" && row.status == "approved")
            || (command.action == "resume" && previous["revision"] == row.revision)
        {
            queue(app, &row.batch, &row.edition).await?;
        }
        let mut response = row.detail(app, &who.actor).await?;
        response["receipt"] = previous.clone();
        return Ok(response);
    }
    let mut now = DateTime::now().timestamp_millis();
    let next = command.transition(&row, &who.actor, now)?;
    let mut set = doc! {"status":next,"owner":null,"leaseUntil":null,"reason":&command.reason,"pullRequest":&command.pull_request};
    if next == "resume" {
        set = doc! {"executionStatus":"reconciling"};
    }
    if next == "approved" {
        let (r, enabled) = row.material(app).await?;
        if !enabled {
            return Err(CHANGED);
        }
        let w = &r.approval.work;
        solution_paper::originals(app, w, &row.account)
            .await
            .map_err(|_| CHANGED)?;
        let rights = right(app, &row.edition, &r).await.map_err(|e| {
            if e.0 == StatusCode::FORBIDDEN {
                CHANGED
            } else {
                e
            }
        })?;
        if command.expected_rights_digest.as_deref() != Some(&rights) {
            return Err(CHANGED);
        }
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
    "evidence":&command.evidence,"rightsVerified":command.rights_verified,"expectedRightsDigest":&command.expected_rights_digest,"disclosure":&who.disclosure};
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
    if result.status == "approved" || next == "resume" {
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
// verus-boundary 528d7c2e5c6e55f1d3d905a425de6af783ff4797813f3ce32676f9f7e1e44a73 Revalidate the sealed review and mandate through deposit_permitted and conditionally acquire the exact MongoDB revision.
pub(super) async fn authorize(app: &App, b: &Submission, r: &Receipt) -> Result<()> {
    let w = &r.approval.work;
    let row = load(app, &identity(app, w)?).await?;
    if !matches!(
        (site(app)?, r.registry.as_deref()),
        (
            "https://just-for-staging.lean4human.org",
            Some("https://sandbox.zenodo.org")
        ) | ("https://lean4human.org", Some("https://zenodo.org"))
    ) {
        return Err(DENIED);
    }
    if r.registry.as_ref() != app.zenodo.as_ref().map(|o| &o.origin) || r.registry.is_none() {
        return Err(DENIED);
    }
    let id = r.id();
    let evidence = right(app, &id, r).await?;
    let event = row
        .history
        .iter()
        .rev()
        .find(|h| h["action"] == "approve")
        .ok_or(DENIED)?;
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
            && event["expectedRightsDigest"] == evidence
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
    let admitted = app
        .store
        .durable_collection(EDITIONS)
        .update_one(
            doc! {"_id":&id,"revoked":{"$ne":true}},
            doc! {"$set":{"lastReviewAdmission":seal}},
        )
        .await?;
    if admitted.matched_count != 1 {
        return Err(DENIED);
    }
    if let Some(revision) = r.consent_revision {
        crate::research_consent::archive_admit(app, &b.account, revision, &id).await?;
    }
    Ok(())
}

// verus-boundary cac901e5aa37f53eab1388bc7d887788ffb55b85a41d9233543a26d757403be2 Project the durable publication result onto the matching review without undoing withdrawals.
pub(super) async fn finish(app: &App, id: &str, status: &str, doi: Option<&str>) -> Result<()> {
    let mut filter = scope(app)?;
    filter.insert("edition", id);
    let mut updates =
        doc! {"updatedAt":DateTime::now().timestamp_millis(),"executionStatus":status};
    if let Some(doi) = doi {
        updates.extend(doc! {"status":"verified","doi":doi});
        filter.insert("status", doc! {"$ne":"verified"});
    } else {
        filter.insert("status", doc! {"$in":["approved","publishing","uncertain"]});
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

// verus-boundary 12febc169dc7ab9746aaa9aeed77be1f8e80979dcaf6399d85fdb1c030983f3e Read only account-scoped review status and public coordinates for a single batch.
pub(super) async fn statuses(app: &App, b: &Submission) -> Result<HashMap<String, Document>> {
    let mut filter = scope(app)?;
    filter.extend(doc! {"batch":&b.id,"account":&b.account});
    let mut cursor = app
        .store
        .durable_collection(REVIEWS)
        .find(filter)
        .projection(doc! {"edition":1,"status":1,"executionStatus":1,"revision":1,"doi":1,"pull":1,"repository":1,"service":1})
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

/// Never turn a previously registered but now stale receipt into a new actionable inbox entry.
// verus-boundary a939c04661574d01f1fb727fe149d37751c7f3666362e500d7c8bd30c18ed9db Recheck the configured registry, consent and verified release before account handoff.
pub(super) async fn current_submission(app: &App, r: &Receipt) -> Result<()> {
    if r.registry.as_ref() != app.zenodo.as_ref().map(|o| &o.origin) || r.registry.is_none() {
        return Err(DENIED);
    }
    let w = &r.approval.work;
    if w.get("github_pull").is_none() {
        mandate(app, r).await?;
        solution_paper::originals(app, w, &r.approval.account).await?;
    }
    Ok(())
}

/// Compare the common, frozen manuscript independently from either channel's delegation.
// verus-boundary b3640512a2119f61da34601bc861212c9cfef199faa4bc2d1b69e616ff70b15d Project the shared immutable manuscript for comparison independently of channel-specific authorization fields.
fn common_material(w: &Value) -> Value {
    let mut fields = w.clone();
    if let Some(obj) = fields.as_object_mut() {
        for name in [
            "github_pull",
            "github_submitter",
            "github_head",
            "authorize_zenodo",
            "authorize_publication",
            "prior_publication_checked",
        ] {
            obj.remove(name);
        }
    }
    if let Some(auth) = fields["authorship"].as_object_mut() {
        auth.remove("authors_approved");
    }
    fields
}

/// Reject a material conflict before inserting a batch. Repeated submissions never replace an active decision.
// verus-boundary 68aa48d0d0bd2baa21cae7dea0f256c81828ec0e4488b4f55f3d6fe66583759b Read the original review and compare frozen materials before a MongoDB batch insertion.
pub(super) async fn compatible(app: &App, id: &str, r: &Receipt) -> Result<()> {
    let key = identity(app, &r.approval.work)?;
    let prior = match load(app, &key).await {
        Ok(row) => row,
        Err(e) if e.0 == StatusCode::NOT_FOUND => return Ok(()),
        Err(e) => return Err(e),
    };
    if prior.edition == id {
        return Ok(());
    }
    let (old, _) = prior.material(app).await?;
    if common_material(&old.approval.work) != common_material(&r.approval.work)
        || old.approval.uploader != r.approval.uploader
    {
        return Err(CHANGED);
    }
    let old_github = old.approval.work.get("github_pull").is_some();
    let github = r.approval.work.get("github_pull").is_some();
    if old_github != github
        || (prior.account == r.approval.account
            && prior.status == "revoked"
            && r.single_edition == Some(true))
    {
        return Ok(());
    }
    Err(CHANGED)
}

/// Two channels may present the same paper. Never copy an approval onto different rights.
/// Only an unclaimed GitHub request without an instruction can yield to independent account evidence.
// verus-boundary be0ae79f9992cf9f3544b2a8a78468f8193764d43c86a7929cb508ffde8ddcef Join a duplicate GitHub notification or atomically replace a pending, unapproved mandate with a new edition receipt.
async fn converge(app: &App, b: &Submission, id: &str, r: &Receipt, key: &str) -> Result<()> {
    compatible(app, id, r).await?;
    let prior = load(app, key).await?;
    if prior.edition == id {
        return Ok(());
    }
    let (old, _) = prior.material(app).await?;
    if r.approval.work.get("github_pull").is_some() {
        // The account channel already owns this exact material. The duplicate release has no publisher.
        app.store
            .durable_collection(BATCHES)
            .update_one(
                b.filter(),
                doc! {"$set":{"duplicateOf":key,"done":true,"queued":false}},
            )
            .await?;
        return Ok(());
    }
    if prior.status != "revoked" {
        if !matches!(prior.status.as_str(), "pending" | "needs_evidence")
            || old.approval.work.get("github_pull").is_none()
        {
            return Err(CHANGED);
        }
        let comments = solution_paper::instructions(app, &old.approval.work).await?;
        if instruction(&old.approval.work, &comments) != Instruction::Missing {
            return Err(CHANGED);
        }
    }
    if app
        .store
        .durable_collection("zenodoDeposits")
        .find_one(doc! {"edition":&prior.edition})
        .await?
        .is_some()
    {
        return Err(CHANGED);
    }
    let now = DateTime::now().timestamp_millis();
    let result=app.store.durable_collection(REVIEWS).update_one(doc!{"_id":key,"edition":&prior.edition,"revision":prior.revision,"status":&prior.status},
      doc!{"$set":{"account":&b.account,"batch":&b.id,"edition":id,"status":"pending","updatedAt":now},
      "$unset":{"approval":"","owner":"","leaseUntil":"","rights":"","pull":"","reason":"","pullRequest":""},
      "$inc":{"revision":1i64},"$push":{"history":{"action":"resubmit","at":now,"revision":prior.revision+1,"previousEdition":&prior.edition,"previousBatch":&prior.batch}}}).await?;
    if result.matched_count != 1 {
        return Err(CHANGED);
    }
    app.store
        .durable_collection(BATCHES)
        .update_one(
            doc! {"_id":&prior.batch},
            doc! {"$set":{(format!("items.{}.state",prior.edition)):"superseded"}},
        )
        .await?;
    Ok(())
}
