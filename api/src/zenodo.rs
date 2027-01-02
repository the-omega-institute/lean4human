//! One account submission, one immutable set of separately authorized releases.
//! The publishing application owns the OAuth grant. No browser or agent receives it.
use super::*;
use crate::{auth_policy as policy, problems::solution_paper};
use axum::http::Method;
use futures_util::TryStreamExt;
use mongodb::bson::{self, doc, DateTime, Document};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

mod grant;
mod ledger;
mod publication;
mod rdm;
pub(crate) mod release;
pub(crate) mod review;
pub(crate) use grant::OAuth;
pub(crate) use ledger::{publications, readback, PaperLookup};

const EDITIONS: &str = "zenodoEditions";
// Keep the reviewed queue and its unique index independent of historical DDL.
const HISTORY: &str = "zenodoSubmissions";
pub(crate) const BATCHES: &str = "zenodoReviewBatches";
// The former publisher selects only boolean true. It cannot dequeue reviewed submissions.
const REVIEWED: &str = "review-v1";
// The standing mandate is an explicit policy revision, never a person's signature.
const JOINT_POLICY: &str = "chronoai-lean4human-agent-joint-v1";
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "zenodo_submission_changed");
const UNAVAILABLE: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "zenodo_unavailable");
const INVALID: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_zenodo_edition");

// verus-boundary 219d59cb333f261e42fbf93a05909d7b4734acf4ea615c605887087e716b4727 Project only HTTP status, fixed stage, transport class and elapsed header latency. Never format request errors, bodies, URLs or headers.
fn observe_http(
    stage: &'static str,
    started: std::time::Instant,
    response: std::result::Result<StatusCode, &reqwest::Error>,
) {
    let outcome = match response {
        Err(e) if e.is_timeout() => "timeout",
        Err(e) if e.is_connect() => "connect",
        Err(e) if e.is_builder() => "local_request",
        Err(_) => "transport",
        Ok(StatusCode::FORBIDDEN) => "forbidden",
        Ok(StatusCode::TOO_MANY_REQUESTS) => "rate_limited",
        Ok(code) if code.is_server_error() => "upstream_5xx",
        Ok(code) if code.is_success() => "http_success",
        Ok(code) if code.is_redirection() => "redirect",
        Ok(_) => "http_other",
    };
    tracing::info!(
        event = "zenodo_http",
        stage,
        outcome,
        status = response.ok().map(|s| s.as_u16()),
        duration_ms = started.elapsed().as_secs_f64() * 1000.0
    );
}

// verus-boundary baaadc47bdb513688a10c682caf70444f23c9dad13b2e4a9135619b73b442a09 Attach the participant edition and submission endpoints without a browser authorization route.
pub(crate) fn routes() -> Router<App> {
    Router::new()
        .merge(review::routes())
        .route(
            "/api/v1/account/zenodo-submissions",
            get(progress).post(submit),
        )
        .route("/api/v1/account/zenodo-submissions/resume", post(resume))
        .route("/api/v1/account/zenodo-editions", post(approve))
        .route("/api/v1/account/zenodo-editions/withdraw", post(withdraw))
}

#[derive(Deserialize, Serialize, ToSchema, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Approval {
    /// An independent grant for this edition only. Do not infer it from a revoked mandate.
    #[serde(rename = "singleEdition", skip_serializing_if = "Option::is_none")]
    single_edition: Option<bool>,
    /// Optional standing mandate. Its exact revision must still permit joint publication.
    #[serde(rename = "consentRevision", skip_serializing_if = "Option::is_none")]
    consent_revision: Option<i64>,
    /// SHA-256 of the private rights, attribution and release evidence.
    evidence: String,
    /// Frozen edition with actual contributions. The server supplies the joint policy.
    work: Value,
}

