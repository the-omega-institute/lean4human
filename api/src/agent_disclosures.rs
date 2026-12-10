//! Private, author-reported agent participation, independently of the contribution it describes.
use super::*;
use crate::catalog_policy::portal::{disclosure_input, disclosure_write, DisclosureWrite};
use axum::{extract::Path, http::Method};
use mongodb::bson::{doc, serialize_to_document, Document};
use serde::{Deserialize, Serialize};
use utoipa::{OpenApi, ToSchema};

const INVALID: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_agent_disclosure");
const STALE: ApiError = ApiError(StatusCode::CONFLICT, "agent_disclosure_changed");
const BAD_RECORD: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "invalid_disclosure_record");

#[derive(Debug, Deserialize, PartialEq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct AgentWork {
    #[schema(min_length = 1, max_length = 128)]
    tool: String,
    /// The reported model name or runtime alias. Use "unknown" when unavailable.
    #[schema(min_length = 1, max_length = 128)]
    model: String,
    /// What this agent actually contributed.
    #[schema(min_length = 1, max_length = 256)]
    role: String,
}

#[derive(Debug, Deserialize, PartialEq, Serialize, ToSchema)]
struct Declaration {
    /// An extensible area slug, for example paper-review, discussion or proof-pr.
    #[schema(pattern = "^[a-z][a-z0-9-]{0,63}$")]
    area: String,
    /// Minimal object identifier in this area, supplied by the author.
    #[schema(min_length = 1, max_length = 256)]
    reference: String,
    #[schema(min_items = 1, max_items = 32)]
    agents: Vec<AgentWork>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct DisclosureEdit {
    /// Use zero to create, then use the revision returned by this receipt.
    expected_revision: i64,
    #[serde(flatten)]
    declaration: Declaration,
}

#[derive(Serialize, Deserialize, ToSchema)]
struct DisclosureReceipt {
    id: String,
    revision: i64,
    #[serde(flatten)]
    declaration: Declaration,
}

// verus-boundary d85176b0e56ba35028b9cea24ca4fc362662c48fa79936b334530df580a1c70c Counts Unicode scalars and control characters for the verified text boundary.
fn single_line(value: &str, limit: usize) -> bool {
    crate::publication_policy::paper_workflow::text(
        value.chars().count(),
        limit,
        !value.trim().is_empty(),
        value.chars().any(char::is_control),
    )
}

// verus-boundary 8c21815a00defd04d8019881f3330d40b141fc157282fb63615ac8ee07b72648 Measures the submitted strings and rows and applies valid_identifier, text and disclosure_input.
fn validate(edit: &DisclosureEdit) -> Result<()> {
    let data = &edit.declaration;
    let rows_valid = data.agents.iter().all(|entry| {
        single_line(&entry.tool, 128)
            && single_line(&entry.model, 128)
            && single_line(&entry.role, 256)
    });
    disclosure_input(
        config_policy::valid_identifier(data.area.as_bytes(), true),
        single_line(&data.reference, 256),
        rows_valid,
        data.agents.len(),
        edit.expected_revision,
    )
    .then_some(())
    .ok_or(INVALID)
}

// verus-boundary 76eabdf0ac8334644f000fc1b6a5ce803b9237b2ce5383785dc02a6a3216ba6c Authenticates the HTTP channel, decodes the canonical UUIDv4 and constructs the owner-scoped MongoDB key.
async fn record_key(app: &App, headers: &HeaderMap, method: &Method, id: &str) -> Result<Document> {
    let (issuer, subject) = auth::disclosure_principal(app, headers, method).await?;
    let uuid = uuid::Uuid::try_parse(id).map_err(|_| INVALID)?;
    if uuid.get_version_num() != 4
        || uuid.get_variant() != uuid::Variant::RFC4122
        || uuid.to_string() != id
    {
        return Err(INVALID);
    }
    Ok(doc! {"owner": auth::sha256(&json!([issuer, subject]).to_string()), "receipt": id})
}

// verus-boundary d9eb347ff86d3d5f4dfec4c70c78843a57365bc31634ce6b9d9f4591e9d64738 Reads one owner-scoped MongoDB record and decodes its BSON receipt.
async fn load(app: &App, key: &Document) -> Result<Option<DisclosureReceipt>> {
    let row = app
        .store
        .durable_collection("agentDisclosures")
        .find_one(doc! {"_id": key})
        .await?;
    row.map(|document| mongodb::bson::deserialize_from_document(document).map_err(|_| BAD_RECORD))
        .transpose()
}

/// Read an author declaration in the caller's own account.
#[utoipa::path(get, path="/api/v1/account/agent-disclosures/{id}", operation_id="readAgentDisclosure",
    params(("id"=String, Path, description="Canonical lowercase UUIDv4 identifying the author's receipt")),
    security(("BrowserSession"=[]),("NyxIDProxy"=[]),("NyxIDServiceAccount"=[])),
    responses((status=200, body=DisclosureReceipt,description="Private self-report"),(status=404,description="No receipt with this ID in this account")))]
