//! The Gerrit project requirement is the authority for open versioned reviews.
use super::*;
use std::num::NonZeroU32;

const REQUIREMENT: &[&str] = &["submit_requirements", "Paper-Approval"];
const COUNT: &str = "label:Paper-Review=MAX,count>=";
const INVALID_RULE: ApiError = ApiError(StatusCode::CONFLICT, "unsupported_paper_review_rule");

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewSettings {
    approval_threshold: Option<u32>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ThresholdChange {
    approval_threshold: u32,
}

fn threshold(rule: &Value) -> Result<NonZeroU32> {
    let number = rule["submittability_expression"]
        .as_str()
        .and_then(|value| value.strip_prefix(COUNT))
        .and_then(|value| value.parse::<NonZeroU32>().ok())
        .filter(|number| number.get() <= i32::MAX as u32)
        .ok_or(INVALID_RULE)?;
    if rule["name"] != "Paper-Approval" {
        return Err(INVALID_RULE);
    }
    Ok(number)
}

#[utoipa::path(get, path="/api/v1/admin/papers/settings", operation_id="readPaperReviewSettings",
    security(("BrowserSession"=[])), responses((status=200,body=ReviewSettings,description="Current Gerrit approval threshold, or null when versioned reviews are not configured.")))]
pub(super) async fn read(State(a): State<App>, h: HeaderMap) -> Result<Json<ReviewSettings>> {
    let (_, actor) = permissions::administrator(&a, &h, &Method::GET).await?;
    auth::expected_subject(&h, Some(&actor.user.subject), false, true)?;
    let approval_threshold = match &a.gerrit {
        Some(gerrit) => {
            let rule = gerrit
                .project_request(&a.http, reqwest::Method::GET, REQUIREMENT, None)
                .await?;
            Some(threshold(&rule)?.get())
        }
        None => None,
    };
    Ok(Json(ReviewSettings { approval_threshold }))
}

#[utoipa::path(put, path="/api/v1/admin/papers/settings", operation_id="updatePaperReviewSettings",
    request_body=ThresholdChange, security(("BrowserSession"=[])),
    responses((status=200,body=ReviewSettings,description="Approval threshold saved by Gerrit.")))]
pub(super) async fn update(
    State(a): State<App>,
    h: HeaderMap,
    Json(input): Json<ThresholdChange>,
) -> Result<Json<ReviewSettings>> {
    let (_, actor) = permissions::administrator(&a, &h, &Method::PUT).await?;
    auth::expected_subject(&h, Some(&actor.user.subject), false, true)?;
    if input.approval_threshold == 0 || input.approval_threshold > i32::MAX as u32 {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "invalid_paper_review_threshold",
        ));
    }
    let gerrit = a.gerrit.as_ref().ok_or(MISSING)?;
    let rule = gerrit
        .project_request(&a.http, reqwest::Method::GET, REQUIREMENT, None)
        .await?;
    threshold(&rule)?;
    let mut edit = json!({
        "name": "Paper-Approval",
        "submittability_expression": format!("{COUNT}{}", input.approval_threshold),
    });
    for key in [
        "description",
        "applicability_expression",
        "override_expression",
        "allow_override_in_child_projects",
    ] {
        if let Some(value) = rule.get(key) {
            edit[key] = value.clone();
        }
    }
    let saved = gerrit
        .project_request(&a.http, reqwest::Method::PUT, REQUIREMENT, Some(&edit))
        .await?;
    Ok(Json(ReviewSettings {
        approval_threshold: Some(threshold(&saved)?.get()),
    }))
}