#[derive(Serialize, Deserialize, Clone)]
struct BoundApproval {
    account: String,
    uploader: String,
    evidence: String,
    work: Value,
}
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edition {
    edition: String,
}
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Editions {
    editions: Vec<String>,
}
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Batch {
    batch: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct Receipt {
    #[serde(skip_serializing_if = "Option::is_none")]
    single_edition: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    registry: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    consent_revision: Option<i64>,
    origin: String,
    // Preserve the digest and withdrawal authority of previously registered records.
    #[serde(skip_serializing_if = "Option::is_none")]
    representative: Option<String>,
    approval: BoundApproval,
}

impl Receipt {
    // verus-boundary e05c7e40a45f39803af25ac4886e47b05a69ab1522fbb1ee144ebfe842077603 Freeze the authenticated participant and insert only the site's joint policy into the supplied authorship object.
    fn agent(origin: &str, account: String, input: Approval) -> Result<Self> {
        let Approval {
            single_edition,
            evidence,
            mut work,
            consent_revision,
        } = input;
        if single_edition.is_some() && (consent_revision.is_some() || single_edition != Some(true))
        {
            return Err(INVALID);
        }
        let byline = work
            .get_mut("authorship")
            .and_then(Value::as_object_mut)
            .ok_or(INVALID)?;
        if byline.keys().any(|key| {
            !matches!(
                key.as_str(),
                "track"
                    | "authors_approved"
                    | "contributions"
                    | "corresponding_author"
                    | "ai_use"
                    | "project"
                    | "company"
                    | "platform"
            )
        }) || byline
            .get("project")
            .is_some_and(|v| v != "The Omega Institute")
            || byline
                .get("company")
                .is_some_and(|v| v != "ChronoAI Pte. Ltd.")
            || byline.get("platform").is_some_and(|v| v != "Lean4Human")
        {
            return Err(INVALID);
        }
        byline.insert("joint_policy".into(), json!(JOINT_POLICY));
        Ok(Self {
            single_edition,
            registry: None,
            origin: origin.into(),
            consent_revision,
            representative: None,
            approval: BoundApproval {
                account,
                uploader: String::new(),
                evidence,
                work,
            },
        })
    }

    // verus-boundary 39be25acf1f98cdb1e0fb9c575cf97d248fe61f2a1ee017cce6849c23864286c Canonicalize the site, version and authority before hashing the private receipt.
    fn id(&self) -> String {
        rdm::digest(&json!(self))
    }

    // verus-boundary 9b5e5bdf4e937d468cc900493f674ff0e3fe38eaa14a4bd682bc8b37530f15ab Check the pinned platform owner at acceptance and before the worker writes.
    fn validate(&self, app: &App) -> Result<()> {
        let id = &self.approval.uploader;
        if !proofs::evidence_id(proofs::EvidenceId::Public(id.parse::<u64>().is_ok()), id) {
            return Err(INVALID);
        }
        self.validate_material(app, false)
    }

    // verus-boundary 508e3689f1b6b9e4a9cea08b34a8430793555f42ed9437f9c2304aefe0e6be1b Decode the byline and apply zenodo_joint_authority and zenodo_edition before any grant lookup.
    fn validate_material(&self, app: &App, registering: bool) -> Result<()> {
        use policy::EditionCheck;
        let a = &self.approval;
        let w = &a.work;
        let problem = w["problem"].as_str().ok_or(INVALID)?;
        let owner = crate::provisioning::repository_owner();
        let rep = self.representative.as_ref();
        let standing = w["authorship"].get("joint_policy");
        let requested = w.get("github_pull").is_some()
            && release::source_key(w) == a.account
            && self.consent_revision.is_none();
        if self.origin != site(app)? {
            return Err(DENIED);
        }
        match policy::zenodo_edition(
            registering,
            policy::zenodo_joint_authority(
                rep.is_some(),
                rep.is_some_and(|id| app.zenodo_representatives.contains(id)) && standing.is_none(),
                rep.is_some_and(|id| id != &a.account),
                standing.is_some_and(|v| v == JOINT_POLICY)
                    && w["authorship"].get("company_approval").is_none(),
            ),
            auth::valid_state(&a.account),
            proofs::evidence_id(proofs::EvidenceId::Digest, &a.evidence),
            requested || w["authorize_publication"] == true,
            requested || w["authorize_zenodo"] == true,
            proofs::staging_byline(w),
        ) {
            EditionCheck::Allowed => (),
            // A stored receipt can belong to someone else. Only describe
            // material supplied by this caller at the registration endpoint.
            EditionCheck::Unverified => return Err(DENIED),
            EditionCheck::Evidence => {
                return Err(ApiError(StatusCode::FORBIDDEN, "zenodo_evidence_required"))
            }
            EditionCheck::Publication => {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "zenodo_publication_permission_required",
                ))
            }
            EditionCheck::Deposit => {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "zenodo_deposit_permission_required",
                ))
            }
            EditionCheck::Byline => {
                return Err(ApiError(StatusCode::FORBIDDEN, "zenodo_byline_required"))
            }
        }
        if !crate::problem_ids::valid(problem)
            || w["repository"] != format!("{owner}/{problem}")
            || w["first_github_id"].as_str().is_none_or(|v| {
                !proofs::evidence_id(proofs::EvidenceId::Public(v.parse::<u64>().is_ok()), v)
            })
            || w.as_object().is_none_or(|obj| {
                obj.keys().any(|k| {
                    !matches!(
                        k.as_str(),
                        "problem"
                            | "repository"
                            | "repository_id"
                            | "target_sha256"
                            | "proof_sha"
                            | "first_merge"
                            | "commit"
                            | "tex_sha256"
                            | "first_github_id"
                            | "github_pull" | "github_submitter" | "github_head" | "previous_record" | "parent_record"
                            | "prior_publication_checked" // stored receipts may include it
                            | "authorize_publication"
                            | "authorize_zenodo"
                            | "work"
                            | "current_version"
                            | "doi"
                            | "license"
                            | "published_on"
                            | "title"
                            | "abstract_text"
                            | "pdf"
                            | "source"
                            | "authors"
                            | "authorship"
                            | "creators"
                    )
                })
            })
            || w["commit"]
                .as_str()
                .is_none_or(|v| v.len() != 40 || !proofs::sha(v))
            || w["title"]
                .as_str()
                .is_none_or(|s| s.chars().any(char::is_control))
        {
            return Err(INVALID);
        }
        let key = rdm::operation_key(w).map_err(|_| INVALID)?;
        if requested {
            rdm::metadata::preview(w, &key)
        } else {
            rdm::metadata::draft(w, &key)
        }
        .map_err(|_| INVALID)?;
        Ok(())
    }
}

