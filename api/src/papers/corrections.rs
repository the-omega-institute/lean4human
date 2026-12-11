//! Public, version-bound corrections and competing reviews of one fixed edition.
use super::community::text_field;
use super::*;
use mongodb::bson::DateTime;

const OPEN_REVISION_STATES: [&str; 2] = ["changes-requested", "superseded"];

// verus-boundary 7ed73690cb1badf933691b4a1cbe417f674c88627ee99280c360f0200a3ad473 Builds the MongoDB query for public rounds and versioned open revisions.
pub(super) fn public_filter(revision_states: &[&str]) -> Document {
    doc! {"$or": [
        {"status": {"$in": PUBLIC_STATES.to_vec()}},
        {"decisionSlot": {"$type": "string"}, "status": {"$in": revision_states.to_vec()}}
    ]}
}

// verus-boundary 3ca3b215d7a322ddba0ef1db551684eb275964a90183455fadcef3c0741c9037 Reads the current phase and source of the superseded milestone for the verified change-request history rule.
pub(super) fn revision_requested(row: &Document) -> bool {
    let status = row.get_str("status").ok();
    let superseded_from_changes = row
        .get_array("milestones")
        .ok()
        .and_then(|events| events.last())
        .and_then(|event| event.as_document())
        .is_some_and(|event| {
            event.get_str("status").ok() == Some("superseded")
                && event.get_str("from").ok() == Some("changes-requested")
        });
    workflow::retains_change_request(
        status == Some("changes-requested"),
        status == Some("superseded"),
        superseded_from_changes,
    )
}

// verus-boundary 4ce5ed897da6191fe653b8f638d4ecd5c4eb182d0d3b3f84944e5fd36aacfbbc Decodes the decision slot and stored phase into the versioned comments_public decision.
pub(super) fn comments_public(row: &Document) -> bool {
    let state = row.get_str("status").ok();
    workflow::comments_public(
        row.contains_key("decisionSlot"),
        state.is_some_and(|s| PUBLIC_STATES.contains(&s)),
        state.is_some_and(|s| OPEN_REVISION_STATES.contains(&s)),
    )
}

// verus-boundary 3524ea2a801e21c20a9002beb066f034df89e993755fd5151c7c48e81f7f2c66 Initializes MongoDB lookup indexes for revision history and comments.
pub(super) async fn indexes(a: &App, rounds: &Collection<Document>) -> Result<()> {
    rounds
        .create_index(
            IndexModel::builder()
                .keys(doc! {"sourceSha256":1, "_id":-1})
                .build(),
        )
        .await?;
    a.store
        .durable_collection("paper_comments")
        .create_index(
            IndexModel::builder()
                .keys(doc! {"paperId":1,"sequence":-1})
                .build(),
        )
        .await?;
    Ok(())
}

// Only publish the scientific findings of a returned version. Assignment IDs,
// ballots, reviewer identities, and moderation cases retain their existing access controls.
// verus-boundary b10309a03619eb214ff4edb9b466901b0e750f0631a9f0e027fd01891a6006a3 Serializes only the scientific fields and recorded outcome from a stored finding.
pub(super) fn finding_result(finding: &Document) -> Result<Value> {
    Ok(json!({
        "locator": text_field(finding, "locator")?,
        "claim": text_field(finding, "claim")?,
        "evidence": text_field(finding, "evidence")?,
        "status": text_field(finding, "status")?,
        "resolutionEvidence": finding.get_str("resolutionEvidence").ok(),
    }))
}