// verus-boundary 29e93b3395ed5abe4b94360643c81fae2bad73c5157cfe2f4dbae2201dd0d57c Loads the account receipt and attaches no-store to its HTTP response.
async fn read(State(app): State<App>, headers: HeaderMap, Path(id): Path<String>) -> Response {
    let reply: Result<_> = async {
        let key = record_key(&app, &headers, &Method::GET, &id).await?;
        Ok(Json(load(&app, &key).await?.ok_or(MISSING)?))
    }
    .await;
    ([(axum::http::header::CACHE_CONTROL, "no-store")], reply).into_response()
}

// verus-boundary 962a1f7186ebef43d10bc2cb17a42324d8cf70ebd1d2bcb1ee55c55da252278a Applies disclosure_write to the saved revision and current content, executes the conditional MongoDB write and reconciles its receipt.
async fn store(
    app: &App,
    key: Document,
    id: String,
    edit: DisclosureEdit,
) -> Result<DisclosureReceipt> {
    validate(&edit)?;
    let prior = load(app, &key).await?;
    let stored_revision = prior.as_ref().map_or(0, |receipt| receipt.revision);
    let same = prior
        .as_ref()
        .is_some_and(|receipt| receipt.declaration == edit.declaration);
    match disclosure_write(edit.expected_revision, stored_revision, same) {
        DisclosureWrite::Replay => return prior.ok_or(BAD_RECORD),
        DisclosureWrite::Conflict => return Err(STALE),
        DisclosureWrite::Advance => {}
    }

    let receipt = DisclosureReceipt {
        id,
        revision: stored_revision.checked_add(1).ok_or(BAD_RECORD)?,
        declaration: edit.declaration,
    };
    let mut document = serialize_to_document(&receipt).map_err(|_| BAD_RECORD)?;
    document.insert("_id", &key);
    let coll = app.store.durable_collection("agentDisclosures");
    let applied = if prior.is_some() {
        coll.replace_one(doc! {"_id": &key, "revision": stored_revision}, document)
            .await?
            .matched_count
            == 1
    } else {
        match coll.insert_one(document).await {
            Ok(_) => true,
            Err(error) if store::duplicate_key(&error) => false,
            Err(error) => return Err(error.into()),
        }
    };
    if applied {
        return Ok(receipt);
    }
    // An identical concurrent writer may have won the same revision.
    let winner = load(app, &key).await?.ok_or(STALE)?;
    match disclosure_write(
        edit.expected_revision,
        winner.revision,
        winner.declaration == receipt.declaration,
    ) {
        DisclosureWrite::Replay => Ok(winner),
        _ => Err(STALE),
    }
}

/// Privately record or correct the tools, models and roles used for any Agent contribution.
/// Retain the same receipt ID across retries. This is an author declaration about the reference.
#[utoipa::path(put, path="/api/v1/account/agent-disclosures/{id}", operation_id="saveAgentDisclosure",
    params(("id"=String, Path, description="Generate one lowercase UUIDv4 per contribution and retain it for retries and corrections")),
    request_body=DisclosureEdit, security(("BrowserSession"=[]),("NyxIDProxy"=[]),("NyxIDServiceAccount"=[])),
    responses((status=200, body=DisclosureReceipt,description="Saved private self-report or identical replay"),
        (status=400,description="Invalid declaration"),(status=409,description="Different declaration already saved for this revision")))]
// verus-boundary 0522c130ea64ebd33eaf894fe5d8f1d2083b87d6992c782ad764f2baf358a5c3 Authenticates the private writer, persists the declaration and marks the HTTP response no-store.
async fn save(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(edit): Json<DisclosureEdit>,
) -> Response {
    let reply: Result<_> = async {
        let key = record_key(&app, &headers, &Method::PUT, &id).await?;
        Ok(Json(store(&app, key, id, edit).await?))
    }
    .await;
    ([(axum::http::header::CACHE_CONTROL, "no-store")], reply).into_response()
}

// verus-boundary d7ebdd0e494dadf80f545157f13310dd73f80cbdac72d0dc4481bef795034e58 Registers the disclosure read and write handlers with the Axum router.
pub(super) fn routes() -> Router<App> {
    Router::new().route(
        "/api/v1/account/agent-disclosures/{id}",
        get(read).put(save),
    )
}

#[derive(OpenApi)]
#[openapi(
    paths(read, save),
    components(schemas(AgentWork, Declaration, DisclosureEdit, DisclosureReceipt))
)]
pub(super) struct DisclosureCatalog;
