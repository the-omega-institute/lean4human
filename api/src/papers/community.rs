//! Pull-based random assignments and immutable, account-bound review receipts.
use super::*;
use mongodb::bson::{Bson, DateTime};

#[path = "governance.rs"]
mod governance;
pub(super) use governance::{
    account_status, can_report_concern, credits, honor_standing, limit_for, round_credits,
    submission_limit,
};

pub(crate) use governance::HonorRestriction;

pub(super) const REVIEWABLE: [&str; 2] = ["pending", "adjudicating"];
const REVOKED: ApiError = ApiError(StatusCode::FORBIDDEN, "paper_participation_restricted");

pub(super) fn text_field<'a>(row: &'a Document, key: &str) -> Result<&'a str> {
    row.get_str(key).map_err(|_| DATA)
}
pub(super) fn docs<'a>(row: &'a Document, field: &str) -> Result<Vec<&'a Document>> {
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

pub(super) fn revision(row: &Document) -> Result<Document> {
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
/// Cancellation releases live tickets. A marked ticket already due is retained until
/// dispatch transfers its debit to the round's per-account count in one atomic write.
pub(super) fn cancellable_tickets(now: DateTime) -> Document {
    doc! {"$or":[{"timeoutPenalty":{"$ne":1}},{"expiresAt":{"$gt":now}}]}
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
    rounds
        .create_index(
            IndexModel::builder()
                .keys(doc! {"reviewTimeouts.$**":1})
                .build(),
        )
        .await?;
    governance::indexes(a).await
}

async fn principal(a: &App, h: &HeaderMap, agent_only: bool) -> Result<String> {
    let (issuer, sub, _) = auth::paper_principal(a, h, &Method::POST, agent_only).await?;
    Ok(account_key(&issuer, &sub))
}

pub(super) async fn check_reviewer(a: &App, account: &str) -> Result<()> {
    if governance::restriction(a, account).await? == "normal" {
        Ok(())
    } else {
        Err(REVOKED)
    }
}

#[utoipa::path(post,path="/api/v1/papers/review-task",operation_id="claimIndependentPaperReview",security(("NyxIDProxy"=[])),responses((status=200,description="Return the caller's active assignment or assign this caller a random eligible round for two hours. A null paper means no eligible round was available.")))]
async fn claim(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>> {
    let account = principal(&a, &h, true).await?;
    Ok(Json(crate::paper_dispatch::claim(&a, &account).await?))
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
        let prior = docs(&row, "votes")?;
        let history: Vec<_> = prior
            .iter()
            .map(|vote| publication_policy::PriorPaperVote {
                receipt_matches: (vote.get_str("account").ok() == Some(&key))
                    .then(|| vote.get_document("report").ok() == Some(&submitted)),
                supports: vote.get_bool("approved").ok() == Some(true),
            })
            .collect();
        let prior_approvals = match publication_policy::paper_vote_history(&history) {
            publication_policy::PaperVoteHistory::Recorded => {
                if row.get_str("decisionWork").ok() == Some("select") {
                    decision::apply(&a, oid).await?;
                }
                return Ok(Json(json!({"recorded":true})));
            }
            publication_policy::PaperVoteHistory::Conflict => return Err(STALE),
            publication_policy::PaperVoteHistory::New(count) => count,
        };
        check_reviewer(&a, &key).await?;
        let state = text_field(&row, "status")?;
        let now = DateTime::now();
        let tickets = docs(&row, "tickets")?;
        let assigned = tickets.iter().any(|t| {
            t.get_str("account").ok() == Some(&key)
                && t.get_str("id").ok() == Some(&report.assignment_id)
                && t.get_datetime("expiresAt")
                    .ok()
                    .is_some_and(|deadline| *deadline > now)
        });
        let has_slot = row.contains_key("decisionSlot");
        let is_owner = text_field(&row, "owner")? == key;
        let reviewable = REVIEWABLE.contains(&state);
        let adjudicating = state == "adjudicating";
        let response_allowed = publication_policy::paper_response_allowed(
            adjudicating,
            report
                .objection_response
                .as_deref()
                .map(|s| checked_text(s, 2048)),
        );
        // Live tickets predating stored contributor lists use the parent chain.
        let contributed = assigned
            && has_slot
            && !is_owner
            && reviewable
            && response_allowed
            && authors(rounds, &row).await?.contains(&key);
        if !publication_policy::paper_vote_eligible(reviewable, assigned, is_owner, contributed) {
            return Err(STALE);
        }
        if !response_allowed {
            return Err(BAD);
        }
        let required = threshold(&row)?;
        let yes = approves(&report, &row, &key)?;
        // Reject an oversize stream of disputed reports before the BSON document limit.
        // Nonconverging rounds return their accumulated evidence for a new submission.
        let total_bytes = prior
            .iter()
            .try_fold(submitted_size(&submitted)?, |total, v| {
                Ok::<_, ApiError>(
                    total + submitted_size(v.get_document("report").map_err(|_| DATA)?)?,
                )
            })?;
        let approvals =
            publication_policy::paper_total_approvals(prior_approvals, yes).ok_or(DATA)?;
        let mut set = doc! {"approvals":approvals};
        let vote = doc! {"id":&report.assignment_id,"account":&key,"approved":yes,"recordedAt":now,"report":submitted.clone()};
        use publication_policy::PaperDecision;
        match publication_policy::paper_decision(
            yes,
            adjudicating,
            approvals as usize,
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
        let electing = set.get_str("decisionWork").ok() == Some("select");
        let retired = if electing || set.contains_key("status") {
            cancellable_tickets(now)
        } else {
            doc! {"id":&report.assignment_id}
        };
        let saved_status = set.get_str("status").unwrap_or(state).to_owned();
        let mut receipts = doc! {"votes":&vote};
        if let Ok(status) = set.get_str("status") {
            receipts.insert("milestones", milestone(status));
        }
        let mut update = doc! {"$set":set,"$pull":{"tickets":retired},"$push":receipts,"$inc":{"reviewRevision":1_i64}};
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