// verus-boundary 757bed4eeb0600f39476b31b6bb75012b32d05af0e2290cb0274a4ce4401d016 Projects stored objection reports into public coverage and locator evidence while omitting identifying fields.
pub(super) fn revision_findings(row: &Document) -> Result<Value> {
    let mut findings = Vec::new();
    for vote in row.get_array("votes").map_err(|_| DATA)? {
        let vote = vote.as_document().ok_or(DATA)?;
        if vote.get_bool("approved").map_err(|_| DATA)? {
            continue;
        }
        let report = vote.get_document("report").map_err(|_| DATA)?;
        let mut checks = Vec::new();
        for check in report.get_array("checks").map_err(|_| DATA)? {
            let check = check.as_document().ok_or(DATA)?;
            checks.push(json!({"locator":check.get_str("locator").map_err(|_|DATA)?,
                "evidence":check.get_str("evidence").map_err(|_|DATA)?}));
        }
        findings.push(
            json!({"coverage":report.get_str("coverage").map_err(|_|DATA)?,
            "checks":checks,"objectionResponse": report.get_str("objectionResponse").ok()}),
        );
    }
    Ok(json!(findings))
}

// verus-boundary f1b6bdc36b87ff2ae50a192970e035eca38bdb1f638f1d5da286858ebd03eefe Checks distinct comment IDs through addressable_comments and fetches their matching parent-version authors from MongoDB.
pub(super) async fn addressed_authors(a: &App, input: &Inventory) -> Result<Vec<String>> {
    let ids = &input.addressed_comments;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let unique = ids.iter().collect::<HashSet<_>>().len();
    if !workflow::addressable_comments(ids.len(), unique, input.supersedes.is_some()) {
        return Err(BAD);
    }
    let parent = parse_id(input.supersedes.as_deref().ok_or(BAD)?)?;
    let rows: Vec<Document> = a
        .store
        .durable_collection("paper_comments")
        .find(doc! {"paperId":parent,"_id":{"$in":ids}})
        .projection(doc! {"author":1})
        .await?
        .try_collect()
        .await?;
    if rows.len() != ids.len() {
        return Err(BAD);
    }
    rows.iter()
        .map(|r| r.get_str("author").map(str::to_owned).map_err(|_| DATA))
        .collect()
}

// verus-boundary 12881459bcff05775965bcba02e95f23b46b1e639700ce509655946809e11f60 Normalizes the stored phase and version marker into the verified may_revise decision.
pub(super) fn can_revise(row: &Document) -> bool {
    row.get_str("status").is_ok_and(|raw| {
        revisions::may_revise(
            Phase::from_stored(raw),
            row.contains_key("decisionSlot"),
            false,
        )
    })
}

// verus-boundary 2ce04528bdfcd0c75c479ee1b8af05a0ce1a8b05447bfac291fd0b8faad5cfe5 Retrieves the MongoDB round and applies comments_public before returning the commentable version.
async fn public_round(a: &App, raw: &str) -> Result<Document> {
    let r = collection(a)
        .await?
        .find_one(doc! {"_id":parse_id(raw)?})
        .await?
        .ok_or(MISSING)?;
    if comments_public(&r) {
        Ok(r)
    } else {
        Err(MISSING)
    }
}

// Public attribution is local to the paper workflow. Never publish the raw NyxID subject.
// verus-boundary 92d99a9e4fbb8e94d228adab69db12266aea6bf73613202a1dfb15151f2f4220 Creates the paper workflow's pseudonymous attribution using a domain-specific SHA-256 input.
pub(super) fn contributor(account: &str) -> String {
    auth::sha256(&format!("paper-public-contributor/{account}"))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CommentInput {
    locator: Option<String>,
    message: String,
}

// verus-boundary 2b487277ee4e427d06c5aaa04d43eb6ab79b72cb819d360593ddab6a59a7ec92 Serializes one stored comment with public contributor attribution and timestamp.
fn public_comment(row: &Document) -> Result<Value> {
    Ok(json!({
        "id":row.get_str("_id").map_err(|_|DATA)?,
        "contributor":contributor(row.get_str("author").map_err(|_|DATA)?),
        "locator":row.get_str("locator").ok(),
        "message":row.get_str("message").map_err(|_|DATA)?,
        "createdAt":row.get_datetime("createdAt").map_err(|_|DATA)?.try_to_rfc3339_string().map_err(|_|DATA)?,
    }))
}

// verus-boundary f95f57e20712972a776c39efde99cae92ba6d664a8c2668edeb93fc8c2c2d6d5 Projects the stored correction with a display label and verified readable text.
fn reading_comment(row: &Document) -> Result<Value> {
    let mut data = public_comment(row)?;
    reading_locator(&mut data, "");
    reading_field(&mut data, "message", "");
    Ok(data)
}

#[utoipa::path(post,path="/api/v1/papers/{id}/comments",operation_id="commentOnPaperRevision",
    request_body=CommentInput,params(("id"=String,Path)),security(("BrowserSession"=[]),("NyxIDProxy"=[])),
    responses((status=200,description="A public correction on the exact paper revision, optionally referencing a locator.")))]