#[derive(Deserialize, Clone)]
struct Submission {
    #[serde(rename = "_id")]
    id: String,
    account: String,
    origin: String,
    uploader: String,
    editions: Vec<String>,
}

impl Submission {
    // verus-boundary c8819b6f03da3690442f4ecd45938bd4c73f8548036c5d1af8217f413894b1cf Hash the issuer account, originating service, approved uploader and ordered receipt IDs for this exact submission.
    fn identity(&self) -> String {
        auth::sha256(&json!([self.account, self.origin, self.uploader, self.editions]).to_string())
    }
    // verus-boundary 7d5d1e9819077905fac2e7695eb7e197f4d444d057ae76c42bcce29239ebe09d Decode the distinct digest and numeric uploader facts for zenodo_submission and compare the immutable tuple.
    fn valid(&self) -> bool {
        let mut seen = std::collections::HashSet::new();
        policy::zenodo_submission(
            self.editions.len(),
            self.editions
                .iter()
                .all(|id| proofs::evidence_id(proofs::EvidenceId::Digest, id) && seen.insert(id)),
            proofs::evidence_id(
                proofs::EvidenceId::Public(self.uploader.parse::<u64>().is_ok()),
                &self.uploader,
            ),
            self.identity() == self.id,
        )
    }
    // verus-boundary c587c443cd89b3e1f3c6685d5963f33f22b148ce6a84c4221d0ab7ca0cfd7e39 Bind MongoDB reads to the caller, exact ordered edition set and current platform protocol.
    fn filter(&self) -> Document {
        doc! {"_id":&self.id,"account":&self.account,"origin":&self.origin,"uploader":&self.uploader,"editions":&self.editions,"platform":REVIEWED}
    }
}

// verus-boundary 3e9f1b62860140cbcfac612cfb062d58eafda4619fbf7295fed54cffc4ddfd9e Use the host's configured public origin, never request Host or an input URL.
fn site(app: &App) -> Result<&str> {
    app.browser
        .as_ref()
        .map(auth::Browser::public_origin)
        .ok_or(UNAVAILABLE)
}

// verus-boundary 18d6493c6564aeba3ec53d029506389fcc8156cabf35d271ceac3f6a270b2e9e Resolve only the original authenticated person through the host's existing NyxID participant verification.
async fn participant(app: &App, h: &HeaderMap) -> Result<String> {
    let (issuer, subject) = auth::proof_participant(app, h, DENIED).await?;
    Ok(auth::account_key(&issuer, &subject))
}

