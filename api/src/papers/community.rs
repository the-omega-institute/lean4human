//! Pull-based random assignments and immutable, account-bound review receipts.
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

fn revision(row: &Document) -> Result<Document> {
    let mut filter =
        doc! {"_id":row.get_object_id("_id").map_err(|_|DATA)?, "status":text_field(row,"status")?};
    filter.insert("decisionWork", doc! {"$ne":"select"});
    filter.insert(
        "reviewRevision",
        row.get("reviewRevision")
            .cloned()
            .unwrap_or_else(|| Bson::Document(doc! {"$exists":false})),
    );
    Ok(filter)
}
pub(super) async fn indexes(a: &App, rounds: &Collection<Document>) -> Result<()> {
    rounds
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"decisionSlot":1,"status":1})
                .build(),
            IndexModel::builder()
                .keys(doc! {"decisionWork":1})
                .options(IndexOptions::builder().sparse(true).build())
                .build(),
        ])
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
    lease_valid: &Document,
) -> Result<Option<Value>> {
    let Some(row)=rounds.find_one(doc!{"status":{"$in":REVIEWABLE.to_vec()},"tickets":{"$elemMatch":{"account":key,"expiresAt":{"$gt":now}}}}).await? else {return Ok(None)};
    let tickets = docs(&row, "tickets")?;
    let ticket = tickets
        .iter()
        .find(|t| t.get_str("account").ok() == Some(key))
        .ok_or(DATA)?;
    if ticket.get_bool("claimed").ok() != Some(true) {
        // A holder returning from an older release keeps the original ID and expiry.
        // Reserve a current seat if one remains; a live legacy report may still finish either way.
        let mut guard = revision(&row)?;
        guard.insert(
            "tickets",
            doc! {"$elemMatch":{"account":key,"id":text_field(ticket,"id")?,
            "expiresAt":{"$gt":now},"claimed":{"$ne":true}}},
        );
        guard.insert("$expr", doc! {"$and":[lease_valid,open_seat()]});
        rounds
            .update_one(
                guard,
                doc! {"$set":{"tickets.$.claimed":true},"$inc":{"reviewRevision":1_i64}},
            )
            .await?;
    }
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

/// Only tickets issued in response to an active claim reserve capacity. Legacy
/// invitations can still submit their original report until a phase ends.
fn open_seat() -> Document {
    let claimed = doc! {"$size":{"$filter":{
        "input":{"$ifNull":["$tickets",[]]}, "as":"ticket",
        "cond":{"$eq":["$$ticket.claimed",true]}
    }}};
    doc! {"$lt":[claimed,{"$cond":[{"$eq":["$status","adjudicating"]},1,
    {"$subtract":[{"$ifNull":["$approvalThreshold",3]},{"$ifNull":["$approvals",0]}]}]}]}
}

fn claim_candidates(account: &str) -> Document {
    doc! {
        "status":{"$in":REVIEWABLE.to_vec()}, "decisionWork":{"$ne":"select"},
        "owner":{"$ne":account}, "reviewAuthors":{"$ne":account},
        "votes.account":{"$ne":account}, "tickets.account":{"$ne":account},
        "$expr":open_seat()
    }
}

/// Called by the dispatcher for the authenticated request principal only.
pub(crate) async fn claim_for(a: &App, account: &str, valid_until: DateTime) -> Result<Value> {
    if governance::restriction(a, account).await? != "normal" {
        return Err(REVOKED);
    }
    let rounds = collection(a).await?;
    // The dispatcher lease and its expiry are both judged on the MongoDB primary.
    let lease_valid = doc! {"$lt":["$$NOW",valid_until]};
    let now = DateTime::now();
    if let Some(task) = own_assignment(rounds, account, now, &lease_valid).await? {
        return Ok(task);
    }
    rounds
        .update_many(
            doc! {"status":{"$in":REVIEWABLE.to_vec()},"tickets.expiresAt":{"$lte":now},"$expr":&lease_valid},
            doc! {"$pull":{"tickets":{"expiresAt":{"$lte":now}}},"$inc":{"reviewRevision":1_i64}},
        )
        .await?;
    let mut filter = claim_candidates(account);
    let mut omitted = Vec::new();
    loop {
        let candidate = rounds
            .aggregate([
                doc! {"$match":&filter},
                doc! {"$sample":{"size":1}},
                doc! {"$project":{"_id":1,"owner":1,"status":1,"reviewRevision":1,
                "reviewAuthors":1,"decisionSlot":1,"supersedes":1,"leaseValid":&lease_valid}},
            ])
            .await?
            .try_next()
            .await?;
        let Some(row) = candidate else {
            return Ok(
                own_assignment(rounds, account, DateTime::now(), &lease_valid)
                    .await?
                    .unwrap_or_else(|| json!({"paper":null})),
            );
        };
        if !row.get_bool("leaseValid").map_err(|_| DATA)? {
            return Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "paper_dispatch_lease_expired",
            ));
        }
        if row.contains_key("decisionSlot")
            && !row.contains_key("reviewAuthors")
            && authors(rounds, &row)
                .await?
                .iter()
                .any(|author| author == account)
        {
            omitted.push(row.get_object_id("_id").map_err(|_| DATA)?);
            filter.insert("_id", doc! {"$nin":&omitted});
            continue;
        }
        let issued = DateTime::now();
        let ticket = doc! {"account":account,"id":ObjectId::new().to_hex(),"claimed":true,
        "issuedAt":issued,"expiresAt":date_after(issued,DAY_MS)};
        let mut guard = revision(&row)?;
        guard.insert("$expr", &lease_valid);
        let saved = rounds
            .update_one(
                guard,
                doc! {"$push":{"tickets":ticket},"$inc":{"reviewRevision":1_i64}},
            )
            .await;
        match saved {
            Ok(_) => {}
            Err(e) if store::duplicate_key(&e) => {}
            Err(e) => return Err(e.into()),
        }
        if let Some(task) = own_assignment(rounds, account, DateTime::now(), &lease_valid).await? {
            return Ok(task);
        }
    }
}

