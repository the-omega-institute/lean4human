//! A verified inventory owns its ordered plan and progress. Each new problem owns
//! its immutable origin and the unique keys that make delivery safe to repeat.
use super::milestone;
use crate::publication_policy::{self, paper_execution as policy};
use crate::{problems, publishing, store, ApiError, App, Result, StatusCode};
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, oid::ObjectId, Document},
    options::IndexOptions,
    Collection, IndexModel,
};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use summer::tracing;

const INVALID: ApiError = ApiError(StatusCode::CONFLICT, "paper_plan_invalid");
const DUPLICATE: ApiError = ApiError(StatusCode::CONFLICT, "paper_problem_requires_deduplication");
const MISSING_LOCAL: ApiError = ApiError(StatusCode::CONFLICT, "paper_local_problem_unavailable");
const PAUSED: ApiError = ApiError(StatusCode::CONFLICT, "paper_execution_paused");

fn field<'a>(row: &'a Document, name: &str) -> Result<&'a str> {
    row.get_str(name).map_err(|_| INVALID)
}

struct Item {
    receipt: Document,
    draft: Option<Document>,
}

fn prepare(round: &Document) -> Result<Vec<Item>> {
    let round_id = round.get_object_id("_id").map_err(|_| INVALID)?;
    let identity = field(round, "paperIdentity")?;
    let url = field(round, "sourceUrl")?;
    let digest = field(round, "sourceSha256")?;
    let points = round.get_array("points").map_err(|_| INVALID)?;
    if points.is_empty() || points.len() > 512 {
        return Err(INVALID);
    }
    let mut items = Vec::with_capacity(points.len());
    let mut locators = HashMap::new();
    let mut statements = HashMap::new();
    let mut targets = HashSet::new();
    let mut dependencies = Vec::with_capacity(points.len());
    for point in points {
        let point = point.as_document().ok_or(INVALID)?;
        let locator = field(point, "locator")?;
        let statement = field(point, "statement")?;
        let decision = point.get_document("disposition").map_err(|_| INVALID)?;
        let kind = field(decision, "kind")?;
        let mut receipt = doc! {"locator":locator, "kind":kind};
        if locators.insert(locator, items.len()).is_some() {
            return Err(INVALID);
        }
        let statement_key =
            crate::auth::sha256(&statement.split_whitespace().collect::<Vec<_>>().join(" "));
        if matches!(kind, "local" | "external" | "create") {
            if let Some(previous) = statements.insert(statement_key.clone(), kind) {
                if previous == "create" || kind == "create" {
                    return Err(DUPLICATE);
                }
            }
        }
        let mut draft = None;
        let mut parent = None;
        match kind {
            "create" => {
                // The full statement includes the assumptions. A textual match
                // can stop a creation, but cannot establish semantic equivalence.
                let payload = decision.get_document("publication").map_err(|_| INVALID)?;
                let mut row =
                    publishing::paper_publication(payload, round, point, ObjectId::new())?;
                if row.get_str("statement").ok() != Some(statement) {
                    return Err(INVALID);
                }
                let review = publishing::paper_review::attestation(round, point)?;
                if !targets.insert(field(&review, "targetDigest")?.to_owned()) {
                    return Err(DUPLICATE);
                }
                row.insert("paperPreReview", review);

                // Ordinary direct publication keys are serialized JSON arrays.
                let request = format!(
                    "paper:{}",
                    crate::auth::sha256(
                        &serde_json::json!([identity, locator.trim().to_lowercase()]).to_string()
                    )
                );
                row.extend(doc!{"publicationRequest":request, "paperStatementKey":statement_key,
                    "paperOrigin": {"roundId":round_id.to_hex(),"paperIdentity":identity,"sourceSha256":digest,
                        "sourceUrl":url,"locator":locator,"quote":field(point,"quote")?,"statement":statement,
                        "form":field(point,"form")?, "disposition":decision}});
                draft = Some(row);
            }
            "local" => {
                let target = field(decision, "target")?;
                if !crate::problem_ids::valid(target) {
                    return Err(MISSING_LOCAL);
                }
                receipt.insert("problemId", target);
            }
            "external" => {
                let target = field(decision, "target")?;
                let url = url::Url::parse(target).map_err(|_| INVALID)?;
                if url.scheme() != "https"
                    || url.host_str().is_none()
                    || !url.username().is_empty()
                    || url.password().is_some()
                {
                    return Err(INVALID);
                }
                receipt.insert("target", target);
            }
            "derived" => {
                let target = field(decision, "target")?;
                parent = Some(target);
                receipt.insert("target", target);
            }
            "uncertain" => return Err(ApiError(StatusCode::CONFLICT, "paper_point_unresolved")),
            _ => return Err(INVALID),
        }
        dependencies.push(parent);
        items.push(Item { receipt, draft });
    }
    let parents = dependencies
        .into_iter()
        .map(|target| {
            target
                .map(|locator| locators.get(locator).copied().ok_or(INVALID))
                .transpose()
        })
        .collect::<Result<Vec<_>>>()?;
    if !(0..parents.len()).all(|start| policy::resolves(&parents, start)) {
        return Err(INVALID);
    }
    Ok(items)
}

