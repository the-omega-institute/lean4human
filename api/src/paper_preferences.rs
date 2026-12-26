//! Private defaults for a single problem. A mode is never publication consent.
use super::*;
use crate::auth_policy::{self as policy, OrcidSource};
use mongodb::bson::{self, doc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub(crate) const PATH: &str = "/api/v1/account/paper-preferences";
const COLLECTION: &str = "paperPreferences";
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "paper_preferences_revision_conflict");
const CORRUPT: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "invalid_paper_preferences");

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PaperMode {
    Lean,
    Paper,
    Doi,
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PaperPreferences {
    /// Start at zero. Use the last successful revision on PUT.
    #[schema(minimum = 0, maximum = 9007199254740991_i64)]
    revision: i64,
    /// Preferred task only. Even doi requires separate authorization for each edition.
    mode: PaperMode,
    /// May be empty. Up to 100 Unicode scalar values after trimming.
    #[schema(max_length = 100)]
    author_name: String,
    orcid_source: OrcidSource,
    /// PUT requires a valid iD for manual and null otherwise. A linked response
    /// reads the signed-in account's binding. Manual input never verifies ownership.
    #[schema(required = true)]
    #[serde(deserialize_with = "Deserialize::deserialize")]
    orcid: Option<String>,
}

// verus-boundary 8a029bd6c4fb3a9448d1bbb86242ee95176b2f91e0f1cc2f12ebf96a645d04f1 Decode external Unicode and ORCID text and return the binding lookup selected by paper_author_name and paper_orcid_lookup.
fn normalize(value: &mut PaperPreferences) -> Result<bool> {
    let name = value.author_name.trim();
    if !policy::paper_author_name(
        name.chars().count(),
        value
            .author_name
            .chars()
            .any(research_org::account::unsafe_character),
    ) {
        return Err(invalid("invalid_author_name"));
    }
    let canonical = value.orcid.as_deref().and_then(papers::orcid);
    let lookup = policy::paper_orcid_lookup(
        value.orcid_source,
        value.orcid.is_some(),
        canonical.is_some(),
    )
    .ok_or_else(|| invalid("invalid_orcid"))?;
    value.author_name = name.to_owned();
    value.orcid = canonical;
    Ok(lookup)
}

/// Read private settings. Missing preferences default to doi with an empty byline.
#[utoipa::path(get, path="/api/v1/account/paper-preferences", operation_id="getPaperPreferences", security(("BrowserSession"=[])),
    params(("X-Chrono-Expected-Subject" = Option<String>, Header, description = "Percent-encoded account subject")),
    responses((status=200, description="Current account's preferences", body=PaperPreferences),
        (status=401, description="Browser sign-in required"), (status=409, description="Account changed"),
        (status=503, description="Preferences or binding unavailable")))]
// verus-boundary 02a6c2c47ad9d53ca9849b9cababff42f57369ec52d3717a7bb1632bd7092198 Read one issuer-scoped MongoDB document, validate its fields and fetch a linked iD only from the authenticated account receipt.
pub(crate) async fn read(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Json<PaperPreferences>> {
    let (_, session) = orcid::browser_session(&app, &headers)?;
    let key = auth::account_key(&session.issuer, &session.subject);
    let Some(mut doc) = app
        .store
        .durable_collection(COLLECTION)
        .find_one(doc! {"_id":&key})
        .await?
    else {
        return Ok(Json(PaperPreferences {
            revision: 0,
            mode: PaperMode::Doi,
            author_name: String::new(),
            orcid_source: OrcidSource::None,
            orcid: None,
        }));
    };
    doc.remove("_id");
    let mut value: PaperPreferences = bson::deserialize_from_document(doc).map_err(|_| CORRUPT)?;
    if !policy::stored_paper_revision(value.revision) {
        return Err(CORRUPT);
    }
    if normalize(&mut value).map_err(|_| CORRUPT)? {
        value.orcid = orcid_store::read(&app, &key)
            .await?
            .map(|receipt| receipt.orcid);
    }
    Ok(Json(value))
}

/// Replace this account's preferences from a same-origin browser. A successful
/// write increments revision by one. Re-read after a conflict or lost response.
#[utoipa::path(put, path="/api/v1/account/paper-preferences", operation_id="savePaperPreferences", security(("BrowserSession"=[])),
    params(("X-Chrono-Expected-Subject" = String, Header, description = "Percent-encoded account subject"),
        ("Origin" = String, Header, description = "Portal origin")),
    request_body=PaperPreferences,
    responses((status=200, description="Saved preferences with the new revision and resolved iD", body=PaperPreferences),
        (status=400, description="Invalid revision, author name, iD or missing ORCID binding"),
        (status=401, description="Browser sign-in required"), (status=403, description="Origin rejected"),
        (status=409, description="account_changed or paper_preferences_revision_conflict"),
        (status=422, description="Invalid request shape"), (status=503, description="Storage unavailable. Re-read before retrying.")))]
// verus-boundary b4823abbf8d69ffff504c0bab300ccf75c4bf9b73c5ec27bac7c3fef0990e6a9 Authenticate the expected browser and origin, resolve the binding, and apply paper_preference_write and paper_preference_saved to MongoDB compare-and-replace.
pub(crate) async fn save(
    State(app): State<App>,
    headers: HeaderMap,
    Json(mut value): Json<PaperPreferences>,
) -> Result<Json<PaperPreferences>> {
    let (browser, session) = orcid::browser_session(&app, &headers)?;
    browser.origin(&headers)?;
    if !headers.contains_key("x-chrono-expected-subject") {
        return Err(ApiError(StatusCode::CONFLICT, "account_changed"));
    }
    let expected = value.revision;
    let (next, initial) =
        policy::paper_preference_write(expected).ok_or_else(|| invalid("invalid_revision"))?;
    let lookup = normalize(&mut value)?;
    let key = auth::account_key(&session.issuer, &session.subject);
    value.revision = next;
    // Snapshot the private fields before resolving linked iDs for the response.
    let row = bson::serialize_to_document(&value).map_err(|_| CORRUPT)?;
    if lookup {
        let binding = orcid_store::read(&app, &key)
            .await?
            .ok_or_else(|| invalid("orcid_not_linked"))?;
        value.orcid = Some(binding.orcid);
    }
    let preferences = app.store.durable_collection(COLLECTION);
    let result = if initial {
        // Even a damaged zero-revision document must survive a rejected first write.
        preferences
            .update_one(doc! {"_id":key}, doc! {"$setOnInsert":row})
            .upsert(true)
            .await
    } else {
        preferences
            .replace_one(doc! {"_id":key, "revision":expected}, row)
            .await
    };
    match result {
        Ok(r)
            if policy::paper_preference_saved(
                initial,
                r.upserted_id.is_some(),
                r.matched_count,
            ) =>
        {
            Ok(Json(value))
        }
        Ok(_) => Err(CONFLICT),
        Err(error) if store::duplicate_key(&error) => Err(CONFLICT),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
#[path = "../tests/paper_preferences.rs"]
mod tests;
