//! Public, version-bound corrections and competing reviews of one fixed edition.
use super::*;
use mongodb::bson::DateTime;

pub(super) fn comments_public(row: &Document) -> bool {
    version_review::managed(row)
        && matches!(
            row.get_str("status"),
            Ok("pending"
                | "adjudicating"
                | "changes-requested"
                | "verified"
                | "materializing"
                | "completed"
                | "blocked"
                | "superseded")
        )
}

pub(super) fn can_revise(a: &App, row: &Document) -> bool {
    a.gerrit.is_some()
        && version_review::managed(row)
        && matches!(
            row.get_str("status"),
            Ok("pending" | "adjudicating" | "changes-requested")
        )
}

pub(super) async fn decision_base(
    a: &App,
    service: &crate::gerrit::Gerrit,
    slot: &str,
    previous: Option<&Document>,
) -> Result<String> {
    let slots = a.store.durable_collection("paper_decisions");
    if let Some(row) = slots.find_one(doc! {"_id":slot}).await? {
        return Ok(row.get_str("base").map_err(|_| DATA)?.to_owned());
    }
    let base = match previous.and_then(|r| r.get_str("decisionBase").ok()) {
        Some(base) => base.to_owned(),
        None => service.initial_revision(&a.http).await?,
    };
    match slots.insert_one(doc! {"_id":slot,"base":&base}).await {
        Ok(_) => Ok(base),
        Err(e) if store::duplicate_key(&e) => {
            let row = slots.find_one(doc! {"_id":slot}).await?.ok_or(DATA)?;
            Ok(row.get_str("base").map_err(|_| DATA)?.to_owned())
        }
        Err(e) => Err(e.into()),
    }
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
fn contributor(account: &str) -> String {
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
    params(("id"=String,Path),("before"=Option<String>,Query)),responses((status=200,description="Public competing versions for the same fixed paper edition.")))]
pub(super) async fn versions(
    State(a): State<App>,
    Path(raw): Path<String>,
    Query(q): Query<Page>,
) -> Result<Json<Value>> {
    let paper = public_round(&a, &raw).await?;
    let mut filter = doc! {"decisionSlot":paper.get_str("decisionSlot").map_err(|_|DATA)?,"status":{"$in":["pending","adjudicating","changes-requested","verified","materializing","completed","blocked","superseded"]}};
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
            value["contributor"] = json!(contributor(row.get_str("owner").map_err(|_| DATA)?));
            if let Ok(prior) = row.get_str("supersedes") {
                value["supersedes"] = json!(prior);
            }
            Ok(value)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(Json(json!({"papers":versions,"nextCursor":next})))
}