/// Register the solver's joint edition under the standing Agent byline policy.
///
/// Reading batches with a signed identity alone does not establish eligibility.
/// Use a live account:read delegation for that person. A registered service
/// may instead forward their access token when delegation is absent.
#[utoipa::path(post,path="/api/v1/account/zenodo-editions",operation_id="approveZenodoEdition",
    security(("NyxIDProxy"=[], "NyxIDDelegation"=[]), ("NyxIDProxy"=[], "NyxIDForwardedBearer"=[])), request_body=Approval,
    responses((status=200,description="Private immutable edition digest"),(status=403,description="No edition created. Keep requestId for support. Check error for zenodo_participant_required, zenodo_evidence_required, zenodo_publication_permission_required, zenodo_deposit_permission_required, zenodo_byline_required or zenodo_mandate_required. Do not retry or change grants automatically."),(status=409,description="Withdrawn or changed"),(status=503,description="Platform uploader unavailable")))]
// verus-boundary 771c271d317a9196fae4f58b240ab68945212af9bebdb1463a1ba00927b35a90 Authenticate the solver and disclosure, correlate denials with the HTTP request ID and register verified releases.
pub(crate) async fn approve(
    State(app): State<App>,
    h: HeaderMap,
    Json(approval): Json<Approval>,
) -> std::result::Result<Json<Value>, Response> {
    let id = async {
        let account = participant(&app, &h).await.map_err(|error| match error {
            ApiError(StatusCode::FORBIDDEN, "forbidden") => {
                ApiError(StatusCode::FORBIDDEN, "zenodo_participant_required")
            }
            other => other,
        })?;
        register(&app, account, approval).await
    }
    .await
    .map_err(|error| {
        // The proxy CLI can omit response headers on HTTP errors. Echo only
        // the server-generated correlation ID and the fixed denial category.
        let (ApiError(StatusCode::FORBIDDEN, reason), Ok(id)) =
            (error, crate::logging::http_request_id().try_get())
        else {
            return error.into_response();
        };
        tracing::warn!(event = "zenodo_edition_denied", request_id = %id, reason);
        (
            StatusCode::FORBIDDEN,
            Json(json!({"error":reason,"requestId":id})),
        )
            .into_response()
    })?;
    Ok(Json(json!({"edition":id})))
}

// verus-boundary e3b84d067bb912496df7c8295fd94dd0e81164b636e5b48788949c6f6dfb0016 Match the authorized submission to its verified Release and persist the immutable receipt before queueing.
async fn register(app: &App, account: String, approval: Approval) -> Result<String> {
    let mut receipt = Receipt::agent(site(app)?, account, approval)?;
    if receipt.approval.work.get("github_head").is_some()
        || receipt.approval.work.get("github_pull").is_some()
        || receipt.approval.work.get("github_submitter").is_some()
        || receipt.approval.work.get("previous_record").is_some()
        || receipt.approval.work.get("parent_record").is_some()
        || receipt.approval.work["current_version"]
            .as_i64()
            .is_none_or(|v| v < 1)
    {
        return Err(INVALID);
    }
    let a = &mut receipt.approval;
    let series = ledger::lineage(app, &a.work).await?;
    if series["version"] != a.work["current_version"] {
        return Err(CONFLICT);
    }
    if series["previous"].is_string() {
        a.work["previous_record"] = series["previous"].clone();
        a.work["parent_record"] = series["parent"].clone();
    }
    receipt.validate_material(app, true)?;
    review::mandate(app, &receipt)
        .await
        .map_err(|error| match error {
            ApiError(StatusCode::FORBIDDEN, "forbidden") => {
                ApiError(StatusCode::FORBIDDEN, "zenodo_mandate_required")
            }
            other => other,
        })?;
    // After verifying the explicit per-edition request, keep its lifetime separate from future standing choices.
    if receipt.consent_revision.is_none() {
        receipt.single_edition = Some(true);
    }
    solution_paper::originals(app, &receipt.approval.work, &receipt.approval.account).await?;
    save_edition(app, receipt, None).await
}

