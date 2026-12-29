//! Site-bound standing research mandates. Public materials retain their own licence.
use super::*;
use crate::auth_policy as policy;
use axum::http::Method;
use mongodb::bson::{self, doc, Document};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub(crate) const PATH: &str = "/api/v1/account/research-consent";
const COLLECTION: &str = "researchConsent";
const VERSION: &str = "2026-12-30.1";
const TERMS: &str = include_str!("research-agreement.json");
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "research_consent_changed");
const CORRUPT: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "research_consent_unavailable",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Scope {
    Research,
    Proof,
    Inventory,
    Paper,
    Joint,
    Identity,
    Github,
    Zenodo,
    Transfer,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Decision {
    /// On PUT send the last observed revision, initially zero. Empty scopes withdraw.
    revision: i64,
    terms_version: String,
    /// Unpadded base64url SHA-256 of the exact bilingual terms.
    terms_digest: String,
    scopes: Vec<Scope>,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Change {
    #[serde(flatten)]
    decision: Decision,
    /// UTC epoch milliseconds.
    changed_at: i64,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Consent {
    #[serde(flatten)]
    decision: Decision,
    #[schema(required = true)]
    changed_at: Option<i64>,
    /// Old terms retain their original receipt and never grant current authority.
    history: Vec<Change>,
}

// verus-boundary 3cd8c7c2fc35d28930fed1e24437250e23f440ebb629e3911377beb25bbe75b9 Derive the private storage key from the configured site and the verified issuer/subject key.
fn key(app: &App, account: &str) -> Result<String> {
    let origin = app
        .browser
        .as_ref()
        .map(auth::Browser::public_origin)
        .ok_or(CORRUPT)?;
    Ok(auth::sha256(&json!([origin, account]).to_string()))
}

// verus-boundary d5e8c10af9b626cb41197a2512dfbd7390f3d856b6895f8baaf201d848636e3f Decode wire scope membership and uniqueness for the verified consent_scopes decision.
fn valid(scopes: &[Scope]) -> bool {
    use Scope::*;
    let has = |scope| scopes.contains(&scope);
    policy::consent_scopes(policy::ConsentScopes {
        empty: scopes.is_empty(),
        duplicate: scopes
            .iter()
            .enumerate()
            .any(|(i, s)| scopes[..i].contains(s)),
        research: has(Research),
        paper: has(Paper),
        joint: has(Joint),
        identity: has(Identity),
        transfer: has(Transfer),
        github: has(Github),
        zenodo: has(Zenodo),
    })
}

// verus-boundary f3b929b6201ebcd06e689935875f84ac7c1087ad8a2d09a444f6a0fa4f049bab Bind the receipt to the compiled agreement version and the digest of the exact bytes.
fn same_terms(value: &Decision) -> bool {
    value.terms_version == VERSION && value.terms_digest == auth::sha256(TERMS)
}

// verus-boundary 84b9fe716e4da5751ba5292e264b9d5b71157e514af11176ca1c133b8249d49b Read one durable per-site record and reconstruct current scopes from the last embedded decision without caching.
async fn load(app: &App, id: &str) -> Result<Consent> {
    let row = app
        .store
        .durable_collection(COLLECTION)
        .find_one(doc! {"_id":id})
        .await?;
    let (revision, history) = match row {
        None => (0, Vec::new()),
        Some(mut row) => {
            let revision = row.get_i64("revision").map_err(|_| CORRUPT)?;
            let history: Vec<Change> =
                bson::deserialize_from_bson(row.remove("history").ok_or(CORRUPT)?)
                    .map_err(|_| CORRUPT)?;
            if !policy::stored_paper_revision(revision)
                || history.len() as i64 != revision
                || history
                    .last()
                    .is_none_or(|v| v.decision.revision != revision || !valid(&v.decision.scopes))
            {
                return Err(CORRUPT);
            }
            (revision, history)
        }
    };
    let last = history.last();
    let scopes = last
        .filter(|v| same_terms(&v.decision))
        .map(|v| v.decision.scopes.clone())
        .unwrap_or_default();
    Ok(Consent {
        decision: Decision {
            revision,
            terms_version: VERSION.to_owned(),
            terms_digest: auth::sha256(TERMS),
            scopes,
        },
        changed_at: last.map(|v| v.changed_at),
        history,
    })
}

/// Read the verified person's current decision and history. No caller can choose another account.
#[utoipa::path(get,path="/api/v1/account/research-consent",operation_id="readResearchConsent",security(("NyxIDProxy"=[]),("BrowserSession"=[])),
    params(("X-Chrono-Expected-Subject"=Option<String>,Header,description="Browser account check only. Omit on NyxID.")),
    responses((status=200,description="Current site and account only. A missing or outdated mandate has empty scopes.",body=Consent),
    (status=401,description="Sign in required"),(status=403,description="Invalid principal or origin"),(status=409,description="Account changed"),(status=503,description="Unavailable")))]
// verus-boundary 79c751096d839888545c6886b66b4972d8cb91bb762a35e4330e5aa73409dfb8 Resolve a verified person with paper_principal and reject foreign browser origins, then read only the scoped record.
pub(crate) async fn read(State(app): State<App>, headers: HeaderMap) -> Result<Json<Consent>> {
    let (issuer, subject, channel) =
        auth::paper_principal(&app, &headers, &Method::GET, false).await?;
    let origin_allowed = !headers.contains_key("origin")
        || app
            .browser
            .as_ref()
            .ok_or(CORRUPT)?
            .origin(&headers)
            .is_ok();
    let foreign_fetch = headers
        .get_all("sec-fetch-site")
        .iter()
        .any(|value| value != "same-origin" && value != "none");
    if !policy::consent_read(channel == "browser", origin_allowed, foreign_fetch) {
        return Err(ApiError(StatusCode::FORBIDDEN, "invalid_origin"));
    }
    let id = key(&app, &auth::account_key(&issuer, &subject))?;
    Ok(Json(load(&app, &id).await?))
}

/// Save or withdraw from a same-origin browser. Replay the same revision and payload
/// after a lost response. A different intervening decision requires a new read.
#[utoipa::path(put,path="/api/v1/account/research-consent",operation_id="setResearchConsent",security(("BrowserSession"=[])),
    params(("X-Chrono-Expected-Subject"=String,Header,description="Percent-encoded browser subject"),("Origin"=String,Header,description="Portal origin")),
    request_body=Decision,responses((status=200,description="Durable decision",body=Consent),
    (status=400,description="Invalid revision or combination of scopes"),(status=401,description="Browser sign-in required"),(status=403,description="Origin rejected"),
    (status=409,description="Account, terms or saved decision changed"),(status=422,description="Malformed request"),(status=503,description="Read before retrying")))]
