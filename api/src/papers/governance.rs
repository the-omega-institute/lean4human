//! Evidence, scoped restrictions and appeals. Each case and its decision are durable.
use super::*;
use crate::publication_policy::assignment as policy;

fn cases(a: &App) -> Collection<Document> {
    a.store.durable_collection("paperCases")
}
pub(super) async fn indexes(a: &App) -> Result<()> {
    cases(a)
        .create_indexes([
            IndexModel::builder()
                .keys(doc! {"eventKey":1})
                .options(IndexOptions::builder().unique(true).build())
                .build(),
            IndexModel::builder()
                .keys(doc! {"account":1,"_id":-1})
                .build(),
            IndexModel::builder()
                .keys(doc! {"paperId":1,"_id":-1})
                .build(),
        ])
        .await?;
    Ok(())
}
pub(super) async fn restriction(a: &App, key: &str) -> Result<String> {
    let collection = cases(a);
    let row = collection
        .find_one(doc! {"account":key,"active":true})
        .sort(doc! {"severity":-1})
        .projection(doc! {"restriction":1})
        .await?;
    row.as_ref()
        .map(|v| text_field(v, "restriction").map(str::to_owned))
        .unwrap_or(Ok("normal".into()))
}
/// The caller's recorded awards and timeouts on a single round, using the
/// same account, clock, eligibility and units as the balance calculation.
pub(in crate::papers) struct RoundCredits {
    pub matches: Vec<Document>,
    pub earned: Document,
    pub missed: Document,
}
pub(in crate::papers) fn round_credits(key: &str, now: DateTime) -> RoundCredits {
    let count = format!("reviewTimeouts.{key}");
    let due = doc! {"account":key,"timeoutPenalty":1,"expiresAt":{"$lte":now}};
    let overdue_count = doc! {"$size":{"$filter":{"input":{"$ifNull":["$tickets",[]]},"as":"t",
    "cond":{"$and":[{"$eq":["$$t.account",key]},{"$eq":["$$t.timeoutPenalty",1]},
        {"$lte":["$$t.expiresAt",now]}]}}}};
    let earned = doc! {"$in":[key,{"$ifNull":["$credits",[]]}]};
    let missed = doc! {"$add":[{"$ifNull":[format!("${count}"),0_i64]},overdue_count]};
    RoundCredits {
        matches: vec![
            doc! {"credits":key},
            doc! {&count:{"$exists":true}},
            doc! {"tickets":{"$elemMatch":due}},
        ],
        earned,
        missed,
    }
}

/// Moving an expired ticket into its per-account count is atomic on the round.
pub(in crate::papers) async fn credits(rounds: &Collection<Document>, key: &str) -> Result<i64> {
    let facts = round_credits(key, DateTime::now());
    let earned = doc! {"$cond":[facts.earned,1_i64,0_i64]};
    let mut totals = rounds
        .aggregate([
            doc! {"$match":{"$or":facts.matches}},
            doc! {"$group":{"_id":null,"earned":{"$sum":earned},"missed":{"$sum":facts.missed}}},
        ])
        .await?;
    totals
        .try_next()
        .await?
        .map(|row| {
            let earned = row.get_i64("earned").map_err(|_| DATA)?;
            let missed = row.get_i64("missed").map_err(|_| DATA)?;
            policy::balance(earned, missed).ok_or(DATA)
        })
        .transpose()
        .map(|balance| balance.unwrap_or(0))
}

pub(in crate::papers) async fn submission_limit(a: &App, key: &str, credits: i64) -> Result<i32> {
    limit_for(&restriction(a, key).await?, credits)
}