// verus-boundary 2c5647b73ba00574e4a6ae8d167788130c622251c14682b9585944f8d7b98bd3 Authenticates the caller, verifies the target round, writes its comment and resolves duplicate MongoDB writes by the request key.
pub(super) async fn post_comment(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Json(input): Json<CommentInput>,
) -> Result<Response> {
    let (issuer, subject, _) = auth::paper_principal(&a, &h, &Method::POST, false).await?;
    let key = account_key(&issuer, &subject);
    let paper = public_round(&a, &raw).await?;
    if community::submission_limit(&a, &key, 0).await? == 0 {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "paper_participation_restricted",
        ));
    }
    let message = input.message.trim();
    if !checked_text(message, 8192) {
        return Err(BAD);
    }
    let paper_id = paper.get_object_id("_id").map_err(|_| DATA)?;
    let link = auth::sha256(&json!([paper_id.to_hex(), key, input.locator, message]).to_string());
    let mut row = doc! {"_id":&link,"paperId":paper_id,"author":&key,"message":message,"createdAt":DateTime::now(),"sequence":ObjectId::new()};
    if let Some(locator) = &input.locator {
        row.insert("locator", locator);
    }
    let comments = a.store.durable_collection("paper_comments");
    let display = publishing::display_plain(message, "/message").and_then(|_| {
        input
            .locator
            .as_deref()
            .map_or(Ok(()), |text| publishing::display_plain(text, "/locator"))
    });
    if let Err(error) = display {
        if let Some(saved) = comments.find_one(doc! {"_id":&link}).await? {
            return Ok(Json(public_comment(&saved)?).into_response());
        }
        return Ok(error.into_response());
    }
    if let Some(locator) = &input.locator {
        if !paper
            .get_array("points")
            .map_err(|_| DATA)?
            .iter()
            .any(|p| {
                p.as_document().and_then(|d| d.get_str("locator").ok()) == Some(locator.as_str())
            })
        {
            return Err(BAD);
        }
    }
    match comments.insert_one(&row).await {
        Ok(_) => Ok(Json(public_comment(&row)?).into_response()),
        Err(e) if store::duplicate_key(&e) => {
            let saved = comments.find_one(doc! {"_id":link}).await?.ok_or(DATA)?;
            Ok(Json(public_comment(&saved)?).into_response())
        }
        Err(e) => Err(e.into()),
    }
}

#[utoipa::path(get,path="/api/v1/papers/{id}/comments/{commentId}",operation_id="readPaperCorrection",
    params(("id"=String,Path),("commentId"=String,Path)),responses((status=200,description="One public correction on its original revision.")))]