#[utoipa::path(post,path="/api/v1/papers/review-task",operation_id="claimIndependentPaperReview",security(("NyxIDProxy"=[])),responses((status=200,description="Return the caller's active assignment or assign this caller a random eligible round for 24 hours. A null paper means no eligible round was available.")))]
async fn claim(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>> {
    let account = principal(&a, &h, true).await?;
    Ok(Json(crate::paper_dispatch::claim(&a, &account).await?))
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
    // Re-read after a concurrent revision. The original phase, receipt and expiry
    // decide whether an outstanding legacy or current report can still count.
    loop {
        let row = rounds.find_one(doc! {"_id":oid}).await?.ok_or(STALE)?;
        if let Some(receipt) = replay(&row, &key, &submitted)? {
            if row.get_str("decisionWork").ok() == Some("select") {
                decision::apply(&a, oid).await?;
            }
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
                if has_slot {
                    set.extend(doc! {"decisionWork":"select","qualifiedCredits":credits});
                    remaining.clear();
                } else {
                    set.extend(doc! {"status":"verified","credits":credits});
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
        let electing = set.get_str("decisionWork").ok() == Some("select");
        let saved_status = set.get_str("status").unwrap_or(state).to_owned();
        let mut receipts = doc! {"votes":&vote};
        if let Ok(status) = set.get_str("status") {
            receipts.insert("milestones", milestone(status));
        }
        let mut update = doc! {"$set":set,"$push":receipts,"$inc":{"reviewRevision":1_i64}};
        if adjudicating {
            update.insert("$unset", doc! {"objection":""});
        }
        let mut filter = revision(&row)?;
        filter.insert("tickets",doc!{"$elemMatch":{"id":&report.assignment_id,"account":&key,"expiresAt":{"$gt":DateTime::now()}}});
        if rounds.update_one(filter, update).await?.matched_count == 1 {
            if electing {
                decision::apply(&a, oid).await?;
            } else {
                summer::tracing::info!(event="paper_review_state", round_id=%oid,status=%saved_status,approvals,threshold=required);
            }
            return Ok(Json(json!({"recorded":true})));
        }
    }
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