// verus-boundary 100251c676dfe0b210a694b54784b6c1abc3ba116cfc1d4586cda5c91c37a49b Seal the verified release with the configured platform owner before a durable batch can reference it.
async fn save_edition(
    app: &App,
    mut receipt: Receipt,
    release: Option<&Document>,
) -> Result<String> {
    receipt.validate_material(app, false)?;
    receipt.registry = Some(app.zenodo.as_ref().ok_or(UNAVAILABLE)?.origin.clone());
    receipt.approval.uploader = grant::owner(app, release).await.ok_or(UNAVAILABLE)?;
    let id = receipt.id();
    let data = bson::serialize_to_document(&receipt).map_err(|_| INVALID)?;
    if bson::serialize_to_vec(&data).map_err(|_| INVALID)?.len() > 128 * 1024 {
        return Err(INVALID);
    }
    let result = app
        .store
        .durable_collection(EDITIONS)
        .update_one(
            doc! {"_id":&id,"revoked":{"$ne":true}},
            doc! {"$setOnInsert":{"receipt":data,"createdAt":DateTime::now()}},
        )
        .upsert(true)
        .await;
    match result {
        Err(e) if store::duplicate_key(&e) => Err(CONFLICT),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(id),
    }
}

/// Stop future writes. Existing publication evidence remains intact.
#[utoipa::path(post,path="/api/v1/account/zenodo-editions/withdraw",operation_id="withdrawZenodoEdition",
    security(("NyxIDProxy"=[], "NyxIDDelegation"=[]), ("NyxIDProxy"=[], "NyxIDForwardedBearer"=[])), request_body=Edition,
    responses((status=200,description="Withdrawal recorded"),(status=404,description="No matching approval")))]
// verus-boundary 2455a03447b950c2f3777e79d5980364d80f16c495c569fcf54be5756c8bf29c Persist an irrevocable stop for this version when the recorded owner or representative withdraws.
pub(crate) async fn withdraw(
    State(app): State<App>,
    h: HeaderMap,
    Json(input): Json<Edition>,
) -> Result<Json<Value>> {
    let caller = participant(&app, &h).await?;
    let result=app.store.durable_collection(EDITIONS).update_one(
        doc!{"_id":&input.edition,"receipt.origin":site(&app)?,"$or":[{"receipt.approval.account":&caller},{"receipt.representative":&caller}]},
        doc!{"$set":{"revoked":true}}).await?;
    if result.matched_count != 1 {
        return Err(MISSING);
    }
    review::revoke(&app, &input.edition).await?;
    Ok(Json(json!({"revoked":true})))
}

// verus-boundary e21241b97c684a58df37724ad56f7cc6314a7996ae22dab801bd85fb07214b78 Decode the majority-read approval for this account and site and recompute its immutable identifier.
async fn receipt(app: &App, id: &str, account: &str) -> Result<(Receipt, bool)> {
    let row = app
        .store
        .durable_collection(EDITIONS)
        .find_one(doc! {"_id":id,
        "receipt.origin":site(app)?,"receipt.approval.account":account})
        .await?
        .ok_or(MISSING)?;
    let data = row.get_document("receipt").map_err(|_| CONFLICT)?;
    let receipt: Receipt = bson::deserialize_from_document(data.clone()).map_err(|_| CONFLICT)?;
    if receipt.id() != id {
        return Err(CONFLICT);
    }
    Ok((receipt, !row.contains_key("revoked")))
}

/// Hand off one ordered submission. Idempotent repeats return the original handle.
#[utoipa::path(post,path="/api/v1/account/zenodo-submissions",operation_id="submitZenodoEditions",
    security(("NyxIDProxy"=[], "NyxIDDelegation"=[]), ("NyxIDProxy"=[], "NyxIDForwardedBearer"=[])), request_body=Editions,
    responses((status=200,description="Original batch handle, not a publication receipt"),(status=409,description="Invalid submission scope")))]
// verus-boundary d3d0fb3f14e8a1d118014b82bf8dc256f38ed3b2ef7a53e804076fefcca8f788 Authenticate the submitting account and store the ordered set exactly once, then wake the local background consumer.
pub(crate) async fn submit(
    State(app): State<App>,
    h: HeaderMap,
    Json(input): Json<Editions>,
) -> Result<Json<Value>> {
    let account = participant(&app, &h).await?;
    let batch = accept(&app, account, input.editions).await?;
    Ok(Json(json!({"batch":batch})))
}

