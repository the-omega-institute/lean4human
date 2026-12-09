//! Account-scoped projection of paper rounds, current assignments and durable receipts.
use super::*;
use mongodb::bson::DateTime;

fn timestamp(value: DateTime) -> Result<String> {
    value.try_to_rfc3339_string().map_err(|_| DATA)
}

fn entry(row: &Document) -> Result<Value> {
    let owner = row.get_bool("isOwner").map_err(|_| DATA)?;
    let readable = owner
        || PUBLIC_STATES.contains(&row.get_str("status").map_err(|_| DATA)?)
        || corrections::comments_public(row);
    let earned = row.get_bool("earnedCredit").map_err(|_| DATA)?;
    let correction = row.get_bool("creditedCorrection").map_err(|_| DATA)?;
    let missed = row.get_i64("missedAssignments").map_err(|_| DATA)?;
    if !publication_policy::activity_context(
        readable,
        row.get_document("vote").is_ok(),
        row.get_document("ticket").is_ok(),
    ) {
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
    let now = DateTime::now();
    let facts = community::round_credits(&key, now);
    let mut matches = facts.matches;
    matches.extend([
        doc! {"owner":&key},
        doc! {"votes.account":&key},
        doc! {"status":{"$in":community::REVIEWABLE.to_vec()},"tickets":{"$elemMatch":{"account":&key,"expiresAt":{"$gt":now}}}},
    ]);
    let mut filter = doc! {"$or":matches};
    if let Some(before) = q.before {
        let cursor = ObjectId::parse_str(before)
            .map_err(|_| ApiError(StatusCode::BAD_REQUEST, "invalid_activity_cursor"))?;
        filter.insert("_id", doc! {"$lt":cursor});
    }
    // Select the caller's evidence inside Mongo before projecting response fields.
    let own = doc! {"$eq":["$owner",&key]};
    let vote =
        doc! {"$first":{"$filter":{"input":"$votes","as":"v","cond":{"$eq":["$$v.account",&key]}}}};
    let ticket = doc! {"$first":{"$filter":{"input":"$tickets","as":"t","cond":{"$and":[
    {"$in":["$status",community::REVIEWABLE.to_vec()]},{"$eq":["$$t.account",&key]},{"$gt":["$$t.expiresAt",now]}]}}}};
    let receipts = doc! {"$filter":{"input":{"$ifNull":["$planResults",[]]},"as":"r",
    "cond":{"$and":[&own,{"$eq":["$$r.kind","create"]}]}}};
    let credited_correction =
        doc! {"$and":[&facts.earned, {"$in":[&key,{"$ifNull":["$commentAuthors",[]]}]}]};
    let mut rows: Vec<Document> = collection(&a).await?.aggregate([
        doc! {"$match":filter}, doc! {"$sort":{"_id":-1}}, doc! {"$limit":PAGE as i64 + 1},
        doc! {"$project":{"title":1,"status":1,"decisionSlot":1,"pointCount":1,"isOwner":own,"submissionChannel":1,"vote":vote,"ticket":ticket,"receipts":receipts,
            "earnedCredit":facts.earned,"creditedCorrection":credited_correction,"missedAssignments":facts.missed}},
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