pub(in crate::papers) fn limit_for(restriction: &str, credits: i64) -> Result<i32> {
    let standing = match restriction {
        "normal" => policy::Standing::Normal,
        "downgraded" => policy::Standing::Downgraded,
        "banned" => policy::Standing::Banned,
        _ => return Err(DATA),
    };
    Ok(policy::submission_limit(standing, credits))
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HonorRestriction {
    pub(in crate::papers) status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    until: Option<String>,
}

pub(in crate::papers) struct HonorStanding {
    pub restriction: HonorRestriction,
    pub active_cases: u64,
    pub open_appeals: u64,
}

pub(in crate::papers) async fn honor_standing(a: &App, key: &str) -> Result<HonorStanding> {
    let mut rows = cases(a)
        .find(doc! {"kind": "sanction", "account": key,
            "$or": [{"active": true}, {"appealStatus": "pending"}]})
        .sort(doc! {"active": -1, "severity": -1, "_id": -1})
        .projection(doc! {"_id": 0, "active": 1, "appealStatus": 1, "restriction": 1, "reason": 1, "until": 1})
        .max_time(std::time::Duration::from_secs(3))
        .await?;
    let mut restriction = None;
    let mut active_cases = 0;
    let mut open_appeals = 0;
    while let Some(row) = rows.try_next().await? {
        if row.get_str("appealStatus").ok() == Some("pending") {
            open_appeals += 1;
        }
        if row.get_bool("active").ok() == Some(true) {
            active_cases += 1;
            if restriction.is_none() {
                restriction = Some(HonorRestriction {
                    status: text_field(&row, "restriction")?.into(),
                    reason: row.get_str("reason").ok().map(str::to_owned),
                    until: row
                        .get_datetime("until")
                        .ok()
                        .map(|at| at.try_to_rfc3339_string())
                        .transpose()
                        .map_err(|_| DATA)?,
                });
            }
        }
    }
    Ok(HonorStanding {
        restriction: restriction.unwrap_or(HonorRestriction {
            status: "normal".into(),
            reason: None,
            until: None,
        }),
        active_cases,
        open_appeals,
    })
}

fn case_view(row: &Document) -> Result<Value> {
    let mut v = json!({"id":id(row)?});
    for field in [
        "kind",
        "paperId",
        "target",
        "category",
        "restriction",
        "reason",
        "evidence",
        "appealStatus",
        "appealReason",
        "decisionReason",
    ] {
        if let Ok(value) = row.get_str(field) {
            v[field] = json!(value);
        }
    }
    Ok(v)
}
pub(in crate::papers) async fn account_status(a: &App, key: &str) -> Result<Value> {
    let mut cur = cases(a)
        .find(doc! {"account":key,"kind":"sanction"})
        .sort(doc! {"active":-1,"_id":-1})
        .await?;
    let mut result = Vec::new();
    while let Some(row) = cur.try_next().await? {
        result.push(case_view(&row)?);
    }
    Ok(json!({"restriction":restriction(a,key).await?,"cases":result}))
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Finding {
    reason: String,
    evidence: String,
}
#[derive(Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Sanction {
    /// "author" or the id of a stored report from the specified round.
    target: String,
    /// recurrent-quality, fabrication, collusion or circumvention.
    category: String,
    /// downgraded or banned.
    restriction: String,
    reason: String,
    evidence: String,
}
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Reason {
    reason: String,
}
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Resolution {
    restore: bool,
    reason: String,
}
fn finding(reason: &str, evidence: &str) -> Result<()> {
    if checked_text(reason, 2048) && checked_text(evidence, 8192) {
        Ok(())
    } else {
        Err(BAD)
    }
}
async fn moderator(a: &App, h: &HeaderMap, method: Method) -> Result<String> {
    Ok(auth::publisher(a, h, method, &permissions::MODERATE_PAPERS)
        .await?
        .subject)
}
async fn insert_case(a: &App, mut row: Document, uniqueness: &Value) -> Result<Json<Value>> {
    let key = auth::sha256(&uniqueness.to_string());
    row.insert("_id", ObjectId::new());
    row.insert("eventKey", &key);
    let collection = cases(a);
    match collection.insert_one(&row).await {
        Ok(_) => Ok(Json(case_view(&row)?)),
        Err(err) if store::duplicate_key(&err) => {
            let existing = collection
                .find_one(doc! {"eventKey":key})
                .await?
                .ok_or(STALE)?;
            for field in ["target", "category", "restriction", "reason", "evidence"] {
                if existing.get(field) != row.get(field) {
                    return Err(STALE);
                }
            }
            Ok(Json(case_view(&existing)?))
        }
        Err(err) => Err(err.into()),
    }
}

fn concern_participant(row: &Document, key: &str) -> Result<bool> {
    let status = text_field(row, "status")?;
    let held_by_caller = |record: &&Document| record.get_str("account").ok() == Some(key);
    Ok(matches!(
        status,
        "verified" | "materializing" | "blocked" | "completed"
    ) || text_field(row, "owner")? == key
        || docs(row, "votes")?.iter().any(held_by_caller)
        || (REVIEWABLE.contains(&status) && docs(row, "tickets")?.iter().any(held_by_caller)))
}

pub(in crate::papers) async fn can_report_concern(
    a: &App,
    row: &Document,
    key: &str,
) -> Result<bool> {
    Ok(concern_participant(row, key)? && restriction(a, key).await? != "banned")
}

#[utoipa::path(post,path="/api/v1/papers/{id}/concerns",operation_id="reportPaperConcern",params(("id"=String,Path)),request_body=Finding,security(("BrowserSession"=[]),("NyxIDProxy"=[])),responses((status=200,description="Evidence reported to paper moderators. A complaint alone does not sanction an account.")))]
pub(super) async fn concern(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Json(input): Json<Finding>,
) -> Result<Json<Value>> {
    let key = principal(&a, &h, false).await?;
    finding(&input.reason, &input.evidence)?;
    if restriction(&a, &key).await? == "banned" {
        return Err(REVOKED);
    }
    let row = collection(&a)
        .await?
        .find_one(doc! {"_id":parse_id(&raw)?})
        .await?
        .ok_or(MISSING)?;
    if !concern_participant(&row, &key)? {
        return Err(MISSING);
    }
    insert_case(&a,doc!{"kind":"concern","paperId":&raw,"reporter":&key,"reason":&input.reason,"evidence":&input.evidence},
        &json!(["concern",key,raw])).await
}

#[utoipa::path(get,path="/api/v1/admin/papers/cases",operation_id="listPaperGovernanceCases",params(("before"=Option<String>,Query)),security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[]),("NyxIDProxy"=[],"NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),responses((status=200,description="Paper concerns, sanctions and appeals for authorized moderators.")))]
pub(super) async fn case_queue(
    State(a): State<App>,
    h: HeaderMap,
    Query(q): Query<Page>,
) -> Result<Json<Value>> {
    moderator(&a, &h, Method::GET).await?;
    collection(&a).await?;
    let mut filter = doc! {};
    if let Some(before) = q.before {
        filter.insert("_id", doc! {"$lt":parse_id(&before)?});
    }
    let mut rows: Vec<Document> = cases(&a)
        .find(filter)
        .sort(doc! {"_id":-1})
        .limit(PAGE as i64 + 1)
        .await?
        .try_collect()
        .await?;
    let next = pagination::retain_page(&mut rows, PAGE)
        .map(|i| id(&rows[i]))
        .transpose()?;
    Ok(Json(
        json!({"cases":rows.iter().map(case_view).collect::<Result<Vec<_>>>()?,"nextCursor":next}),
    ))
}

#[utoipa::path(get,path="/api/v1/admin/papers/{id}/evidence",operation_id="readPaperGovernanceEvidence",params(("id"=String,Path)),security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[]),("NyxIDProxy"=[],"NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),responses((status=200,description="The frozen round and its stored reports, including their reference IDs.")))]
pub(super) async fn evidence(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
) -> Result<Json<Value>> {
    moderator(&a, &h, Method::GET).await?;
    let row = collection(&a)
        .await?
        .find_one(doc! {"_id":parse_id(&raw)?})
        .await?
        .ok_or(MISSING)?;
    let reports:Vec<Value>=docs(&row,"votes")?.iter().map(|r|Ok(json!({"id":text_field(r,"id")?,"report":r.get_document("report").map_err(|_|DATA)?}))).collect::<Result<_>>()?;
    Ok(Json(json!({"paper":view(&row)?,"reports":reports})))
}

#[utoipa::path(post,path="/api/v1/admin/papers/{id}/sanctions",operation_id="sanctionPaperParticipant",params(("id"=String,Path)),request_body=Sanction,security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[]),("NyxIDProxy"=[],"NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),responses((status=200,description="Issue an evidence-based paper-only restriction. A ban requires an identified abuse category.")))]
pub(super) async fn sanction(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Json(input): Json<Sanction>,
) -> Result<Json<Value>> {
    let actor = moderator(&a, &h, Method::POST).await?;
    finding(&input.reason, &input.evidence)?;
    let cause = match input.category.as_str() {
        "recurrent-quality" => revisions::Cause::Quality,
        "fabrication" | "collusion" | "circumvention" => revisions::Cause::Abuse,
        _ => revisions::Cause::Other,
    };
    let restriction_kind = match input.restriction.as_str() {
        "downgraded" => revisions::Restriction::Downgrade,
        "banned" => revisions::Restriction::Ban,
        _ => revisions::Restriction::Other,
    };
    let severity = revisions::sanction(cause, restriction_kind).ok_or(BAD)?;
    let rounds = collection(&a).await?;
    let row = rounds
        .find_one(doc! {"_id":parse_id(&raw)?})
        .await?
        .ok_or(MISSING)?;
    let key = if input.target == "author" {
        text_field(&row, "owner")?
    } else {
        let votes = docs(&row, "votes")?;
        let v = votes
            .iter()
            .find(|v| v.get_str("id").ok() == Some(&input.target))
            .ok_or(MISSING)?;
        text_field(v, "account")?
    };
    let receipt=insert_case(&a,doc!{"kind":"sanction","paperId":&raw,"target":&input.target,"account":key,"category":&input.category,
        "restriction":&input.restriction,"severity":severity,"active":true,"reason":&input.reason,"evidence":&input.evidence,"imposedBy":actor,"appealStatus":"available"},
        &json!(["sanction",raw,input.target,input.category,input.restriction,input.evidence])).await?;
    // Replays of a restored case must not cancel later legitimate assignments.
    if restriction(&a, key).await? != "normal" {
        let mut remove = cancellable_tickets(DateTime::now());
        remove.insert("account", key);
        rounds
            .update_many(
                doc! {"status":{"$in":REVIEWABLE.to_vec()},"tickets.account":key},
                doc! {"$pull":{"tickets":remove},"$inc":{"reviewRevision":1_i64}},
            )
            .await?;
    }
    Ok(receipt)
}

#[utoipa::path(post,path="/api/v1/account/papers/appeals/{id}",operation_id="appealPaperRestriction",params(("id"=String,Path)),request_body=Reason,security(("BrowserSession"=[]),("NyxIDProxy"=[])),responses((status=200,description="File an appeal under the restricted account, including during a ban.")))]
pub(super) async fn appeal(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Json(input): Json<Reason>,
) -> Result<Json<Value>> {
    let key = principal(&a, &h, false).await?;
    if !checked_text(&input.reason, 2048) {
        return Err(BAD);
    }
    collection(&a).await?;
    let c = cases(&a);
    let filter = doc! {"_id":parse_id(&raw)?,"kind":"sanction","account":key};
    let mut open = filter.clone();
    open.insert("appealStatus", "available");
    let saved = c
        .find_one_and_update(
            open,
            doc! {"$set":{"appealStatus":"pending","appealReason":&input.reason}},
        )
        .return_document(ReturnDocument::After)
        .await?;
    let row = match saved {
        Some(row) => row,
        None => {
            let row = c.find_one(filter).await?.ok_or(MISSING)?;
            if row.get_str("appealReason").ok() != Some(&input.reason) {
                return Err(STALE);
            }
            row
        }
    };
    Ok(Json(case_view(&row)?))
}

#[utoipa::path(post,path="/api/v1/admin/papers/appeals/{id}",operation_id="resolvePaperAppeal",params(("id"=String,Path)),request_body=Resolution,security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[]),("NyxIDProxy"=[],"NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),responses((status=200,description="Decide a pending appeal. Restoring this case preserves other active restrictions.")))]
pub(super) async fn resolve(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Json(input): Json<Resolution>,
) -> Result<Json<Value>> {
    let actor = moderator(&a, &h, Method::POST).await?;
    if !checked_text(&input.reason, 2048) {
        return Err(BAD);
    }
    collection(&a).await?;
    let c = cases(&a);
    let oid = parse_id(&raw)?;
    let (decision, active) = revisions::resolve_appeal(input.restore);
    let status = match decision {
        revisions::Appeal::Restored => "restored",
        revisions::Appeal::Upheld => "upheld",
    };
    let row = c
        .find_one_and_update(
            doc! {"_id":oid,"kind":"sanction","appealStatus":"pending"},
            doc! {"$set":{"appealStatus":status,
            "active":active,"decisionReason":&input.reason,"decidedBy":actor}},
        )
        .return_document(ReturnDocument::After)
        .await?;
    if let Some(row) = row {
        return Ok(Json(case_view(&row)?));
    }
    let prior = c
        .find_one(doc! {"_id":oid,"appealStatus":status,"decisionReason":&input.reason})
        .await?
        .ok_or(STALE)?;
    Ok(Json(case_view(&prior)?))
}

#[utoipa::path(post,path="/api/v1/admin/papers/{id}/return",operation_id="returnPaperForCorrection",params(("id"=String,Path)),request_body=Reason,security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[]),("NyxIDProxy"=[],"NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),responses((status=200,description="Return a paper or pause a running plan. Created problems and associated receipts are retained.")))]
pub(super) async fn moderate(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Json(input): Json<Reason>,
) -> Result<Json<Value>> {
    let actor = moderator(&a, &h, Method::POST).await?;
    if !checked_text(&input.reason, 2048) {
        return Err(BAD);
    }
    let rounds = collection(&a).await?;
    let oid = parse_id(&raw)?;
    for _ in 0..3 {
        let row = rounds.find_one(doc! {"_id":oid}).await?.ok_or(MISSING)?;
        let stage = text_field(&row, "status")?;
        use revisions::Moderation;
        let action = revisions::moderation(
            Phase::from_stored(stage),
            row.get_bool("pauseRequested").ok() == Some(true),
            row.get_str("reason").ok() == Some(&input.reason),
        );
        let mut set = doc! {"reason":&input.reason,"moderatedBy":&actor};
        match action {
            Moderation::Replay => return Ok(Json(summary(&row)?)),
            Moderation::Reject => return Err(STALE),
            Moderation::Return => {
                set.extend(doc! {"status":"returned","active":false,"credits":[]})
            }
            Moderation::Pause => {
                set.insert("pauseRequested", true);
            }
        }
        let mut update = doc! {"$set":set};
        if matches!(action, Moderation::Return) {
            update.insert(
                "$pull",
                doc! {"tickets":cancellable_tickets(DateTime::now())},
            );
            update.insert("$push", doc! {"milestones":milestone("returned")});
        }
        let mut guard = doc! {"_id":oid,"status":stage,"decisionWork":{"$ne":"select"}};
        if matches!(action, Moderation::Pause) {
            guard.insert("pauseRequested", doc! {"$ne":true});
        }
        if let Some(updated) = rounds
            .find_one_and_update(guard, update)
            .return_document(ReturnDocument::After)
            .await?
        {
            return Ok(Json(summary(&updated)?));
        }
    }
    Err(STALE)
}
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/papers/{id}/concerns", post(concern))
        .route("/api/v1/admin/papers/cases", get(case_queue))
        .route("/api/v1/admin/papers/{id}/evidence", get(evidence))
        .route("/api/v1/admin/papers/{id}/sanctions", post(sanction))
        .route("/api/v1/admin/papers/{id}/return", post(moderate))
        .route("/api/v1/account/papers/appeals/{id}", post(appeal))
        .route("/api/v1/admin/papers/appeals/{id}", post(resolve))
}