// An existing draft may already have been edited or published since the initial
// insertion. Compare the stored origin and return its real ID without editing it.
async fn inspect_draft(c: &Collection<Document>, draft: &Document) -> Result<Option<Document>> {
    let request = field(draft, "publicationRequest")?;
    if let Some(own) = c
        .find_one(doc! {"publicationRequest":request})
        .projection(doc! {"paperOrigin":1,"problemId":1,"stage":1,"frozen":1})
        .await?
    {
        let same = own.get("paperOrigin") == draft.get("paperOrigin")
            && own.get("frozen") == draft.get("frozen");
        return match publication_policy::id_collision(Some(own), same) {
            publication_policy::Collision::Replay(issued) => Ok(Some(issued)),
            _ => Err(DUPLICATE),
        };
    }
    let origin = draft.get_document("paperOrigin").map_err(|_| INVALID)?;
    let statement = field(draft, "statement")?;
    let target = field(
        draft.get_document("paperPreReview").map_err(|_| INVALID)?,
        "targetDigest",
    )?;
    let lean = field(
        draft.get_document("frozen").map_err(|_| INVALID)?,
        "leanStatement",
    )?;
    let other = c.find_one(doc!{"publicationRequest":{"$ne":request}, "$or":[
        {"paperStatementKey":field(draft,"paperStatementKey")?},
        {"statement":statement}, {"frozen.statement":statement},
        {"paperPreReview.targetDigest":target},{"sourceReview.targetDigest":target},{"target.digest":target},
        {"frozen.leanStatement":lean, "frozen.leanInputKind":draft.get_document("frozen").map_err(|_|INVALID)?.get("leanInputKind")},
        {"references":{"$elemMatch":{"url":{"$in":[field(origin,"paperIdentity")?,field(origin,"sourceUrl")?]},"locator":field(origin,"locator")?}}}
    ]}).projection(doc!{"_id":1}).await?;
    if other.is_some() {
        return Err(DUPLICATE);
    }
    Ok(None)
}

