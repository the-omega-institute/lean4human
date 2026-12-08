//! Public, version-bound corrections and competing reviews of one fixed edition.
use super::*;
use mongodb::bson::DateTime;

const OPEN_REVISION_STATES: [&str; 2] = ["changes-requested", "superseded"];

pub(super) fn public_filter() -> Document {
    doc! {"$or": [
        {"status": {"$in": PUBLIC_STATES.to_vec()}},
        {"decisionSlot": {"$type": "string"}, "status": {"$in": OPEN_REVISION_STATES.to_vec()}}
    ]}
}

pub(super) fn comments_public(row: &Document) -> bool {
    row.contains_key("decisionSlot")
        && row.get_str("status").is_ok_and(|state| {
            PUBLIC_STATES.contains(&state) || OPEN_REVISION_STATES.contains(&state)
        })
}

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

pub(super) async fn addressed_authors(a: &App, input: &Inventory) -> Result<Vec<String>> {
    let ids = &input.addressed_comments;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let parent = parse_id(input.supersedes.as_deref().ok_or(BAD)?)?;
    if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Err(BAD);
    }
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

pub(super) fn can_revise(row: &Document) -> bool {
    row.get_str("status").is_ok_and(|raw| {
        revisions::may_revise(
            Phase::from_stored(raw),
            row.contains_key("decisionSlot"),
            false,
        )
    })
}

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
pub(super) fn contributor(account: &str) -> String {
    auth::sha256(&format!("paper-public-contributor/{account}"))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CommentInput {
    locator: Option<String>,
    message: String,
}

fn public_comment(row: &Document) -> Result<Value> {
    Ok(json!({
        "id":row.get_str("_id").map_err(|_|DATA)?,
        "contributor":contributor(row.get_str("author").map_err(|_|DATA)?),
        "locator":row.get_str("locator").ok(),
        "message":row.get_str("message").map_err(|_|DATA)?,
        "createdAt":row.get_datetime("createdAt").map_err(|_|DATA)?.try_to_rfc3339_string().map_err(|_|DATA)?,
    }))
}

#[utoipa::path(post,path="/api/v1/papers/{id}/comments",operation_id="commentOnPaperRevision",
    request_body=CommentInput,params(("id"=String,Path)),security(("BrowserSession"=[]),("NyxIDProxy"=[])),
    responses((status=200,description="A public correction on the exact paper revision, optionally referencing a locator.")))]
pub(super) async fn post_comment(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Json(input): Json<CommentInput>,
) -> Result<Json<Value>> {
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
    let paper_id = paper.get_object_id("_id").map_err(|_| DATA)?;
    let link = auth::sha256(&json!([paper_id.to_hex(), key, input.locator, message]).to_string());
    let mut row = doc! {"_id":&link,"paperId":paper_id,"author":&key,"message":message,"createdAt":DateTime::now(),"sequence":ObjectId::new()};
    if let Some(locator) = input.locator {
        row.insert("locator", locator);
    }
    let comments = a.store.durable_collection("paper_comments");
    match comments.insert_one(&row).await {
        Ok(_) => Ok(Json(public_comment(&row)?)),
        Err(e) if store::duplicate_key(&e) => {
            let saved = comments.find_one(doc! {"_id":link}).await?.ok_or(DATA)?;
            Ok(Json(public_comment(&saved)?))
        }
        Err(e) => Err(e.into()),
    }
}

#[utoipa::path(get,path="/api/v1/papers/{id}/comments/{commentId}",operation_id="readPaperCorrection",
    params(("id"=String,Path),("commentId"=String,Path)),responses((status=200,description="One public correction on its original revision.")))]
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
    params(("id"=String,Path),("before"=Option<String>,Query)),responses((status=200,description="Public comments on one exact revision, newest first.")))]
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
        json!({"comments":rows.iter().map(public_comment).collect::<Result<Vec<_>>>()?,"nextCursor":next}),
    ))
}

#[utoipa::path(get,path="/api/v1/papers/{id}/versions",operation_id="readPaperVersions",
    params(("id"=String,Path),("before"=Option<String>,Query)),responses((status=200,description="Public competing versions for the same fixed paper edition, newest first, each with its submittedAt timestamp.")))]
pub(super) async fn versions(
    State(a): State<App>,
    Path(raw): Path<String>,
    Query(q): Query<Page>,
) -> Result<Json<Value>> {
    let paper = public_round(&a, &raw).await?;
    let mut filter = public_filter();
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
        .projection(doc! {"title":1,"status":1,"pointCount":1,"owner":1,"supersedes":1})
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
            let mut value = summary(row)?;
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
