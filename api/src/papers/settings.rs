use super::*;

pub(super) const DEFAULT_THRESHOLD: i32 = 3;
const SETTINGS_ID: &str = "paper-review";

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReviewSettings {
    approval_threshold: i32,
}

pub(super) async fn approval_threshold(a: &App) -> Result<i32> {
    let saved = a
        .store
        .durable_collection("settings")
        .find_one(doc! {"_id": SETTINGS_ID})
        .await?;
    match saved {
        None => Ok(DEFAULT_THRESHOLD),
        Some(row) => row
            .get_i32("approvalThreshold")
            .ok()
            .filter(|&n| n > 0)
            .ok_or(DATA),
    }
}

async fn administrator(a: &App, h: &HeaderMap, method: &Method) -> Result<String> {
    let (_, actor) = permissions::administrator(a, h, method).await?;
    auth::expected_subject(h, Some(&actor.user.subject), false, true)?;
    Ok(actor.user.subject)
}

#[utoipa::path(get,path="/api/v1/admin/papers/settings",operation_id="readPaperReviewSettings",
    security(("BrowserSession"=[])),responses((status=200,body=ReviewSettings,description="Approval threshold for newly submitted paper versions.")))]
pub(super) async fn read(State(a): State<App>, h: HeaderMap) -> Result<Json<ReviewSettings>> {
    administrator(&a, &h, &Method::GET).await?;
    Ok(Json(ReviewSettings {
        approval_threshold: approval_threshold(&a).await?,
    }))
}

#[utoipa::path(put,path="/api/v1/admin/papers/settings",operation_id="updatePaperReviewSettings",
    request_body=ReviewSettings,security(("BrowserSession"=[])),responses((status=200,body=ReviewSettings,description="The saved default for new versions. Existing versions retain their threshold.")))]
pub(super) async fn update(
    State(a): State<App>,
    h: HeaderMap,
    Json(settings): Json<ReviewSettings>,
) -> Result<Json<ReviewSettings>> {
    let actor = administrator(&a, &h, &Method::PUT).await?;
    if settings.approval_threshold < 1 {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "invalid_paper_review_threshold",
        ));
    }
    let saved=a.store.durable_collection("settings").find_one_and_update(doc!{"_id":SETTINGS_ID},
        doc!{"$set":{"approvalThreshold":settings.approval_threshold,"updatedBy":actor},"$currentDate":{"updatedAt":true}})
        .upsert(true).return_document(ReturnDocument::After).await?.ok_or(DATA)?;
    summer::tracing::info!(
        event = "paper_review_settings_saved",
        approval_threshold = settings.approval_threshold
    );
    Ok(Json(ReviewSettings {
        approval_threshold: saved.get_i32("approvalThreshold").map_err(|_| DATA)?,
    }))
}