// verus-boundary 767088c25d7c53a303b24934c0b505617b20a4afd61d6da009c532cc584fc188 Bind all receipt IDs to the same caller and uploader, then use the unique batch and multikey indexes to reject overlap.
async fn accept(app: &App, account: String, editions: Vec<String>) -> Result<String> {
    let origin = site(app)?.to_owned();
    if editions.is_empty() || editions.len() > 100 {
        return Err(INVALID);
    }
    let mut uploader = String::new();
    let mut items = doc! {};
    let mut received = Vec::new();
    let mut from_github = false;
    let mut works = std::collections::HashSet::new();
    for id in &editions {
        if !proofs::evidence_id(proofs::EvidenceId::Digest, id) || items.contains_key(id) {
            return Err(INVALID);
        }
        let (r, active) = receipt(app, id, &account).await?;
        if r.registry.as_ref().is_some_and(|registry| {
            app.zenodo
                .as_ref()
                .is_none_or(|config| &config.origin != registry)
        }) {
            return Err(CONFLICT);
        }
        let a = &r.approval;
        if a.work.get("github_pull").is_some() {
            if editions.len() != 1 || account != release::source_key(&a.work) {
                return Err(CONFLICT);
            }
            from_github = true;
        }
        if uploader.is_empty() {
            uploader = a.uploader.clone()
        }
        if uploader != a.uploader
            || !works.insert(a.work["work"].as_str().ok_or(CONFLICT)?.to_owned())
        {
            return Err(CONFLICT);
        }
        items.insert(id,doc!{"problem":a.work["problem"].as_str().ok_or(CONFLICT)?,
            "commit":a.work["commit"].as_str().ok_or(CONFLICT)?,"title":a.work["title"].as_str().ok_or(CONFLICT)?,
            "state":if active {"pending"}else{"revoked"}});
        received.push((r, active));
    }
    let mut batch = Submission {
        id: String::new(),
        account,
        origin,
        uploader,
        editions,
    };
    batch.id = batch.identity();
    if !batch.valid() {
        return Err(CONFLICT);
    }
    let collection = app.store.durable_collection(BATCHES);
    ledger::prepare(app).await?;
    if collection
        .find_one(batch.filter())
        .projection(doc! {"reviewIntake":1})
        .await?
        .is_some_and(|row| !row.contains_key("reviewIntake"))
    {
        return Ok(batch.id);
    }
    for (id, (r, active)) in batch.editions.iter().zip(&received) {
        if !active {
            return Err(CONFLICT);
        }
        if app.zenodo.is_some() {
            r.validate(app)?;
            review::current_submission(app, r).await?;
        }
        review::compatible(app, id, r).await?;
    }
    let inserted = collection
        .update_one(
            batch.filter(),
            doc! {"$setOnInsert":{
            "items":items,"createdAt":DateTime::now(),"queued":false,"reviewIntake":true,"githubRelease":from_github}},
        )
        .upsert(true)
        .await;
    match inserted {
        Err(e) if store::duplicate_key(&e) => {
            if collection.find_one(batch.filter()).await?.is_none() {
                return Err(CONFLICT);
            }
        }
        Err(e) => return Err(e.into()),
        _ => {}
    }
    let mut failure = None;
    for (id, (r, active)) in batch.editions.iter().zip(received) {
        if let Err(e) = review::admit(app, &batch, id, &r, active).await {
            failure = Some(e)
        }
    }
    if let Some(e) = failure {
        return Err(e);
    }
    collection
        .update_one(batch.filter(), doc! {"$unset":{"reviewIntake":""}})
        .await?;
    Ok(batch.id)
}

/// Resume the same submission without changing the edition list.
#[utoipa::path(post,path="/api/v1/account/zenodo-submissions/resume",operation_id="resumeZenodoSubmission",
    security(("NyxIDProxy"=[], "NyxIDDelegation"=[]), ("NyxIDProxy"=[], "NyxIDForwardedBearer"=[])), request_body=Batch,
    responses((status=202,description="Reconciliation requested for original batch"),(status=404,description="No matching submission")))]
