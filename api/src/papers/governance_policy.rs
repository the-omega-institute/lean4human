//! Immutable revisions for automatic paper review restrictions.
use super::*;

const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "paper_governance_policy_changed");
const INVALID: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_paper_governance_policy");

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PolicyVersion {
    pub(crate) revision: i64,
    pub(crate) short_days: i32,
    pub(crate) long_days: i32,
    reason: Option<String>,
    changed_by: Option<String>,
    changed_at: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PolicyEdit {
    expected_revision: i64,
    short_days: i32,
    long_days: i32,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HistoryPage {
    before: Option<i64>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct PolicyHistory {
    revisions: Vec<PolicyVersion>,
    next_cursor: Option<i64>,
}

#[derive(Deserialize, Serialize, ToSchema, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum Stage {
    Short,
    Long,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PreviewInput {
    stage: Stage,
    at_ms: i64,
    short_days: i32,
    long_days: i32,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct PolicyPreview {
    revision: i64,
    stage: Stage,
    at_ms: i64,
    current_days: i32,
    proposed_days: i32,
    current_until_ms: i64,
    proposed_until_ms: i64,
    applies_to: &'static str,
}

// verus-boundary bf17e40a4b1c173b8f4686d2cc8e6037dd22954f22bbd39fa543ffd6f94ef156 Obtains immutable policy receipts keyed by the unique numeric revision.
fn versions(a: &App) -> Collection<Document> {
    a.store.durable_collection("paperGovernancePolicies")
}

// verus-boundary 61baa8babfca54d59f5b35ba72f5483854e8bbd33ad8fa6a47ddcd6f4ebc0d63 Renders the registered runtime defaults as the original, virtual revision zero.
fn baseline() -> PolicyVersion {
    PolicyVersion {
        revision: 0,
        short_days: revisions::DEFAULT_SHORT_DAYS,
        long_days: revisions::DEFAULT_LONG_DAYS,
        reason: None,
        changed_by: None,
        changed_at: None,
    }
}

// verus-boundary dfed7bdca3a793ed6904ee73c1e711122562e49601f4efd11f45af192a68ceaf Decodes a published MongoDB receipt and checks its durations using the same rule as enforcement.
fn saved(row: Document) -> Result<PolicyVersion> {
    let short_days = row.get_i32("shortDays").map_err(|_| DATA)?;
    let long_days = row.get_i32("longDays").map_err(|_| DATA)?;
    if !revisions::valid_auto_review_durations(short_days, long_days) {
        return Err(DATA);
    }
    Ok(PolicyVersion {
        revision: row.get_i64("_id").map_err(|_| DATA)?,
        short_days,
        long_days,
        reason: Some(row.get_str("reason").map_err(|_| DATA)?.to_owned()),
        changed_by: Some(row.get_str("changedBy").map_err(|_| DATA)?.to_owned()),
        changed_at: Some(
            row.get_datetime("changedAt")
                .map_err(|_| DATA)?
                .try_to_rfc3339_string()
                .map_err(|_| DATA)?,
        ),
    })
}

// verus-boundary 129cb9d92469328c9902eb4b2db95d205ad4b98eb0392ed211e0682310d97fd8 Reads the highest published revision through MongoDB's ID index or returns the initial policy.
pub(crate) async fn current(a: &App) -> Result<PolicyVersion> {
    versions(a)
        .find_one(doc! {})
        .sort(doc! {"_id":-1})
        .await?
        .map(saved)
        .unwrap_or_else(|| Ok(baseline()))
}

// verus-boundary 79ce9d9ba6fef19b56efeb8c2e88d2c3e93c42dd931ff9e03a2b2b1531af6141 Verifies the live browser administrator or a personal administrator through the existing trusted NyxID delegation, and returns its verified subject.
async fn administrator(a: &App, h: &HeaderMap, method: &Method) -> Result<String> {
    if h.contains_key(auth::IDENTITY_HEADER)
        || h.contains_key(auth::DELEGATION_HEADER)
        || h.contains_key("authorization")
    {
        let org = a.organization_id.as_deref().ok_or(MISSING)?;
        let (_, subject) = auth::grant_administrator(a, h, org).await?;
        return Ok(subject);
    }
    let (_, actor) = permissions::administrator(a, h, method).await?;
    auth::expected_subject(h, Some(&actor.user.subject), false, true)?;
    Ok(actor.user.subject)
}

#[utoipa::path(get,path="/api/v1/admin/papers/governance-policy",operation_id="readPaperGovernancePolicy",
    security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[]),("NyxIDProxy"=[],"NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),
    responses((status=200,body=PolicyVersion,description="Current durations apply when a new warning opens. Each suspension consumes a pair of distinct independently verifiable source contradictions. After two prior restrictions, a fresh pair can cause a permanent ban. Existing warnings keep their recorded revision. Review listPaperGovernanceCases and readPaperReviewerHistory for evidence. Readable by paper moderators and organization administrators.")))]
// verus-boundary 8c2c4d8637cd2214de4e65064fd4300e275a33997afc47eb5325730c723f3e43 Authenticates a paper moderator and returns the policy used to open new warning cases.
pub(super) async fn read(State(a): State<App>, h: HeaderMap) -> Result<Json<PolicyVersion>> {
    auth::paper_policy_reader(&a, &h).await?;
    Ok(Json(current(&a).await?))
}

#[utoipa::path(get,path="/api/v1/admin/papers/governance-policy/history",operation_id="listPaperGovernancePolicyHistory",
    params(("before"=Option<i64>,Query,description="Exclusive numeric revision cursor")),
    security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[]),("NyxIDProxy"=[],"NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),
    responses((status=200,body=PolicyHistory,description="Immutable policy receipts in descending revision order, including original settings at revision zero. Readable by paper moderators and organization administrators.")))]
