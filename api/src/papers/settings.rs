use super::*;

const SETTINGS_ID: &str = "paper-review";

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewSettings {
    approval_threshold: i32,
    orcid_reward: i32,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) enum ReviewSettingsEdit {
    ApprovalThreshold(i32),
    OrcidReward(i32),
}

// verus-boundary 2865a07479056640b7c0a80f122d2036d5601cf9703fb25da3ada2db5be1d0d6 Reads the MongoDB settings document once, treating an absent document as having no saved fields.
async fn load(a: &App) -> Result<Document> {
    Ok(a.store
        .durable_collection("settings")
        .find_one(doc! {"_id": SETTINGS_ID})
        .await?
        .unwrap_or_default())
}

// verus-boundary 5e7a16f6c74043d397b7b26ec1f228059e85561636278cc8f40f54dd3f4fafb7 Passes BSON field presence and the exact i32, if any, to the verified threshold selection.
fn threshold(row: &Document) -> Result<i32> {
    workflow::threshold(
        row.contains_key("approvalThreshold"),
        row.get_i32("approvalThreshold").ok(),
    )
    .ok_or(DATA)
}

// verus-boundary a2366eb5ef2d1722b183ea4287cb0ffe1a51aec9483c419fc2199346ba226f17 Distinguishes a missing BSON field from invalid stored data for the shared orcid_reward policy.
fn reward(row: &Document) -> Result<i32> {
    workflow::orcid_reward(
        row.contains_key("orcidReward"),
        row.get_i32("orcidReward").ok(),
    )
    .ok_or(DATA)
}

// verus-boundary 27f872858fc4f42bedd3e7284bec7dc91c07718ad9e8165749953040a69fd330 Reads only the approval rule needed when opening a paper round.
pub(super) async fn approval_threshold(a: &App) -> Result<i32> {
    threshold(&load(a).await?)
}

// verus-boundary 4cfcf8cd24c00d163f0ff5f9aa236cf98947b7b6bc88121e321999ae89a74f61 Reads the current amount for an unbound account or a new ORCID receipt.
pub(crate) async fn orcid_reward(a: &App) -> Result<i32> {
    reward(&load(a).await?)
}

// verus-boundary 973a6f4cae04419b88328d8427b4a1a9a23c379004d79657e6fa51901ce9928a Decodes both verified settings from the same MongoDB snapshot for the administrator.
fn settings(row: &Document) -> Result<ReviewSettings> {
    Ok(ReviewSettings {
        approval_threshold: threshold(row)?,
        orcid_reward: reward(row)?,
    })
}

// verus-boundary 19f49e4d15612494512d838b3e51c990b26ab7b4a30fd4e8fc15737010b3eba5 Requires the current organizational administrator and checks the browser's pinned subject at the HTTP boundary.
pub(super) async fn administrator(a: &App, h: &HeaderMap, method: &Method) -> Result<String> {
    let (_, actor) = permissions::administrator(a, h, method).await?;
    auth::expected_subject(h, Some(&actor.user.subject), false, true)?;
    Ok(actor.user.subject)
}

#[utoipa::path(get,path="/api/v1/admin/papers/settings",operation_id="readPaperReviewSettings",
    security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[])),responses((status=200,body=ReviewSettings,description="Approval threshold for new versions and reward for first ORCID bindings.")))]
// verus-boundary e97afb71faeb70cd67bbbe54358b937d079c49f184ab4b6e5be93410193e43d2 Authenticates the administrator and renders the saved review settings.
pub(super) async fn read(State(a): State<App>, h: HeaderMap) -> Result<Json<ReviewSettings>> {
    permissions::read_administrator(&a, &h).await?;
    Ok(Json(settings(&load(&a).await?)?))
}

#[utoipa::path(put,path="/api/v1/admin/papers/settings",operation_id="updatePaperReviewSettings",
    request_body=ReviewSettingsEdit,security(("BrowserSession"=[])),responses((status=200,body=ReviewSettings,description="Update one setting. Existing paper versions and ORCID receipts retain their values.")))]
// verus-boundary 70b819e5908647a1e9461e32d0db367ba8624328de9936fb143494a2b574d8d2 Authenticates the administrator, validates the requested field through threshold or orcid_reward and returns the MongoDB post-image.
pub(super) async fn update(
    State(a): State<App>,
    h: HeaderMap,
    Json(edit): Json<ReviewSettingsEdit>,
) -> Result<Json<ReviewSettings>> {
    let actor = administrator(&a, &h, &Method::PUT).await?;
    let (field, value) = match edit {
        ReviewSettingsEdit::ApprovalThreshold(n) => (
            "approvalThreshold",
            workflow::threshold(true, Some(n))
                .ok_or_else(|| invalid("invalid_paper_review_threshold"))?,
        ),
        ReviewSettingsEdit::OrcidReward(n) => (
            "orcidReward",
            workflow::orcid_reward(true, Some(n)).ok_or_else(|| invalid("invalid_orcid_reward"))?,
        ),
    };
    let mut changes = doc! {"updatedBy": actor};
    changes.insert(field, value);
    let saved = a
        .store
        .durable_collection("settings")
        .find_one_and_update(
            doc! {"_id": SETTINGS_ID},
            doc! {"$set": changes, "$currentDate": {"updatedAt": true}},
        )
        .upsert(true)
        .return_document(ReturnDocument::After)
        .await?
        .ok_or(DATA)?;
    let current = settings(&saved)?;
    summer::tracing::info!(
        event = "paper_review_settings_saved",
        approval_threshold = current.approval_threshold,
        orcid_reward = current.orcid_reward
    );
    Ok(Json(current))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_corrupt_rewards_are_distinct() {
        let legacy = doc! {"approvalThreshold": 4};
        assert_eq!(reward(&legacy).unwrap(), 100);
        let only_reward = doc! {"orcidReward": i32::MAX};
        let current = settings(&only_reward).unwrap();
        assert_eq!(current.orcid_reward, i32::MAX);
        assert_eq!(current.approval_threshold, 3);
        for row in [
            doc! {"orcidReward": -1},
            doc! {"orcidReward": "100"},
            doc! {"orcidReward": null},
            doc! {"orcidReward": i64::MAX},
        ] {
            assert!(reward(&row).is_err());
            assert_eq!(threshold(&row).unwrap(), 3);
        }
        let bad_threshold = doc! {"approvalThreshold": null, "orcidReward": 0};
        assert_eq!(reward(&bad_threshold).unwrap(), 0);
        assert!(settings(&bad_threshold).is_err());
    }

    #[test]
    fn edits_require_one_named_i32() {
        for invalid in [
            json!({}),
            json!({"unknown": 42}),
            json!({"orcidReward": null}),
            json!({"orcidReward": 1.5}),
            json!({"orcidReward": 2147483648i64}),
            json!({"approvalThreshold": 3, "orcidReward": 0}),
        ] {
            assert!(serde_json::from_value::<ReviewSettingsEdit>(invalid).is_err());
        }
        assert!(matches!(
            serde_json::from_value::<ReviewSettingsEdit>(json!({"orcidReward": i32::MAX})),
            Ok(ReviewSettingsEdit::OrcidReward(i32::MAX))
        ));
    }
}