// verus-boundary 7dcc5ae3fd5ac99205207af94514b8080efa28669d5ec35c4e5df2cac29cdf95 Queue only the caller's existing incomplete submission, never accept another manifest on recovery.
pub(crate) async fn resume(
    State(app): State<App>,
    h: HeaderMap,
    Json(input): Json<Batch>,
) -> Result<StatusCode> {
    let account = participant(&app, &h).await?;
    let row = app
        .store
        .durable_collection(BATCHES)
        .update_one(
            doc! {"_id":input.batch,"account":account,
            "origin":site(&app)?,"platform":REVIEWED,"done":{"$ne":true}},
            doc! {"$set":{"queued":true}},
        )
        .await?;
    if row.matched_count == 0 {
        return Err(MISSING);
    }
    app.zenodo_wakeup.notify_one();
    Ok(StatusCode::ACCEPTED)
}

/// Private, credential-free publication state. Only verified records expose a DOI.
#[utoipa::path(get,path="/api/v1/account/zenodo-submissions",operation_id="getZenodoSubmissions",
    security(("NyxIDProxy"=[]),("BrowserSession"=[])),
    responses((status=200,description="Account batches in submission order")))]
// verus-boundary cf8dc2607d84ebf872300d005f01054db7ec37d868e4c55bac76f9e7ddf39c36 Restrict the MongoDB projection to the original account and expose ordered task status without grants or private approvals.
pub(crate) async fn progress(State(app): State<App>, h: HeaderMap) -> Result<Json<Value>> {
    let (issuer, subject, _) = auth::paper_principal(&app, &h, &Method::GET, false).await?;
    let account = auth::account_key(&issuer, &subject);
    let origin = site(&app)?;
    let mut rows = app
        .store
        .durable_collection(BATCHES)
        .aggregate([
            doc! {"$match":{"account":&account,"origin":origin,"platform":REVIEWED}},
            doc! {"$unionWith":{"coll":HISTORY,"pipeline":[
                {"$match":{"account":&account,"origin":origin,"platform":true}}
            ]}},
            doc! {"$sort":{"createdAt":-1,"_id":1}},
        ])
        .await?;
    let mut batches = Vec::new();
    while let Some(row) = rows.try_next().await? {
        let b: Submission = bson::deserialize_from_document(row.clone()).map_err(|_| CONFLICT)?;
        if !b.valid() {
            return Err(CONFLICT);
        }
        let items = row.get_document("items").map_err(|_| CONFLICT)?;
        let mut output = Vec::new();
        let statuses = review::statuses(&app, &b).await?;
        let mut phase = "completed";
        for id in &b.editions {
            let item = items.get_document(id).map_err(|_| CONFLICT)?;
            let state = item.get_str("state").map_err(|_| CONFLICT)?;
            let info = statuses.get(id);
            let state = if state == "verified" {
                state
            } else {
                info.and_then(|v| v.get_str("status").ok()).unwrap_or(state)
            };
            let mut public = json!({"problem":item.get_str("problem").map_err(|_|CONFLICT)?,
                "commit":item.get_str("commit").map_err(|_|CONFLICT)?,
                "title":item.get_str("title").map_err(|_|CONFLICT)?,"state":state});
            public["executionStatus"] = json!(info.and_then(|v| v.get_str("executionStatus").ok()));
            public["repository"] = json!(info.and_then(|v| v.get_str("repository").ok()));
            public["recordOrigin"] = json!(info
                .and_then(|v| v.get_str("service").ok())
                .or_else(|| app.zenodo.as_ref().map(|v| v.origin.as_str())));
            if let Some(pr) = info.and_then(|v| v.get_i64("pull").ok()) {
                public["pull"] = json!(pr);
            }
            if state == "verified" {
                public["doi"] = json!(item
                    .get_str("doi")
                    .ok()
                    .or_else(|| info.and_then(|v| v.get_str("doi").ok()))
                    .ok_or(CONFLICT)?);
            } else if matches!(state, "pending" | "claimed" | "approved" | "publishing") {
                phase = "submitted";
            } else if phase == "completed" {
                phase = "paused";
            }
            output.push(public);
        }
        batches.push(json!({"batch":b.id,"phase":phase,"items":output}));
    }
    Ok(Json(json!({"batches":batches})))
}

pub(crate) use ledger::run_pending;
#[cfg(test)]
#[path = "../tests/zenodo.rs"]
mod tests;
