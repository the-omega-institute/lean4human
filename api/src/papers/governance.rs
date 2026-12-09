//! Evidence, scoped restrictions and appeals. Each case and its decision are durable.
use super::*;
use crate::publication_policy::assignment as policy;

// verus-boundary 4b7e9e88cd4f3be879ca4ae0f82e6056200308f194c80e195c6b093f66d27a7f Obtains the durable MongoDB collection for paper governance cases.
fn cases(a: &App) -> Collection<Document> {
    a.store.durable_collection("paperCases")
}
// verus-boundary 6680d13e0858ead1fb308975ef233058abe3048daf5e1b5a037bb5d2b571df24 Creates governance indexes for event uniqueness and account/status queries.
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
// verus-boundary 1bc32c2ae69e3d8f4c833cf6a632e84e2a8ec4054e2a4d29e5ee7e457e03c32e Reads the most severe active governance record for an account from its indexed MongoDB result.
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
// verus-boundary e6b8301b000b44cc95ec1cf7afb11f208d98a641a05f493d93d39d2af6be9fd0 Builds the MongoDB account projection for credits and outstanding timeout penalties at the query time.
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
// verus-boundary c97d01b65859cd203c1cba9d1c7295c25685cc106bdd8984564ab2bf6be873ab Aggregates earned and missed receipts from MongoDB and applies the verified balance calculation.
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

// verus-boundary 8409952dd52ed1e5e6cd622ac3fa78fe4d6cf77a4b41960d2d15865b7390c1ba Reads current governance standing and forwards it with the account's credits to limit_for.
pub(in crate::papers) async fn submission_limit(a: &App, key: &str, credits: i64) -> Result<i32> {
    limit_for(&restriction(a, key).await?, credits)
}

// verus-boundary 6404a54a82aa729fd42628b3ca7b3f8aea86306d9db0c03b8a89bb888d878564 Decodes the stored standing and forwards the account credits to the verified submission_limit decision.
pub(in crate::papers) fn limit_for(restriction: &str, credits: i64) -> Result<i32> {
    Ok(policy::submission_limit(
        stored_standing(restriction).ok_or(DATA)?,
        credits,
    ))
}

