//! Administrator download of public catalog records and their bound proof receipts.
use super::*;
use axum::{
    body::Body,
    extract::Query,
    http::{header, Method},
};
use bson::{doc, Bson};
use futures_util::{stream, StreamExt};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Selection {
    problem_id: Option<String>,
}

/// Download the public catalog as canonical MongoDB Extended JSON.
#[utoipa::path(get, path="/api/v1/admin/backups/catalog", operation_id="exportPublicCatalogBackup",
    params(("problemId" = Option<String>, Query, description="Export a single published problem by its permanent ID.")),
    security(("BrowserSession"=[]), ("NyxIDProxy"=[], "NyxIDDelegation"=[])),
    responses((status=200, description="Versioned canonical Extended JSON attachment of published problems and their verified receipts. Proxy calls require a live personal administrator with a signed account:read delegation."),
        (status=400, description="Invalid permanent ID"), (status=401, description="Authentication required"),
        (status=403, description="Requires a current deployment organization administrator"),
        (status=503, description="Organization or database unavailable")))]
// verus-boundary 6ba103b1f5a45fc920cf1affc3494c33b521c974d47f9a86cd704f7a3b330499 Streams MongoDB Extended JSON using the existing administrator checks, ready-topic filter and verified receipt bindings.
pub(crate) async fn download(
    State(app): State<App>,
    headers: HeaderMap,
    Query(selection): Query<Selection>,
) -> Result<Response> {
    let org = app.organization_id.as_deref().ok_or(MISSING)?;
    if auth::proxy_request(&headers) {
        auth::grant_administrator(&app, &headers, org).await?;
    } else {
        permissions::administrator(&app, &headers, &Method::GET).await?;
    }

    let mut filter = problems::ready();
    if let Some(id) = selection.problem_id {
        filter.extend(
            problems::problem_identifier_filter(&id)
                .ok_or(ApiError(StatusCode::BAD_REQUEST, "invalid_problem_id"))?,
        );
    }
    let mut binding = proofs::catalog_binding();
    binding.insert("problem", "$problemId");
    let receipt_filter = proofs::registered_proofs(
        proofs::verified_proofs(doc! {
            "$expr": {"$and": proofs::receipt_equalities("$$")}
        }),
        "$$problem",
    );

    // Include catalog inputs explicitly. Worker state and webhooks are local to their deployment.
    let public_fields: bson::Document = [
        "_id",
        "problemId",
        "problemIdPrefix",
        "stage",
        "revision",
        "publishedRevision",
        "publishedAt",
        "title",
        "statementSlug",
        "statement",
        "assumptions",
        "source",
        "references",
        "leanStatement",
        "leanInputKind",
        "targetRegistration",
        "translations",
        "subjects",
        "tags",
        "tagKeyAliases",
        "frozen",
        "sourceReview.reviewer",
        "sourceReview.submissionDigest",
        "sourceReview.sourceRevision",
        "sourceReview.targetDigest",
        "sourceReview.proposal",
        "sourceReview.audit",
        "proofDecision",
        "acceptedSolution.proofId",
        "acceptedSolution.mergeSha",
        "repository.id",
        "repository.installationId",
        "repository.url",
        "repository.defaultBranch",
        "repository.initialCommitSha",
        "repository.publicationUrl",
        "target.id",
        "target.digest",
        "target.baselineSha",
        "target.sourcePath",
        "target.proofPath",
        "target.contributionUrl",
    ]
    .into_iter()
    .map(|field| (field.to_owned(), Bson::Int32(1)))
    .collect();
    let rows = app.store.durable_collection(store::PROBLEMS).aggregate([
        doc! {"$match": filter},
        doc! {"$sort":{"_id":1}},
        doc! {"$project": public_fields},
        doc! {"$lookup":{
            "from":store::PROOF_RECORDS, "as":"proofRecords", "let":binding,
            "localField":"repository.id", "foreignField":"repositoryId",
            "pipeline":[{"$match":receipt_filter},{"$sort":{"_id":1}},{"$project":proofs::receipt_projection()}]
        }},
    ]).batch_size(16).await?;

    let prefix = format!(
        "{{\"format\":\"lean4human-public-catalog/v1\",\"organizationId\":{},\"records\":[",
        json!(org)
    );
    let mut separator = "";
    let records = rows.map(move |row| {
        let mut record = row.map_err(std::io::Error::other)?;
        let proofs = record
            .remove("proofRecords")
            .ok_or_else(|| std::io::Error::other("missing backup receipts"))?;
        let json =
            Bson::Document(doc! {"problem":record, "proofRecords":proofs}).into_canonical_extjson();
        let chunk = format!("{separator}{json}");
        separator = ",";
        Ok::<_, std::io::Error>(chunk)
    });
    let body = stream::iter([Ok(prefix)])
        .chain(records)
        .chain(stream::iter([Ok("]}".to_owned())]));
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"lean4human-public-catalog.json\"",
            ),
        ],
        Body::from_stream(body),
    )
        .into_response())
}