// verus-boundary 5257bafd78790b8491004b47ce8bf743c5cf460c1b4a31a5e1bdc73605c12afa Queries the ID index below the exclusive cursor, appends the original settings on the last page, and applies verified prefix pagination.
pub(super) async fn history(
    State(a): State<App>,
    h: HeaderMap,
    Query(q): Query<HistoryPage>,
) -> Result<Json<PolicyHistory>> {
    auth::paper_policy_reader(&a, &h).await?;
    if q.before.is_some_and(|n| n < 0) {
        return Err(INVALID);
    }
    let filter = q.before.map(|n| doc! {"_id":{"$lt":n}}).unwrap_or_default();
    let mut cursor = versions(&a)
        .find(filter)
        .sort(doc! {"_id":-1})
        .limit(PAGE as i64 + 1)
        .await?;
    let mut entries = Vec::new();
    while let Some(row) = cursor.try_next().await? {
        entries.push(saved(row)?);
    }
    if entries.len() <= PAGE && q.before != Some(0) {
        entries.push(baseline());
    }
    let next_cursor = pagination::retain_page(&mut entries, PAGE).map(|i| entries[i].revision);
    Ok(Json(PolicyHistory {
        revisions: entries,
        next_cursor,
    }))
}

#[utoipa::path(get,path="/api/v1/admin/papers/governance-policy/preview",operation_id="previewPaperGovernancePolicy",
    params(("stage"=Stage,Query),("atMs"=i64,Query,description="Reference UTC time in Unix milliseconds"),("shortDays"=i32,Query),("longDays"=i32,Query)),
    security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[]),("NyxIDProxy"=[],"NyxIDForwardedBearer"=[]),("NyxIDServiceAccount"=[])),
    responses((status=200,body=PolicyPreview,description="Hypothetical suspension deadlines for the same stage and timestamp. Applies only to new warnings. Readable by paper moderators and organization administrators. Writes no receipts.")))]
// verus-boundary a92641464183b72db55af4a5c7eb6a07cd1616a5376deedeb64bebe69a9642d1 Authenticates a moderator and computes both hypothetical deadlines with the same verified functions as the live sanction.
pub(super) async fn preview(
    State(a): State<App>,
    h: HeaderMap,
    Query(q): Query<PreviewInput>,
) -> Result<Json<PolicyPreview>> {
    auth::paper_policy_reader(&a, &h).await?;
    if !revisions::valid_auto_review_durations(q.short_days, q.long_days) {
        return Err(INVALID);
    }
    let active = current(&a).await?;
    let long = matches!(q.stage, Stage::Long);
    let current_days = revisions::auto_suspension_days(long, active.short_days, active.long_days);
    let proposed_days = revisions::auto_suspension_days(long, q.short_days, q.long_days);
    Ok(Json(PolicyPreview {
        revision: active.revision,
        stage: q.stage,
        at_ms: q.at_ms,
        current_days,
        proposed_days,
        current_until_ms: revisions::auto_review_deadline(q.at_ms, current_days).ok_or(INVALID)?,
        proposed_until_ms: revisions::auto_review_deadline(q.at_ms, proposed_days)
            .ok_or(INVALID)?,
        applies_to: "new-warnings",
    }))
}

#[utoipa::path(put,path="/api/v1/admin/papers/governance-policy",operation_id="updatePaperGovernancePolicy",
    request_body=PolicyEdit,security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[])),
    responses((status=200,body=PolicyVersion,description="Published policy for new warnings. Browser administrators or an active personal administrator using the designated NyxID connection with a signed identity and account:read delegation can publish."),
    (status=400,description="Require a reason and 1 <= shortDays < longDays <= 365."),
    (status=409,description="Another policy has taken this revision.")))]
// verus-boundary 7441d9b8dfff2fcf0dbc8e725051457ff5d51232bae179d3ca1e02210b3b27ed Inserts the sole successor under MongoDB's unique revision ID and checks replays against the immutable original receipt.
pub(super) async fn publish(
    State(a): State<App>,
    h: HeaderMap,
    Json(edit): Json<PolicyEdit>,
) -> Result<Json<PolicyVersion>> {
    let actor = administrator(&a, &h, &Method::PUT).await?;
    if !revisions::valid_auto_review_durations(edit.short_days, edit.long_days)
        || !checked_text(&edit.reason, 2048)
    {
        return Err(INVALID);
    }
    let entries = versions(&a);
    let head = current(&a).await?.revision;
    if let Some(next) = revisions::policy_successor(head, edit.expected_revision) {
        let row = doc! {"_id":next,"shortDays":edit.short_days,"longDays":edit.long_days,
        "reason":&edit.reason,"changedBy":&actor,"changedAt":mongodb::bson::DateTime::now()};
        match entries.insert_one(&row).await {
            Ok(_) => return Ok(Json(saved(row)?)),
            Err(err) if store::duplicate_key(&err) => (),
            Err(err) => return Err(err.into()),
        }
    }
    let next = revisions::policy_successor(edit.expected_revision, edit.expected_revision)
        .ok_or(CONFLICT)?;
    let prior = entries.find_one(doc! {"_id":next}).await?.ok_or(CONFLICT)?;
    let prior = saved(prior)?;
    if !revisions::policy_replay(
        prior.changed_by.as_deref() == Some(actor.as_str()),
        prior.short_days == edit.short_days,
        prior.long_days == edit.long_days,
        prior.reason.as_deref() == Some(edit.reason.as_str()),
    ) {
        return Err(CONFLICT);
    }
    Ok(Json(prior))
}