// verus-boundary aab1a4236f23e85f99a22d065c0c760b36d0e7402940914e873d0cb1ab26bea3 Decodes the persisted BSON spelling of each account standing, including an unknown value, into the assignment policy enum.
pub(super) fn stored_standing(raw: &str) -> Option<policy::Standing> {
    match raw {
        "normal" => Some(policy::Standing::Normal),
        "downgraded" => Some(policy::Standing::Downgraded),
        "banned" => Some(policy::Standing::Banned),
        _ => None,
    }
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

// verus-boundary 0727ea0147c7d1dc7c0cb3aaced228551f42d129f0defe6dc7704ff14b165f3d Reads sorted governance records from MongoDB, captures the current restriction and aggregates case and appeal counts.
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

// verus-boundary 4acf0ef99aa07d3944f44fc26e9490a675a9b3709bea51f96a5700712d350569 Encodes the public fields of a stored governance or appeal record as JSON.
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
// verus-boundary 2c50212a3f8ca4aa13e0c631fd8a5149856b66d930e547678d8eb59b6dfaf4a8 Queries the account's cases and active restrictions and serializes its personal status response.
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
// verus-boundary 53924bc7ec17f6e48a09c7220a0a5d9d136864d3f959ff3969d982e65775402d Validates the external reason and evidence fields using the verified text rule for each field's size.
fn finding(reason: &str, evidence: &str) -> Result<()> {
    if checked_text(reason, 2048) && checked_text(evidence, 8192) {
        Ok(())
    } else {
        Err(BAD)
    }
}
// verus-boundary 70e0f9bf1e220bb7c31de0af439fbd4a31f32b90b226ae1d06e948eb4e5ad702 Obtains the verified HTTP publisher authorized for MODERATE_PAPERS.
async fn moderator(a: &App, h: &HeaderMap, method: Method) -> Result<String> {
    Ok(auth::publisher(a, h, method, &permissions::MODERATE_PAPERS)
        .await?
        .subject)
}
// verus-boundary d1ae89cdc16ee2e8164084c69343eec26e3c0a8af7a31ae2c480016728a2e028 Writes the governance receipt under its hashed event key and reads the prior event on a MongoDB duplicate.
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

// verus-boundary 0609d2aa91346968bf897b08956e98202ea5cc224c9b7ac0e6d68e372f2b9011 Decodes the round phase, owner, votes and tickets to decide concern eligibility through workflow::concern_participant.
fn concern_participant(row: &Document, key: &str) -> Result<bool> {
    let status = text_field(row, "status")?;
    let held_by_caller = |record: &&Document| record.get_str("account").ok() == Some(key);
    let final_round = matches!(
        status,
        "verified" | "materializing" | "blocked" | "completed"
    );
    let owner = !final_round && text_field(row, "owner")? == key;
    let voter = !final_round && !owner && docs(row, "votes")?.iter().any(held_by_caller);
    let reviewable = REVIEWABLE.contains(&status);
    let ticket = !final_round
        && !owner
        && !voter
        && reviewable
        && docs(row, "tickets")?.iter().any(held_by_caller);
    Ok(workflow::concern_participant(
        final_round,
        owner,
        voter,
        reviewable,
        ticket,
    ))
}

// verus-boundary 78a41be1c5d4de4a6e2f59a72faa183dc339048ccdd3e850d3ecc020501176da Queries current standing for a participant and applies the verified report_concern rule.
pub(in crate::papers) async fn can_report_concern(
    a: &App,
    row: &Document,
    key: &str,
) -> Result<bool> {
    let participant = concern_participant(row, key)?;
    let banned = participant && restriction(a, key).await? == "banned";
    Ok(workflow::report_concern(participant, banned))
}

#[utoipa::path(post,path="/api/v1/papers/{id}/concerns",operation_id="reportPaperConcern",params(("id"=String,Path)),request_body=Finding,security(("BrowserSession"=[]),("NyxIDProxy"=[])),responses((status=200,description="Evidence reported to paper moderators. A complaint alone does not sanction an account.")))]
// verus-boundary 25221434a2b729444e7fdd74e984632e6d4b2ce4e18d054698d8803935b667da Authenticates the reporter, validates signed ownership or participant facts and stores a governance event.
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
// verus-boundary 507e9e9e05a971c503bf483509cf3b40b39380f6ffeb0dab3052f8133829740d Authenticates the moderator and loads its MongoDB page of pending cases.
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
// verus-boundary 6aeb6bf168e5294961ba02e0a905a77438c3823b326270311d9d9b14f410b66d Authenticates the moderator and renders the stored evidence from the referenced round and its reviews.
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
// verus-boundary 9ea7327343c6fbe737d2c5eb206c4bafb53c7b21ccd5bacf018a21befbafc7c9 Authenticates moderation, applies the verified sanction matrix, resolves the target identity in MongoDB and persists the resulting restriction.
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
// verus-boundary b06697de1c9d65d0a9ed4f43216f49d72a2ac2ec8d3b54c027442db462ebee2d Opens an account appeal with a guarded MongoDB update and reconciles the stored reason with repeat_appeal.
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
            let prior_reason = match row.get("appealReason") {
                Some(mongodb::bson::Bson::String(reason)) => Some(reason),
                _ => None,
            };
            if !workflow::repeat_appeal(prior_reason, input.reason) {
                return Err(STALE);
            }
            row
        }
    };
    Ok(Json(case_view(&row)?))
}

#[utoipa::path(post,path="/api/v1/admin/papers/appeals/{id}",operation_id="resolvePaperAppeal",params(("id"=String,Path)),request_body=Resolution,security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[]),("NyxIDProxy"=[],"NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),responses((status=200,description="Decide a pending appeal. Restoring this case preserves other active restrictions.")))]
// verus-boundary 65494509a91d89c380ebdc09259c3259581f523a264f54b28efa329c33f52556 Applies the verified appeal-resolution outcome to the moderator's conditional MongoDB update, then reconciles a repeated request.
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
// verus-boundary 968b3b86f3b21b30cb477a1e1868aa13ae4724c38d5865df42fb5a001fa01998 Applies the verified moderation transition and writes the selected pause or return with its revision guard and milestone.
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
// verus-boundary ffd6f19764eacbd73bb6748305b97c577dce8ecfef3f3405868c1a17007308a7 Registers the governance and appeal handlers on the Axum router.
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
