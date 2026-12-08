//! Random invitations and immutable, account-bound review receipts.
use super::*;
use mongodb::bson::{Bson, DateTime};

#[path = "governance.rs"]
mod governance;
pub(super) use governance::{account_status, can_report_concern, submission_limit};

pub(super) const REVIEWABLE: [&str; 2] = ["pending", "adjudicating"];
const DAY_MS: i64 = 86_400_000;
const REVOKED: ApiError = ApiError(StatusCode::FORBIDDEN, "paper_participation_restricted");

fn date_after(now: DateTime, delay: i64) -> DateTime {
    DateTime::from_millis(now.timestamp_millis() + delay)
}
fn text_field<'a>(row: &'a Document, key: &str) -> Result<&'a str> {
    row.get_str(key).map_err(|_| DATA)
}
fn docs<'a>(row: &'a Document, field: &str) -> Result<Vec<&'a Document>> {
    match row.get(field) {
        None => Ok(Vec::new()),
        Some(Bson::Array(values)) => values.iter().map(|v| v.as_document().ok_or(DATA)).collect(),
        _ => Err(DATA),
    }
}
pub(crate) fn threshold(row: &Document) -> Result<usize> {
    if !row.contains_key("decisionSlot") {
        return Ok(3);
    }
    row.get_i32("approvalThreshold")
        .ok()
        .filter(|n| *n >= 1)
        .map(|n| n as usize)
        .ok_or(DATA)
}

pub(super) async fn authors(rounds: &Collection<Document>, row: &Document) -> Result<Vec<String>> {
    let mut authors = HashSet::from([text_field(row, "owner")?.to_owned()]);
    let mut seen = HashSet::new();
    let mut previous = std::borrow::Cow::Borrowed(row);
    loop {
        if let Ok(saved) = previous.get_array("reviewAuthors") {
            for author in saved {
                authors.insert(author.as_str().ok_or(DATA)?.to_owned());
            }
            break;
        }
        let Ok(prior) = previous.get_str("supersedes") else {
            break;
        };
        if !seen.insert(prior.to_owned()) {
            return Err(DATA);
        }
        previous = std::borrow::Cow::Owned(
            rounds
                .find_one(doc! {"_id":parse_id(prior)?})
                .projection(doc! {"owner":1,"supersedes":1,"reviewAuthors":1})
                .await?
                .ok_or(DATA)?,
        );
        authors.insert(text_field(&previous, "owner")?.to_owned());
    }
    let mut result: Vec<_> = authors.into_iter().collect();
    result.sort();
    Ok(result)
}

// A winner remains bound to its decision slot after execution, moderation or
// a retry. This also closes candidates inserted concurrently with that decision.
pub(super) async fn retire_competitors(rounds: &Collection<Document>) -> Result<()> {
    let mut competing = rounds.aggregate([
        doc!{"$match":{"decisionSlot":{"$type":"string"},"status":{"$in":REVIEWABLE.to_vec()}}},
        doc!{"$lookup":{"from":"papers","localField":"decisionSlot","foreignField":"decisionSlot",
            "pipeline":[{"$match":{"decisionWinner":true}},{"$project":{"_id":1}}],"as":"selected"}},
        doc!{"$match":{"selected.0":{"$exists":true}}},
        doc!{"$project":{"_id":1,"approvals":1,"approvalThreshold":1}}
    ]).await?;
    while let Some(row) = competing.try_next().await? {
        let oid = row.get_object_id("_id").map_err(|_| DATA)?;
        if rounds.update_one(doc!{"_id":oid,"status":{"$in":REVIEWABLE.to_vec()}},
            doc!{"$set":{"status":"superseded","active":false,"tickets":[]},"$inc":{"reviewRevision":1_i64}}).await?.modified_count == 1 {
            summer::tracing::info!(event="paper_review_state", round_id=%oid, status="superseded", approvals=row.get_i32("approvals").unwrap_or(0), threshold=row.get_i32("approvalThreshold").map_err(|_|DATA)?);
        }
    }
    Ok(())
}
fn revision(row: &Document) -> Result<Document> {
    let mut filter =
        doc! {"_id":row.get_object_id("_id").map_err(|_|DATA)?, "status":text_field(row,"status")?};
    filter.insert(
        "reviewRevision",
        row.get("reviewRevision")
            .cloned()
            .unwrap_or_else(|| Bson::Document(doc! {"$exists":false})),
    );
    Ok(filter)
}
fn reviewers(a: &App) -> Collection<Document> {
    a.store.durable_collection("paperReviewers")
}
pub(super) async fn indexes(a: &App, rounds: &Collection<Document>) -> Result<()> {
    rounds
        .create_index(
            IndexModel::builder()
                .keys(doc! {"decisionSlot":1})
                .options(
                    IndexOptions::builder()
                        .name("unique_paper_decision".to_owned())
                        .unique(true)
                        .partial_filter_expression(doc! {"decisionWinner":true})
                        .build(),
                )
                .build(),
        )
        .await?;
    rounds.create_index(IndexModel::builder().keys(doc!{"tickets.account":1}).options(
        IndexOptions::builder().unique(true).partial_filter_expression(doc!{"tickets.account":{"$exists":true},"status":{"$in":REVIEWABLE.to_vec()}}).build()
    ).build()).await?;
    rounds
        .create_index(
            IndexModel::builder()
                .keys(doc! {"tickets.expiresAt":1})
                .build(),
        )
        .await?;
    reviewers(a)
        .create_index(
            IndexModel::builder()
                .keys(doc! {"availableUntil":1})
                .options(IndexOptions::builder().expire_after(Duration::ZERO).build())
                .build(),
        )
        .await?;
    governance::indexes(a).await
}

