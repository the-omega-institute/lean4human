//! Account-scoped projection of paper rounds, current assignments and durable receipts.
use super::{community::text_field, *};
use crate::{catalog_policy::MilestoneKind, honors::HonorMilestone};
use mongodb::bson::DateTime;

fn timestamp(value: DateTime) -> Result<String> {
    value.try_to_rfc3339_string().map_err(|_| DATA)
}

fn entry(row: &Document) -> Result<Value> {
    let owner = row.get_bool("isOwner").map_err(|_| DATA)?;
    let readable = round_readable(row, owner)?;
    let earned = row.get_bool("earnedCredit").map_err(|_| DATA)?;
    let correction = row.get_bool("creditedCorrection").map_err(|_| DATA)?;
    let missed = row.get_i64("missedAssignments").map_err(|_| DATA)?;
    if !has_activity_context(row, readable) {
        return Ok(json!({
            "id":id(row)?, "balanceOnly":true, "receipts":[],
            "earnedCredit":earned, "creditedCorrection":correction, "missedAssignments":missed,
        }));
    }
    let mut item = summary(row)?;
    let review = row
        .get_document("vote")
        .ok()
        .map(|v| {
            let report = v.get_document("report").map_err(|_| DATA)?;
            Ok::<_, ApiError>(json!({
                "approved":v.get_bool("approved").ok(),
                "at":v.get_datetime("recordedAt").ok().copied().map(timestamp).transpose()?,
                "coverage":report.get_str("coverage").map_err(|_| DATA)?,
                "objectionResponse":report.get_str("objectionResponse").ok()
            }))
        })
        .transpose()?;
    let assignment = row.get_document("ticket").ok().map(|t| {
        Ok::<_, ApiError>(json!({"at":t.get_datetime("issuedAt").ok().copied().map(timestamp).transpose()?,"expiresAt":timestamp(*t.get_datetime("expiresAt").map_err(|_| DATA)?)?}))
    }).transpose()?;
    let receipts = row
        .get_array("receipts")
        .map_err(|_| DATA)?
        .iter()
        .map(|result| {
            let r = result.as_document().ok_or(DATA)?;
            Ok(
                json!({"kind":"create","locator":r.get_str("locator").map_err(|_| DATA)?,
            "problemId":r.get_str("problemId").map_err(|_| DATA)?,
            "publicationStage":r.get_str("publicationStage").map_err(|_| DATA)?}),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    item["canReadPaper"] = json!(readable);
    item["earnedCredit"] = json!(earned);
    item["creditedCorrection"] = json!(correction);
    item["missedAssignments"] = json!(missed);
    item["createdAt"] = json!(submitted_at(row)?);
    item["submission"] = json!(owner.then(
        || json!({"attribution":match row.get_str("submissionChannel") {
            Ok("proxy") => "proxy", Ok("browser") => "browser", _ => "account",
        }})
    ));
    item["assignment"] = json!(assignment);
    item["review"] = json!(review);
    item["receipts"] = json!(receipts);
    Ok(item)
}

fn round_readable(row: &Document, owner: bool) -> Result<bool> {
    Ok(owner
        || PUBLIC_STATES.contains(&text_field(row, "status")?)
        || corrections::comments_public(row))
}

fn has_activity_context(row: &Document, readable: bool) -> bool {
    publication_policy::activity_context(
        readable,
        row.get_document("vote").is_ok(),
        row.get_document("ticket").is_ok(),
    )
}

struct ActivityProjection {
    filter: Document,
    owner: Document,
    vote: Document,
    ticket: Document,
    earned: Document,
    credited_correction: Document,
    missed: Document,
}

fn activity_projection(key: &str, now: DateTime) -> ActivityProjection {
    let facts = community::round_credits(key, now);
    let mut matches = facts.matches;
    matches.extend([
        doc! {"owner":key},
        doc! {"votes.account":key},
        doc! {"status":{"$in":community::REVIEWABLE.to_vec()},"tickets":{"$elemMatch":{"account":key,"expiresAt":{"$gt":now}}}},
    ]);
    let owner = doc! {"$eq":["$owner",key]};
    let vote =
        doc! {"$first":{"$filter":{"input":"$votes","as":"v","cond":{"$eq":["$$v.account",key]}}}};
    let ticket = doc! {"$first":{"$filter":{"input":"$tickets","as":"t","cond":{"$and":[
        {"$in":["$status",community::REVIEWABLE.to_vec()]},{"$eq":["$$t.account",key]},{"$gt":["$$t.expiresAt",now]}
    ]}}}};
    let credited_correction =
        doc! {"$and":[&facts.earned, {"$in":[key,{"$ifNull":["$commentAuthors",[]]}]}]};
    ActivityProjection {
        filter: doc! {"$or":matches},
        owner,
        vote,
        ticket,
        earned: facts.earned,
        credited_correction,
        missed: facts.missed,
    }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PaperHonors {
    submitted_rounds: u64,
    accepted_rounds: u64,
    credited_corrections: u64,
    independent_reviews: u64,
    confirmed_objections: u64,
    active_assignments: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    next_assignment_expires_at: Option<String>,
    credits: i64,
    pending_limit: i32,
    restriction: HonorRestriction,
    active_cases: u64,
    open_appeals: u64,
}

#[derive(Default)]
struct FirstReceipt {
    count: u64,
    at: Option<DateTime>,
}

impl FirstReceipt {
    fn observe(&mut self, at: Option<DateTime>) {
        self.at = if self.count == 0 {
            at
        } else {
            self.at.zip(at).map(|(old, new)| old.min(new))
        };
        self.count += 1;
    }
}

fn first_transition(row: &Document, states: &[&str]) -> Option<DateTime> {
    row.get_array("milestones")
        .ok()?
        .iter()
        .filter_map(|event| event.as_document())
        .filter(|event| text_field(event, "status").is_ok_and(|value| states.contains(&value)))
        .filter_map(|event| event.get_datetime("at").ok().copied())
        .min()
}

pub(crate) async fn honors(
    a: &App,
    issuer: &str,
    subject: &str,
) -> Result<(PaperHonors, Vec<HonorMilestone>)> {
    let key = account_key(issuer, subject);
    let rounds = a.store.durable_collection("papers");
    let projection = activity_projection(&key, DateTime::now());
    let mut rows = rounds.aggregate([
        doc! {"$match": projection.filter},
        doc! {"$project": {
            "_id": 0, "status": 1, "decisionSlot": 1, "milestones": 1,
            "isOwner": projection.owner, "vote": projection.vote, "ticket": projection.ticket,
            "earnedCredit": projection.earned, "creditedCorrection": projection.credited_correction,
            "missedAssignments": projection.missed,
        }},
        doc! {"$project": {
            "status": 1, "decisionSlot": 1, "milestones.status": 1, "milestones.at": 1,
            "isOwner": 1, "vote.approved": 1, "vote.recordedAt": 1, "ticket.expiresAt": 1,
            "earnedCredit": 1, "creditedCorrection": 1, "missedAssignments": 1,
        }},
    ]).max_time(std::time::Duration::from_secs(3)).await?;
    let (mut submitted, mut active_assignments) = (0, 0);
    let (mut earned, mut missed) = (0_i64, 0_i64);
    let mut next_expires: Option<DateTime> = None;
    let [mut accepted, mut corrected, mut reviewed, mut objected] =
        std::array::from_fn(|_| FirstReceipt::default());
    while let Some(row) = rows.try_next().await? {
        let owner = row.get_bool("isOwner").map_err(|_| DATA)?;
        let has_credit = row.get_bool("earnedCredit").map_err(|_| DATA)?;
        earned = earned.checked_add(i64::from(has_credit)).ok_or(DATA)?;
        missed = missed
            .checked_add(row.get_i64("missedAssignments").map_err(|_| DATA)?)
            .ok_or(DATA)?;
        let context = has_activity_context(&row, round_readable(&row, owner)?);
        let accepted_at = context
            .then(|| first_transition(&row, &["verified", "accepted"]))
            .flatten();
        if row.get_bool("creditedCorrection").map_err(|_| DATA)? {
            corrected.observe(accepted_at);
        }
        if !context {
            continue;
        }
        let status = text_field(&row, "status")?;
        if owner {
            submitted += 1;
            if matches!(
                status,
                "accepted" | "verified" | "materializing" | "completed" | "blocked"
            ) {
                accepted.observe(accepted_at);
            }
        }
        if let Ok(vote) = row.get_document("vote") {
            reviewed.observe(vote.get_datetime("recordedAt").ok().copied());
            if publication_policy::confirmed_objection_credit(
                status == "changes-requested",
                has_credit,
                vote.get_bool("approved").ok() == Some(false),
            ) {
                objected.observe(first_transition(&row, &["changes-requested"]));
            }
        }
        if let Ok(ticket) = row.get_document("ticket") {
            active_assignments += 1;
            let expires = *ticket.get_datetime("expiresAt").map_err(|_| DATA)?;
            next_expires = Some(next_expires.map_or(expires, |old| old.min(expires)));
        }
    }
    let credits = publication_policy::assignment::balance(earned, missed).ok_or(DATA)?;
    let standing = community::honor_standing(a, &key).await?;
    let pending_limit = community::limit_for(&standing.restriction.status, credits)?;
    let mut milestones = Vec::new();
    for (kind, receipt) in [
        (MilestoneKind::FirstAcceptedPaper, &accepted),
        (MilestoneKind::FirstCreditedCorrection, &corrected),
        (MilestoneKind::FirstIndependentReview, &reviewed),
        (MilestoneKind::FirstConfirmedObjection, &objected),
    ] {
        if receipt.count > 0 {
            milestones.push(HonorMilestone::new(kind, receipt.at)?);
        }
    }
    Ok((
        PaperHonors {
            submitted_rounds: submitted,
            accepted_rounds: accepted.count,
            credited_corrections: corrected.count,
            independent_reviews: reviewed.count,
            confirmed_objections: objected.count,
            active_assignments,
            next_assignment_expires_at: next_expires.map(timestamp).transpose()?,
            credits,
            pending_limit,
            restriction: standing.restriction,
            active_cases: standing.active_cases,
            open_appeals: standing.open_appeals,
        },
        milestones,
    ))
}

#[utoipa::path(get,path="/api/v1/account/agent-activity",operation_id="readMyAgentActivity",
    params(("before"=Option<String>,Query,description="Exclusive paper round cursor from the previous page")),
    security(("BrowserSession"=[]),("NyxIDProxy"=[])),
    responses((status=200,description="Own paper submissions, unexpired assignments, personal review outcomes, and submission delivery receipts, newest round first"),
        (status=400,description="Invalid cursor"),(status=401,description="Login required")))]
pub(super) async fn read(
    State(a): State<App>,
    h: HeaderMap,
    Query(q): Query<Page>,
) -> Result<Json<Value>> {
    let (issuer, subject, _) = auth::paper_principal(&a, &h, &Method::GET, false).await?;
    let key = account_key(&issuer, &subject);
    let ActivityProjection {
        mut filter,
        owner: own,
        vote,
        ticket,
        earned,
        credited_correction,
        missed,
    } = activity_projection(&key, DateTime::now());
    if let Some(before) = q.before {
        let cursor = ObjectId::parse_str(before)
            .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_activity_cursor"))?;
        filter.insert("_id", doc! {"$lt":cursor});
    }
    // Select the caller's evidence inside Mongo before projecting response fields.
    let receipts = doc! {"$filter":{"input":{"$ifNull":["$planResults",[]]},"as":"r",
    "cond":{"$and":[&own,{"$eq":["$$r.kind","create"]}]}}};
    let mut rows: Vec<Document> = collection(&a).await?.aggregate([
        doc! {"$match":filter}, doc! {"$sort":{"_id":-1}}, doc! {"$limit":PAGE as i64 + 1},
        doc! {"$project":{"title":1,"status":1,"decisionSlot":1,"pointCount":1,"isOwner":own,"submissionChannel":1,"vote":vote,"ticket":ticket,"receipts":receipts,
            "earnedCredit":earned,"creditedCorrection":credited_correction,"missedAssignments":missed}},
        doc! {"$project":{"title":1,"status":1,"decisionSlot":1,"pointCount":1,"isOwner":1,"submissionChannel":1,
            "earnedCredit":1,"creditedCorrection":1,"missedAssignments":1,"ticket.expiresAt":1,"ticket.issuedAt":1,
            "vote.recordedAt":1,"vote.approved":1,"vote.report.coverage":1,"vote.report.objectionResponse":1,
            "receipts.locator":1,"receipts.problemId":1,"receipts.publicationStage":1}}
    ]).await?.try_collect().await?;
    let next = pagination::retain_page(&mut rows, PAGE)
        .map(|i| id(&rows[i]))
        .transpose()?;
    Ok(Json(
        json!({"papers":rows.iter().map(entry).collect::<Result<Vec<_>>>()?,"nextCursor":next}),
    ))
}

#[utoipa::path(get,path="/api/v1/account/agent-activity/{roundId}/review",operation_id="readMyPaperReview",
    params(("roundId"=String,Path,description="Paper round ID from the personal activity list")),
    security(("BrowserSession"=[]),("NyxIDProxy"=[])),responses(
        (status=200,description="Exact stored report submitted by the current account"),
        (status=401,description="Login required"),(status=404,description="No report for this account and round")))]
pub(super) async fn review(
    State(a): State<App>,
    headers: HeaderMap,
    Path(round): Path<String>,
) -> Result<Json<Value>> {
    let (issuer, subject, _) = auth::paper_principal(&a, &headers, &Method::GET, false).await?;
    let account = account_key(&issuer, &subject);
    let row = collection(&a)
        .await?
        .find_one(doc! {"_id":parse_id(&round)?,"votes.account":&account})
        .projection(doc! {"_id":0,"votes":{"$elemMatch":{"account":&account}}})
        .await?
        .ok_or(MISSING)?;
    let report = row
        .get_array("votes")
        .map_err(|_| DATA)?
        .first()
        .and_then(|v| v.as_document())
        .and_then(|v| v.get_document("report").ok())
        .ok_or(DATA)?;
    Ok(Json(json!({"report":report})))
}