// verus-boundary ef8d20b8931612ee4fd5a939b08b8cd960933afbeea25fee06a2cbe152c8a22c Authenticate the browser, serialize a journaled compare-and-append and reconcile duplicate writes using consent_replay.
pub(crate) async fn save(
    State(app): State<App>,
    headers: HeaderMap,
    Json(mut input): Json<Decision>,
) -> Result<Json<Consent>> {
    let (browser, session) = orcid::browser_session(&app, &headers)?;
    browser.origin(&headers)?;
    if !headers.contains_key("x-chrono-expected-subject") {
        return Err(ApiError(StatusCode::CONFLICT, "account_changed"));
    }
    let id = key(&app, &auth::account_key(&session.issuer, &session.subject))?;
    let expected = input.revision;
    let (next, initial) =
        policy::paper_preference_write(expected).ok_or_else(|| invalid("invalid_revision"))?;
    if !same_terms(&input) {
        return Err(CONFLICT);
    }
    if !valid(&input.scopes) {
        return Err(invalid("invalid_research_scopes"));
    }
    input.revision = next;
    let change = Change {
        decision: input.clone(),
        changed_at: bson::DateTime::now().timestamp_millis(),
    };
    let value = bson::serialize_to_document(&change).map_err(|_| CORRUPT)?;
    let c = app.store.durable_collection(COLLECTION);
    let written = if initial {
        c.update_one(
            doc! {"_id":&id},
            doc! {"$setOnInsert":{"revision":next,"history":[value]}},
        )
        .upsert(true)
        .await
    } else {
        c.update_one(
            doc! {"_id":&id,"revision":expected},
            doc! {"$set":{"revision":next},"$push":{"history":value}},
        )
        .await
    };
    if let Err(e) = written {
        if !store::duplicate_key(&e) {
            return Err(e.into());
        }
    }
    let current = load(&app, &id).await?;
    let saved = &current.history.last().ok_or(CONFLICT)?.decision;
    if !policy::consent_replay(
        saved.revision,
        next,
        same_terms(saved),
        saved.scopes == input.scopes,
    ) {
        return Err(CONFLICT);
    }
    Ok(Json(current))
}

