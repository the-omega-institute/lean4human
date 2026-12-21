use super::*;
use crate::publication_policy::assignment;

const SETTINGS_ID: &str = "paper-review";

#[derive(Clone, Copy, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct SubmissionQuota {
    #[schema(minimum = 1)]
    pub(super) base: i32,
    #[schema(minimum = 1)]
    pub(super) credits_per_slot: i32,
    /// Must be at least the base allowance.
    #[schema(minimum = 1)]
    pub(super) cap: i32,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewSettings {
    approval_threshold: i32,
    orcid_reward: i32,
    submission_quota: SubmissionQuota,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) enum ReviewSettingsEdit {
    ApprovalThreshold(i32),
    OrcidReward(i32),
    SubmissionQuota(#[serde(deserialize_with = "quota_object")] SubmissionQuota),
}

// The usual Serde struct visitor also accepts a positional array.
// verus-boundary 204cbaf2cdd524b4ace054245993e34a0bc10f0d05b2a391cca3cdbc741c0c10 Restricts the Serde input for a quota edit to a named JSON object.
fn quota_object<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<SubmissionQuota, D::Error> {
    struct QuotaVisitor;
    impl<'de> serde::de::Visitor<'de> for QuotaVisitor {
        type Value = SubmissionQuota;

        // verus-boundary b5e4f7b448027b6b0fbb825e69991c2e81d599bfa15b568ceb2483aab242975c Describes the expected JSON object in Serde errors.
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a submission quota object")
        }

        // verus-boundary 226bc263ee9f0f490ce5710028f58ab182ca9871fa3edeb7c974cf73782cd334 Delegates the incoming named fields to the derived SubmissionQuota deserializer.
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            SubmissionQuota::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }

    input.deserialize_map(QuotaVisitor)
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

// verus-boundary beeb4a75639a4563a584985a0c2381a24ff7f79ef798e65437139578a4ae05b1 Uses assignment defaults for absent BSON and passes the three stored i32 fields to valid_quota.
fn quota(row: &Document) -> Result<SubmissionQuota> {
    if !row.contains_key("submissionQuota") {
        return Ok(SubmissionQuota {
            base: assignment::DEFAULT_BASE,
            credits_per_slot: assignment::DEFAULT_CREDITS_PER_SLOT,
            cap: assignment::DEFAULT_CAP,
        });
    }
    let stored = row.get_document("submissionQuota").map_err(|_| DATA)?;
    let base = stored.get_i32("base").map_err(|_| DATA)?;
    let credits_per_slot = stored.get_i32("creditsPerSlot").map_err(|_| DATA)?;
    let cap = stored.get_i32("cap").map_err(|_| DATA)?;
    if stored.len() != 3 || !assignment::valid_quota(base, credits_per_slot, cap) {
        return Err(DATA);
    }
    Ok(SubmissionQuota {
        base,
        credits_per_slot,
        cap,
    })
}

// verus-boundary 65edfdbd3fe7fe9b9f1139a79cb6c763cc74290c596479602bc5c77543b4f67c Reads only the quota from MongoDB for account and honors views.
pub(super) async fn submission_quota(a: &App) -> Result<SubmissionQuota> {
    quota(&load(a).await?)
}

// verus-boundary b5aed9caec4c03d5c30fa1c16c667648abdea3f03a6767a170f524a2172e89a5 Reads approval threshold and quota from one MongoDB document for opening a submission.
pub(super) async fn submission_settings(a: &App) -> Result<(i32, SubmissionQuota)> {
    let row = load(a).await?;
    Ok((threshold(&row)?, quota(&row)?))
}

// verus-boundary 4cfcf8cd24c00d163f0ff5f9aa236cf98947b7b6bc88121e321999ae89a74f61 Reads the current amount for an unbound account or a new ORCID receipt.
pub(crate) async fn orcid_reward(a: &App) -> Result<i32> {
    reward(&load(a).await?)
}

// verus-boundary 7432914ac4d5022764509007589a177aa8c1b611792713cb0ce50657aee5c04f Decodes all three settings from the same MongoDB document for the administrator.
fn settings(row: &Document) -> Result<ReviewSettings> {
    Ok(ReviewSettings {
        approval_threshold: threshold(row)?,
        orcid_reward: reward(row)?,
        submission_quota: quota(row)?,
    })
}

// verus-boundary 19f49e4d15612494512d838b3e51c990b26ab7b4a30fd4e8fc15737010b3eba5 Requires the current organizational administrator and checks the browser's pinned subject at the HTTP boundary.
pub(super) async fn administrator(a: &App, h: &HeaderMap, method: &Method) -> Result<String> {
    let (_, actor) = permissions::administrator(a, h, method).await?;
    auth::expected_subject(h, Some(&actor.user.subject), false, true)?;
    Ok(actor.user.subject)
}

#[utoipa::path(get,path="/api/v1/admin/papers/settings",operation_id="readPaperReviewSettings",
    security(("BrowserSession"=[]),("NyxIDProxy"=[],"NyxIDDelegation"=[])),responses((status=200,body=ReviewSettings,description="Approval threshold, first ORCID binding reward and pending submission quota.")))]
// verus-boundary 20d840ba7ae1e36692d22bb989be35fc76a00f8308358bc7b2b02f71db72ca10 Authenticates the administrator and renders the saved review settings.
pub(super) async fn read(State(a): State<App>, h: HeaderMap) -> Result<Json<ReviewSettings>> {
    permissions::read_administrator(&a, &h).await?;
    Ok(Json(settings(&load(&a).await?)?))
}