async fn insert_numbered(c: &Collection<Document>, source: &Document) -> Result<Document> {
    let mut row = source.clone();
    let id = row.get_object_id("_id").map_err(|_| INVALID)?;
    for (name, prefix) in crate::problem_ids::candidates(id, field(source, "statementSlug")?) {
        row.insert("problemId", name);
        row.insert("problemIdPrefix", prefix);
        match c.insert_one(&row).await {
            Ok(_) => return Ok(row),
            Err(error) if store::duplicate_key(&error) => {
                if let Some(written) = inspect_draft(c, source).await? {
                    return Ok(written);
                }
                // Only a public number prefix collided. Continue with its longer suffix.
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "problem_id_unavailable",
    ))
}

async fn handle_item(c: &Collection<Document>, item: &Item, commit: bool) -> Result<Document> {
    let mut receipt = item.receipt.clone();
    if let Some(draft) = &item.draft {
        let found = inspect_draft(c, draft).await?;
        let row = match policy::draft(found, commit) {
            policy::Draft::Reuse(existing) => Some(existing),
            policy::Draft::Insert => Some(insert_numbered(c, draft).await?),
            policy::Draft::Skip => None,
        };
        if let Some(row) = row {
            receipt.insert(
                "draftId",
                row.get_object_id("_id").map_err(|_| INVALID)?.to_hex(),
            );
            receipt.insert("problemId", field(&row, "problemId")?);
            receipt.insert("publicationStage", field(&row, "stage")?);
        }
    } else if let Ok(id) = receipt.get_str("problemId") {
        let mut ready = problems::ready();
        ready.insert("problemId", id);
        if c.find_one(ready)
            .projection(doc! {"_id":1})
            .await?
            .is_none()
        {
            return Err(MISSING_LOCAL);
        }
    }
    Ok(receipt)
}

async fn hold(
    c: &Collection<Document>,
    filter: Document,
    error: ApiError,
    locator: Option<&str>,
) -> Result<()> {
    // Storage outages are retried by the recovery pass and preserve the intent.
    if error.0.is_server_error() {
        return Err(error);
    }
    let id = filter.get_object_id("_id").map_err(|_| INVALID)?;
    let changed = c.update_one(
        filter,
        doc! {"$set":{"status":"blocked","active":false,"blockedReason":error.1,"blockedLocator":locator},
        "$push":{"milestones":milestone("blocked")},"$unset":{"writingPoint":""}},
    )
    .await?;
    if changed.modified_count == 1 {
        tracing::warn!(event="paper_plan_state", round_id=%id, status="blocked", code=error.1);
    }
    Ok(())
}

fn executable_rounds() -> Document {
    doc! {"active":true,"status":{"$in":["verified","materializing"]}}
}

pub(crate) async fn execute(a: &App, id: ObjectId) -> Result<()> {
    let papers = super::collection(a).await?;
    let mut selection = executable_rounds();
    selection.insert("_id", id);
    let Some(round) = papers.find_one(selection).await? else {
        return Ok(());
    };
    let selected = if round.contains_key("decisionSlot") {
        Some(super::decision::owns(a, &round).await?)
    } else {
        None
    };
    let status = field(&round, "status")?;
    if !policy::admitted(
        round.get_bool("active").ok() == Some(true),
        matches!(status, "verified" | "materializing"),
        selected,
    ) {
        return Err(INVALID);
    }
    let base = doc! {"_id":id,"active":true,"status":status};
    let items = match prepare(&round) {
        Ok(items) => items,
        Err(error) => return hold(papers, base, error, None).await,
    };
    let problems = a.store.problems().await?;
    if items.iter().any(|i| i.draft.is_some()) {
        a.store
            .paper_draft_index
            .get_or_try_init(|| async {
                let unique = |key: &str, name: &str| {
                    IndexModel::builder()
                        .keys(doc! {key:1})
                        .options(
                            IndexOptions::builder()
                                .name(name.to_owned())
                                .unique(true)
                                .partial_filter_expression(doc! {key:{"$type":"string"}})
                                .build(),
                        )
                        .build()
                };
                problems
                    .create_indexes([
                        unique("paperStatementKey", "unique_paper_statement"),
                        unique("paperPreReview.targetDigest", "unique_paper_target"),
                    ])
                    .await?;
                Ok::<_, ApiError>(())
            })
            .await?;
    }
    if status == "verified" {
        for item in &items {
            if let Err(error) = handle_item(problems, item, false).await {
                return hold(papers, base, error, item.receipt.get_str("locator").ok()).await;
            }
        }
        let changed = papers
            .update_one(
                base,
                doc! {"$set":{"status":"materializing","planResults":[],"planCursor":0},"$push":{"milestones":milestone("materializing")}},
            )
            .await?;
        if changed.matched_count == 0 {
            return Ok(());
        }
        tracing::info!(event="paper_plan_state", round_id=%id, status="materializing");
    }
    loop {
        let active = doc! {"_id":id,"status":"materializing","active":true};
        let Some(state) = papers
            .find_one(active.clone())
            .projection(doc! {"planCursor":1,"writingPoint":1,"pauseRequested":1,
            "receiptCount":{"$cond":[{"$isArray":"$planResults"},{"$size":"$planResults"},-1]}})
            .await?
        else {
            return Ok(());
        };
        let cursor = state.get_i32("planCursor").map_err(|_| INVALID)?;
        let mut progress = active;
        progress.insert("planCursor", cursor);
        let count = state.get_i32("receiptCount").map_err(|_| INVALID)?;
        let intent = match state.get("writingPoint") {
            Some(value) => match value.as_i32() {
                Some(index) => Some(index),
                None => return hold(papers, progress, INVALID, None).await,
            },
            None => None,
        };
        let paused = state.get_bool("pauseRequested").ok() == Some(true);
        if intent.is_none() {
            progress.insert("writingPoint", doc! {"$exists":false});
        }
        let step = policy::step(cursor, count, items.len(), intent, paused);
        // The intention survives a crash between numbering a problem and recording its receipt.
        let next = match step {
            policy::Step::Invalid => return hold(papers, progress, INVALID, None).await,
            policy::Step::Pause => {
                let locator = items
                    .get(cursor as usize)
                    .and_then(|i| i.receipt.get_str("locator").ok());
                return hold(papers, progress, PAUSED, locator).await;
            }
            policy::Step::Complete => {
                progress.insert("pauseRequested", doc! {"$ne":true});
                let completed=papers.update_one(progress, doc! {"$set":{"status":"completed","deliveryPending":items.iter().any(|item|item.draft.is_some())},"$push":{"milestones":milestone("completed")}}).await?;
                if completed.modified_count == 1 {
                    tracing::info!(event="paper_plan_state", round_id=%id, status="completed");
                }
                return Ok(());
            }
            policy::Step::Reserve(next) => {
                progress.insert("pauseRequested", doc! {"$ne":true});
                if papers
                    .update_one(progress.clone(), doc! {"$set":{"writingPoint":cursor}})
                    .await?
                    .matched_count
                    == 0
                {
                    continue;
                }
                next
            }
            policy::Step::Resume(next) => next,
        };
        progress.remove("pauseRequested");
        progress.insert("writingPoint", cursor);
        let item = policy::pending_item(&items, cursor, next).ok_or(INVALID)?;
        let receipt = match handle_item(problems, item, true).await {
            Ok(receipt) => receipt,
            Err(error) => {
                return hold(
                    papers,
                    progress,
                    error,
                    item.receipt.get_str("locator").ok(),
                )
                .await
            }
        };
        let problem = receipt.get_str("problemId").ok().map(str::to_owned);
        let mut saved = doc! {"planCursor":next};
        if item.draft.is_some() {
            saved.insert("deliveryPending", true);
        }
        let update =
            doc! {"$push":{"planResults":receipt},"$set":saved,"$unset":{"writingPoint":""}};
        if papers.update_one(progress, update).await?.modified_count == 1 && item.draft.is_some() {
            if let Some(name) = problem {
                tracing::info!(event="paper_problem_recorded", round_id=%id, problem_id=%name);
            }
        }
    }
}

pub(crate) async fn run_pending(a: &App) {
    loop {
        if let Err(error) = run_due_plans(a).await {
            tracing::error!(event = "paper_plan_recovery_failed", code = error.1);
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

async fn run_due_plans(a: &App) -> Result<()> {
    super::decision::recover(a).await?;
    let mut rows = super::collection(a)
        .await?
        .find(executable_rounds())
        .projection(doc! {"_id":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        let id = row.get_object_id("_id").map_err(|_| INVALID)?;
        if let Err(error) = execute(a, id).await {
            tracing::error!(event = "paper_plan_execution_failed", round_id=%id, code = error.1);
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) async fn run_due(a: &App) -> Result<()> {
    run_due_plans(a).await?;
    if a.problem_provisioner.configured() {
        deliver_pending(a).await?;
    }
    Ok(())
}

// Publication delivery is recoverable independently of issue-number allocation.
// A blocked or returned inventory still owes delivery for every number it issued.
pub(crate) async fn deliver_pending(a: &App) -> Result<()> {
    let papers = super::collection(a).await?;
    let mut plans = papers
        .find(doc! {"status":{"$in":["completed","blocked","returned"]},"deliveryPending":true})
        .projection(doc! {"planResults":1})
        .await?;
    while let Some(plan) = plans.try_next().await? {
        let round = plan.get_object_id("_id").map_err(|_| INVALID)?;
        let results = plan.get_array("planResults").map_err(|_| INVALID)?;
        let mut finished = true;
        for result in results {
            let receipt = result.as_document().ok_or(INVALID)?;
            if field(receipt, "kind")? != "create" {
                continue;
            }
            let id = ObjectId::parse_str(field(receipt, "draftId")?).map_err(|_| INVALID)?;
            let name = field(receipt, "problemId")?;
            let outcome = advance_publication(a, id, name, round).await;
            if crate::provisioning::publisher_retry_at().is_some() {
                return Ok(());
            }
            match outcome {
                Ok(stage) => {
                    finished &= matches!(delivery(&stage), policy::Delivery::Done);
                    if receipt.get_str("publicationStage").ok() != Some(&stage) {
                        let changed = papers.update_one(doc!{"_id":round,"deliveryPending":true,"planResults":{"$elemMatch":{"draftId":id.to_hex(),"publicationStage":receipt.get("publicationStage")}}},
                            doc!{"$set":{"planResults.$.publicationStage":&stage}}).await?;
                        if changed.modified_count == 1 {
                            tracing::info!(event="paper_target_state",round_id=%round,problem_id=name,status=%stage);
                        }
                    }
                }
                Err(error) => {
                    finished = false;
                    tracing::error!(event = "paper_target_delivery_failed", round_id=%round, problem_id=name, code = error.1);
                }
            }
        }
        if finished {
            papers
                .update_one(
                    doc! {"_id":round,"deliveryPending":true,"planResults":{"$not":{"$elemMatch":{"kind":"create","publicationStage":{"$nin":["ready","deleted"]}}}}},
                    doc! {"$set":{"deliveryPending":false}},
                )
                .await?;
        }
    }
    Ok(())
}

fn delivery(stage: &str) -> policy::Delivery {
    policy::delivery(stage == "ready", stage == "deleted", stage == "queued")
}

async fn advance_publication(a: &App, id: ObjectId, name: &str, round: ObjectId) -> Result<String> {
    let collection = a.store.problems().await?;
    let filter = doc! {"_id":id,"problemId":name,"paperOrigin.roundId":round.to_hex()};
    let row = collection.find_one(filter.clone()).await?.ok_or(INVALID)?;
    let stage = field(&row, "stage")?;
    let action = delivery(stage);
    if matches!(action, policy::Delivery::Done) {
        return Ok(stage.to_owned());
    }
    let awaiting = row
        .get_document("provisioning")
        .ok()
        .and_then(|p| p.get_str("step").ok())
        == Some("awaiting_target");
    if awaiting && !row.contains_key("sourceReview") {
        publishing::paper_review::advance(a, &row).await?;
    }
    use crate::provisioning::ResumeError;
    let progress = if matches!(action, policy::Delivery::Start) {
        a.problem_provisioner.start(id).await
    } else {
        a.problem_provisioner.resume(id).await
    };
    if matches!(progress, Err(ResumeError::Database)) {
        return Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "paper_publication_unavailable",
        ));
    }
    let current = collection
        .find_one(filter)
        .projection(doc! {"stage":1})
        .await?
        .ok_or(INVALID)?;
    Ok(field(&current, "stage")?.to_owned())
}