async fn principal(a: &App, h: &HeaderMap, agent_only: bool) -> Result<String> {
    let (issuer, sub, _) = auth::paper_principal(a, h, &Method::POST, agent_only).await?;
    Ok(account_key(&issuer, &sub))
}

async fn own_assignment(
    rounds: &Collection<Document>,
    key: &str,
    now: DateTime,
) -> Result<Option<Value>> {
    let Some(row)=rounds.find_one(doc!{"status":{"$in":REVIEWABLE.to_vec()},"tickets":{"$elemMatch":{"account":key,"expiresAt":{"$gt":now}}}}).await? else {return Ok(None)};
    let tickets = docs(&row, "tickets")?;
    let ticket = tickets
        .iter()
        .find(|t| t.get_str("account").ok() == Some(key))
        .ok_or(DATA)?;
    let objection = row
        .get_document("objection")
        .ok()
        .and_then(|v| v.get_document("report").ok());
    Ok(Some(
        json!({"paper":view(&row)?,"assignmentId":text_field(ticket,"id")?,
        "expiresAt":ticket.get_datetime("expiresAt").map_err(|_|DATA)?.try_to_rfc3339_string().map_err(|_|DATA)?,
        "objection":objection}),
    ))
}

/// Draw a round and then draw eligible accounts from the currently available pool.
/// Invitations live in the round, so a report and its consumed seat share a CAS.
async fn distribute(a: &App, rounds: &Collection<Document>, now: DateTime) -> Result<()> {
    rounds
        .update_many(
            doc! {"status":{"$in":REVIEWABLE.to_vec()},"tickets.expiresAt":{"$lte":now}},
            doc! {"$pull":{"tickets":{"expiresAt":{"$lte":now}}},"$inc":{"reviewRevision":1_i64}},
        )
        .await?;
    let candidate = doc! {"$or":[{"status":"pending","$expr":{"$lt":[
    {"$add":[{"$size":{"$ifNull":["$tickets",[]]}},{"$ifNull":["$approvals",0]}]},{"$ifNull":["$approvalThreshold",3]}]}},
    {"status":"adjudicating","tickets.0":{"$exists":false}}]};
    let Some(row) = rounds
        .aggregate([doc! {"$match":candidate}, doc! {"$sample":{"size":1}}])
        .await?
        .try_next()
        .await?
    else {
        return Ok(());
    };
    let mut excluded = if row.contains_key("decisionSlot") {
        authors(rounds, &row).await?
    } else {
        vec![text_field(&row, "owner")?.to_owned()]
    };
    for entry in docs(&row, "votes")?
        .into_iter()
        .chain(docs(&row, "tickets")?)
    {
        excluded.push(text_field(entry, "account")?.to_string());
    }
    let tickets = docs(&row, "tickets")?;
    let capacity = if row.get_str("status").ok() == Some("adjudicating") {
        1
    } else {
        threshold(&row)? as i32 - row.get_i32("approvals").unwrap_or(0) - tickets.len() as i32
    };
    if capacity <= 0 {
        return Ok(());
    }
    let candidates:Vec<Document>=reviewers(a).aggregate([
        doc!{"$match":{"_id":{"$nin":excluded},"availableUntil":{"$gt":now}}},
        doc!{"$lookup":{"from":"papers","localField":"_id","foreignField":"tickets.account",
            "pipeline":[{"$match":{"status":{"$in":REVIEWABLE.to_vec()}}},{"$project":{"_id":1}}],"as":"busy"}},
        doc!{"$match":{"busy.0":{"$exists":false}}},doc!{"$sample":{"size":capacity}}
    ]).await?.try_collect().await?;
    let mut invitations = Vec::new();
    for candidate in candidates {
        let key = text_field(&candidate, "_id")?;
        if governance::restriction(a, key).await? == "normal" {
            invitations.push(doc!{"account":key,"id":ObjectId::new().to_hex(),"issuedAt":now,"expiresAt":date_after(now,DAY_MS)});
        }
    }
    if !invitations.is_empty() {
        match rounds
            .update_one(
                revision(&row)?,
                doc! {"$push":{"tickets":{"$each":invitations}},"$inc":{"reviewRevision":1_i64}},
            )
            .await
        {
            Ok(_) => {}
            Err(e) if store::duplicate_key(&e) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[utoipa::path(post,path="/api/v1/papers/review-task",operation_id="claimIndependentPaperReview",security(("NyxIDProxy"=[])),responses((status=200,description="Register availability for 24 hours. Returns the same random assignment until expiry, or a null paper if no assignment is ready.")))]
async fn claim(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>> {
    let key = principal(&a, &h, true).await?;
    let rounds = collection(&a).await?;
    if governance::restriction(&a, &key).await? != "normal" {
        return Err(REVOKED);
    }
    let now = DateTime::now();
    if let Some(task) = own_assignment(rounds, &key, now).await? {
        return Ok(Json(task));
    }
    let pool = reviewers(&a);
    let filter = doc! {"_id":&key};
    let update = doc! {"$set":{"availableUntil":date_after(now,DAY_MS)}};
    match pool
        .update_one(filter.clone(), update.clone())
        .upsert(true)
        .await
    {
        Err(e) if store::duplicate_key(&e) => {
            pool.update_one(filter, update).await?;
        }
        other => {
            other?;
        }
    }
    distribute(&a, rounds, now).await?;
    Ok(Json(
        own_assignment(rounds, &key, now)
            .await?
            .unwrap_or_else(|| json!({"paper":null})),
    ))
}

fn replay(row: &Document, account: &str, report: &Document) -> Result<Option<Json<Value>>> {
    if let Some(ballot) = docs(row, "votes")?
        .into_iter()
        .find(|v| v.get_str("account").ok() == Some(account))
    {
        if ballot.get_document("report").ok() != Some(report) {
            return Err(STALE);
        }
        return Ok(Some(Json(json!({"recorded":true}))));
    }
    Ok(None)
}

#[utoipa::path(post,path="/api/v1/papers/reviews",operation_id="reviewPaperInventory",request_body=PaperReport,security(("NyxIDProxy"=[])),responses((status=200,description="Assigned report recorded. Adjudication requires a response to the anonymous objection."),(status=409,description="Expired, changed or unassigned round")))]
async fn review(
    State(a): State<App>,
    h: HeaderMap,
    Json(report): Json<PaperReport>,
) -> Result<Json<Value>> {
    let key = principal(&a, &h, true).await?;
    let rounds = collection(&a).await?;
    let oid = parse_id(&report.paper_id)?;
    let submitted = serialize_to_document(&report).map_err(|_| BAD)?;
    // At most three active seats compete within the current phase. Refresh only after a failed CAS.
    for _ in 0..4 {
        let row = rounds.find_one(doc! {"_id":oid}).await?.ok_or(STALE)?;
        if let Some(receipt) = replay(&row, &key, &submitted)? {
            return Ok(receipt);
        }
        if governance::restriction(&a, &key).await? != "normal" {
            return Err(REVOKED);
        }
        let state = text_field(&row, "status")?;
        if !REVIEWABLE.contains(&state) || text_field(&row, "owner")? == key {
            return Err(STALE);
        }
        let now = DateTime::now();
        let tickets = docs(&row, "tickets")?;
        if !tickets.iter().any(|t| {
            t.get_str("account").ok() == Some(&key)
                && t.get_str("id").ok() == Some(&report.assignment_id)
                && t.get_datetime("expiresAt")
                    .ok()
                    .is_some_and(|deadline| *deadline > now)
        }) {
            return Err(STALE);
        }
        let adjudicating = state == "adjudicating";
        if adjudicating != report.objection_response.is_some()
            || report
                .objection_response
                .as_deref()
                .is_some_and(|s| !checked_text(s, 2048))
        {
            return Err(BAD);
        }
        let has_slot = row.contains_key("decisionSlot");
        if has_slot && authors(rounds, &row).await?.contains(&key) {
            return Err(STALE);
        }
        let required = threshold(&row)?;
        let yes = approves(&report, &row, &key)?;
        let prior = docs(&row, "votes")?;
        // Reject an oversize stream of disputed reports before the BSON document limit.
        // Nonconverging rounds return their accumulated evidence for a new submission.
        let total_bytes = prior
            .iter()
            .try_fold(submitted_size(&submitted)?, |total, v| {
                Ok::<_, ApiError>(
                    total + submitted_size(v.get_document("report").map_err(|_| DATA)?)?,
                )
            })?;
        let approvals = prior
            .iter()
            .filter(|v| v.get_bool("approved").ok() == Some(true))
            .count()
            + usize::from(yes);
        let mut remaining: Vec<Document> = tickets
            .into_iter()
            .filter(|t| t.get_str("id").ok() != Some(&report.assignment_id))
            .cloned()
            .collect();
        let mut set = doc! {"approvals":approvals as i32};
        let vote = doc! {"id":&report.assignment_id,"account":&key,"approved":yes,"recordedAt":now,"report":submitted.clone()};
        use publication_policy::PaperDecision;
        match publication_policy::paper_decision(
            yes,
            adjudicating,
            approvals,
            required,
            has_uncertain(&row)?,
            total_bytes > 4 * 1024 * 1024 || prior.len() >= required + 5,
        ) {
            PaperDecision::ConfirmObjection => {
                let objector = row.get_document("objection").map_err(|_| DATA)?;
                set.extend(doc!{"status":"changes-requested","active":false,"credits":[text_field(objector,"account")?,&key]});
            }
            PaperDecision::Verify => {
                let mut credits = vec![text_field(&row, "owner")?, &key];
                for prior_vote in &prior {
                    if prior_vote.get_bool("approved").ok() == Some(true) {
                        credits.push(text_field(prior_vote, "account")?);
                    }
                }
                if let Ok(comment_authors) = row.get_array("commentAuthors") {
                    for author in comment_authors {
                        credits.push(author.as_str().ok_or(DATA)?);
                    }
                }
                credits.sort_unstable();
                credits.dedup();
                set.extend(doc! {"status":"verified","credits":credits});
                if has_slot {
                    set.extend(doc! {"decisionWinner":true,"active":true});
                }
            }
            PaperDecision::Return => {
                set.extend(doc! {"status":"changes-requested","active":false});
            }
            PaperDecision::Adjudicate => {
                set.extend(doc! {"status":"adjudicating","objection":vote.clone()});
            }
            PaperDecision::Resume => {
                set.insert("status", "pending");
            }
            PaperDecision::Continue => {}
        }
        if set.contains_key("status") {
            remaining.clear();
        }
        set.insert("tickets", remaining);
        let electing = set.contains_key("decisionWinner");
        let mut saved_status = set.get_str("status").unwrap_or(state).to_owned();
        let mut update = doc! {"$set":set,"$push":{"votes":&vote},"$inc":{"reviewRevision":1_i64}};
        if adjudicating {
            update.insert("$unset", doc! {"objection":""});
        }
        let mut filter = revision(&row)?;
        filter.insert("tickets",doc!{"$elemMatch":{"id":&report.assignment_id,"account":&key,"expiresAt":{"$gt":DateTime::now()}}});
        let result = match rounds.update_one(filter.clone(), update.clone()).await {
            Ok(result) => result,
            Err(error) if electing && store::duplicate_key(&error) => {
                let slot = text_field(&row, "decisionSlot")?;
                let source = text_field(&row, "sourceSha256")?;
                let other = rounds.find_one(doc!{"_id":{"$ne":oid},"$or":[
                    {"decisionSlot":slot,"decisionWinner":true},{"sourceSha256":source,"active":true}]}).projection(doc!{"_id":1}).await?;
                if other.is_none() {
                    return Err(error.into());
                }
                saved_status = "superseded".to_owned();
                update.insert("$set",doc!{"status":"superseded","active":false,"tickets":[],"approvals":approvals as i32});
                rounds.update_one(filter, update).await?
            }
            Err(error) => return Err(error.into()),
        };
        if result.matched_count == 1 {
            summer::tracing::info!(event="paper_review_state", round_id=%oid, status=%saved_status, approvals, threshold=required);
            return Ok(Json(json!({"recorded":true})));
        }
    }
    Err(STALE)
}
fn submitted_size(report: &Document) -> Result<usize> {
    mongodb::bson::serialize_to_vec(report)
        .map(|v| v.len())
        .map_err(|_| DATA)
}

#[derive(OpenApi)]
#[openapi(
    paths(
        claim,
        review,
        governance::concern,
        governance::moderate,
        governance::evidence,
        governance::case_queue,
        governance::sanction,
        governance::appeal,
        governance::resolve
    ),
    components(schemas(
        PaperReport,
        governance::Finding,
        governance::Sanction,
        governance::Reason,
        governance::Resolution
    ))
)]
pub(crate) struct CommunityCatalog;
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/papers/review-task", post(claim))
        .route("/api/v1/papers/reviews", post(review))
        .merge(governance::routes())
}