#[utoipa::path(put,path="/api/v1/admin/papers/settings",operation_id="updatePaperReviewSettings",
    request_body=ReviewSettingsEdit,security(("BrowserSession"=[])),responses((status=200,body=ReviewSettings,description="Update one setting. Replace the submission quota as a whole. Existing submissions and ORCID receipts are retained.")))]
// verus-boundary a8efe3477ef5b47a6b3328408adcb044d79d4c36f05500d326df7f516f63d80b Authorizes a single edit, checks it with threshold, orcid_reward or valid_quota and returns the MongoDB post-image.
pub(super) async fn update(
    State(a): State<App>,
    h: HeaderMap,
    Json(edit): Json<ReviewSettingsEdit>,
) -> Result<Json<ReviewSettings>> {
    let actor = administrator(&a, &h, &Method::PUT).await?;
    let mut changes = doc! {"updatedBy": actor};
    match edit {
        ReviewSettingsEdit::ApprovalThreshold(n) => {
            let value = workflow::threshold(true, Some(n))
                .ok_or_else(|| invalid("invalid_paper_review_threshold"))?;
            changes.insert("approvalThreshold", value);
        }
        ReviewSettingsEdit::OrcidReward(n) => {
            let value = workflow::orcid_reward(true, Some(n))
                .ok_or_else(|| invalid("invalid_orcid_reward"))?;
            changes.insert("orcidReward", value);
        }
        ReviewSettingsEdit::SubmissionQuota(q) => {
            if !assignment::valid_quota(q.base, q.credits_per_slot, q.cap) {
                return Err(invalid("invalid_submission_quota"));
            }
            changes.insert(
                "submissionQuota",
                serialize_to_document(&q).map_err(|_| DATA)?,
            );
        }
    }
    // Validate the prospective reply before writing, allowing replacement of a corrupt field.
    let mut candidate = load(&a).await?;
    candidate.extend(changes.clone());
    settings(&candidate)?;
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
    fn only_absent_quotas_use_the_defaults() {
        for row in [doc! {}, doc! {"approvalThreshold": 4, "orcidReward": 0}] {
            let saved = serde_json::to_value(settings(&row).unwrap()).unwrap();
            assert_eq!(
                saved["submissionQuota"],
                json!({"base":1,"creditsPerSlot":3,"cap":20})
            );
        }
        for row in [
            doc! {"submissionQuota": null},
            doc! {"submissionQuota": "invalid"},
            doc! {"submissionQuota": {"base":1,"cap":20}},
            doc! {"submissionQuota": {"base":1i64,"creditsPerSlot":3,"cap":20}},
            doc! {"submissionQuota": {"base":1,"creditsPerSlot":3.0,"cap":20}},
            doc! {"submissionQuota": {"base":1,"creditsPerSlot":3,"cap":null}},
            doc! {"submissionQuota": {"base":1,"creditsPerSlot":3,"cap":20,"other":0}},
            doc! {"submissionQuota": {"base":0,"creditsPerSlot":3,"cap":20}},
            doc! {"submissionQuota": {"base":1,"creditsPerSlot":0,"cap":20}},
            doc! {"submissionQuota": {"base":5,"creditsPerSlot":3,"cap":4}},
        ] {
            assert!(settings(&row).is_err(), "{row:?}");
            assert_eq!(reward(&row).unwrap(), 100);
        }
    }

    #[test]
    fn quota_reads_are_independent_of_orcid_reward() {
        let row = doc! {
            "approvalThreshold":4, "orcidReward":null,
            "submissionQuota":{"base":2,"creditsPerSlot":5,"cap":i32::MAX}
        };
        assert!(settings(&row).is_err());
        assert_eq!(threshold(&row).unwrap(), 4);
        assert_eq!(
            serde_json::to_value(quota(&row).unwrap()).unwrap(),
            json!({"base":2,"creditsPerSlot":5,"cap":2147483647})
        );
    }

    #[test]
    fn edits_require_one_complete_setting() {
        for invalid in [
            json!({}),
            json!({"unknown": 42}),
            json!({"orcidReward": null}),
            json!({"orcidReward": 1.5}),
            json!({"orcidReward": 2147483648i64}),
            json!({"approvalThreshold": 3, "orcidReward": 0}),
            json!({"submissionQuota": null}),
            json!({"submissionQuota": [1, 3, 20]}),
            json!({"submissionQuota": {"base":1,"cap":20}}),
            json!({"submissionQuota": {"base":1,"creditsPerSlot":1.5,"cap":20}}),
            json!({"submissionQuota": {"base":1,"creditsPerSlot":3,"cap":2147483648i64}}),
            json!({"submissionQuota": {"base":1,"creditsPerSlot":3,"cap":20,"other":0}}),
            json!({"submissionQuota": {"base":1,"creditsPerSlot":3,"cap":20},"orcidReward":0}),
        ] {
            assert!(serde_json::from_value::<ReviewSettingsEdit>(invalid).is_err());
        }
        assert!(matches!(
            serde_json::from_value::<ReviewSettingsEdit>(json!({"orcidReward": i32::MAX})),
            Ok(ReviewSettingsEdit::OrcidReward(i32::MAX))
        ));
        assert!(matches!(
            serde_json::from_str::<ReviewSettingsEdit>(
                r#"{"submissionQuota":{"base":1,"creditsPerSlot":3,"cap":2147483647}}"#
            ),
            Ok(ReviewSettingsEdit::SubmissionQuota(SubmissionQuota {
                base: 1,
                credits_per_slot: 3,
                cap: i32::MAX,
            }))
        ));
    }
}