// verus-boundary 260d0e4b11c1622d50384286fc27d23f6a7369245cf0ef8b0b118f70cf7ae705 Read the latest site decision including withdrawals. Zero means no decision has been recorded.
pub(crate) async fn current_revision(app: &App, account: &str) -> Result<i64> {
    let value = load(app, &key(app, account)?).await?.decision;
    Ok(value.revision)
}

// verus-boundary 4f1c2af6ac8e4e7276fa7adaf9f63be3c3e0657f6b4f624bb5aee5a7d1e3ae65 Check the current stored scope and revision with consent_authorizes for the joint deposit channel.
pub(crate) async fn archive_authorized(app: &App, account: &str, revision: i64) -> Result<bool> {
    let value = load(app, &key(app, account)?).await?.decision;
    Ok(policy::consent_authorizes(
        value.revision,
        revision,
        same_terms(&value),
        value.scopes.contains(&Scope::Zenodo),
    ))
}

/// Admit one outgoing request for this sealed edition. The caller rechecks
/// the review for each operation and records individual requests in its journal.
// verus-boundary 4e1306490587f1c46fdbe9b6efb754e425bd34da63a196da1c41d8542ce4d500 Check the edition digest with evidence_id and the mandate with archive_authorized before writing its conditional admission.
pub(crate) async fn archive_admit(
    app: &App,
    account: &str,
    revision: i64,
    edition: &str,
) -> Result<()> {
    if !proofs::evidence_id(proofs::EvidenceId::Digest, edition)
        || !archive_authorized(app, account, revision).await?
    {
        return Err(CONFLICT);
    }
    record_admission(app, &key(app, account)?, revision, Some(edition)).await
}

/// The conditional write orders admission against changes to the same mandate.
/// A grant restored after withdrawal always has a different revision.
// verus-boundary 6a54dd690ae20dfebdb8c80966855815312582ead088aaae07e8582487a1aa70 Save a private admission marker only if the checked MongoDB mandate revision still matches.
async fn record_admission(app: &App, id: &str, revision: i64, edition: Option<&str>) -> Result<()> {
    let update = match edition {
        Some(edition) => doc! {
            "$set": {"lastArchiveAdmission.edition":edition,"lastArchiveAdmission.revision":revision},
            "$currentDate": {"lastArchiveAdmission.at":true}
        },
        None => doc! {"$currentDate":{"lastAdmission":true}},
    };
    let result = app
        .store
        .durable_collection(COLLECTION)
        .update_one(doc! {"_id":id,"revision":revision}, update)
        .await?;
    if result.matched_count != 1 {
        return Err(CONFLICT);
    }
    Ok(())
}

// verus-boundary 45bc7733184578ccf9fcaea704cc92e2d1c52bc84e034415282a07045fb28bb6 Serialize standing admission against withdrawal on the same MongoDB record and attach the private licence basis to the pending write.
pub(crate) async fn inventory_basis(
    app: &App,
    account: &str,
    revision: Option<i64>,
    row: &mut Document,
) -> Result<()> {
    if let Some(revision) = revision {
        let id = key(app, account)?;
        let value = load(app, &id).await?.decision;
        if !policy::consent_authorizes(
            value.revision,
            revision,
            same_terms(&value),
            value.scopes.contains(&Scope::Inventory),
        ) {
            return Err(CONFLICT);
        }
        record_admission(app, &id, revision, None).await?;
        row.insert("researchConsentRevision", revision);
        row.insert("licenseBasis", "standing");
        row.insert("researchTermsDigest", value.terms_digest);
    } else {
        row.insert("licenseBasis", "single");
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/research_consent.rs"]
mod tests;