// verus-boundary e30b1c42ee3564c1b91c24a8c3b0ac4beacdd8d66e1aebf4b9e88b0c9eff41e6 Fetches the public round and its associated comment by their stored identifiers.
pub(super) async fn read_comment(
    State(a): State<App>,
    Path((raw, comment_id)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let paper = public_round(&a, &raw).await?;
    let row = a
        .store
        .durable_collection("paper_comments")
        .find_one(doc! {
            "_id": comment_id, "paperId":paper.get_object_id("_id").map_err(|_|DATA)?
        })
        .await?
        .ok_or(MISSING)?;
    Ok(Json(public_comment(&row)?))
}

#[utoipa::path(get,path="/api/v1/papers/{id}/comments",operation_id="readPaperCorrections",
    params(("id"=String,Path),("before"=Option<String>,Query,description="Pass the previous response’s nextCursor to read the next page. A null nextCursor ends pagination.")),responses((status=200,description="Public comments on one exact revision, newest first.")))]
// verus-boundary eecab12894de5d289ceb360819f9c5737fa7c172df27a40405c6c62a0a7cf67b Queries a version's public comments using the sequence cursor and serializes the result.
pub(super) async fn list(
    State(a): State<App>,
    Path(raw): Path<String>,
    Query(q): Query<Page>,
) -> Result<Json<Value>> {
    let paper = public_round(&a, &raw).await?;
    let mut filter = doc! {"paperId":paper.get_object_id("_id").map_err(|_|DATA)?};
    if let Some(before) = q.before {
        filter.insert("sequence", doc! {"$lt":parse_id(&before)?});
    }
    let mut rows: Vec<Document> = a
        .store
        .durable_collection("paper_comments")
        .find(filter)
        .sort(doc! {"sequence":-1})
        .limit(PAGE as i64 + 1)
        .await?
        .try_collect()
        .await?;
    let next = pagination::retain_page(&mut rows, PAGE)
        .map(|index| {
            rows[index]
                .get_object_id("sequence")
                .map(|id| id.to_hex())
                .map_err(|_| DATA)
        })
        .transpose()?;
    Ok(Json(
        json!({"comments":rows.iter().map(reading_comment).collect::<Result<Vec<_>>>()?,"nextCursor":next}),
    ))
}

#[utoipa::path(get,path="/api/v1/papers/{id}/versions",operation_id="readPaperVersions",
    params(("id"=String,Path),("before"=Option<String>,Query,description="Pass the previous response’s nextCursor to read the next page. A null nextCursor ends pagination.")),responses((status=200,description="Public competing versions for the same fixed paper edition, newest first, each with its submittedAt timestamp.")))]
// verus-boundary 1f9855ee2901c55e16ef6648bce832ff71ae470977fb6964b79edffbf6702f69 Queries the public versions by paper identity and encodes their summaries and cursors.
pub(super) async fn versions(
    State(a): State<App>,
    Path(raw): Path<String>,
    Query(q): Query<Page>,
) -> Result<Json<Value>> {
    let paper = public_round(&a, &raw).await?;
    let mut filter = public_filter(&OPEN_REVISION_STATES);
    filter.insert(
        "sourceSha256",
        paper.get_str("sourceSha256").map_err(|_| DATA)?,
    );
    filter.insert("decisionSlot", doc! {"$type":"string"});
    if let Some(before) = q.before {
        filter.insert("_id", doc! {"$lt":parse_id(&before)?});
    }
    let mut rows: Vec<Document> = collection(&a)
        .await?
        .find(filter)
        .projection(doc! {"title":1,"status":1,"pointCount":1,"owner":1,"supersedes":1,"paperIdentity":1,"sourceUrl":1})
        .sort(doc! {"_id":-1})
        .limit(PAGE as i64 + 1)
        .await?
        .try_collect()
        .await?;
    let next = pagination::retain_page(&mut rows, PAGE)
        .map(|index| id(&rows[index]))
        .transpose()?;
    let versions = rows
        .iter()
        .map(|row| {
            let mut value = reading_summary(row)?;
            value["submittedAt"] = json!(submitted_at(row)?);
            value["contributor"] = json!(contributor(row.get_str("owner").map_err(|_| DATA)?));
            if let Ok(prior) = row.get_str("supersedes") {
                value["supersedes"] = json!(prior);
            }
            Ok(value)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Json(json!({"papers":versions,"nextCursor":next})))
}
