use super::*;
use crate::catalog_policy::{self, HonorCategory};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query},
};
use futures_util::TryStreamExt;
use mongodb::bson::oid::ObjectId;
use mongodb::bson::{doc, serialize_to_document, Binary, Bson, DateTime, Document};
use mongodb::{
    options::{Collation, Hint, ReturnDocument},
    Collection,
};
use ring::hmac;
use serde::de::{value::MapAccessDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};

mod acceptance;
mod policy;
pub(crate) use acceptance::recover_accepted_solutions;
pub(crate) use policy::Checker;
mod receipt;

const MAX_WORKFLOW_BODY: usize = 25 * 1024 * 1024;
const MAX_WORKFLOW_DEPTH: usize = 64;
const INBOX_RETENTION_MS: i64 = 90 * 24 * 60 * 60 * 1_000;
const RECEIPT_BATCH_SIZE: usize = 8;
const RECEIPT_LEASE_MS: i64 = 120_000;
const RECEIPT_TIMEOUT: Duration = Duration::from_secs(75);
const RECEIPT_STORAGE_TIMEOUT: Duration = Duration::from_secs(8);
const RECEIPT_MAX_RETRIES: i32 = 5;
const RECEIPT_MAX_CLAIMS: i32 = 1 + RECEIPT_MAX_RETRIES;
const VERIFICATION_TIMED_OUT: &str = "verification_timed_out";
const RECEIPT_STORAGE_TIMED_OUT: ApiError =
    ApiError(StatusCode::SERVICE_UNAVAILABLE, "receipt_storage_timed_out");
const AUTHOR_RETRY_MS: i64 = 15 * 60 * 1_000;
const PAGE_SIZE: usize = 50;
const PROOF_SHA_PATTERN: &str = r"^[0-9a-f]{40}([0-9a-f]{24})?\z";
const SHA256_PATTERN: &str = r"^[0-9a-f]{64}\z";
pub(crate) const GITHUB_ID_PATTERN: &str = r"^[1-9][0-9]{0,19}\z";
const WEBHOOK_UNAVAILABLE: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "github_webhook_unavailable",
);
const BAD_SIGNATURE: ApiError = ApiError(StatusCode::UNAUTHORIZED, "invalid_github_signature");
const BAD_REGISTRY: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "invalid_proof_registration",
);
const MERGE_UNKNOWN: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "proof_merge_outcome_unknown",
);
const MERGE_LOCKED: ApiError = ApiError(StatusCode::CONFLICT, "proof_merge_in_progress");

#[derive(Deserialize)]
struct GithubId {
    id: u64,
}

#[derive(Deserialize)]
struct WorkflowEvent {
    action: String,
    #[serde(default, deserialize_with = "present_object")]
    installation: Option<Object<GithubId>>,
    repository: Object<GithubId>,
    workflow_run: Object<WorkflowRun>,
}

#[derive(Deserialize)]
struct WorkflowRun {
    id: u64,
    run_attempt: i64,
    workflow_id: u64,
    repository: Object<GithubId>,
    status: String,
    conclusion: Option<String>,
    path: Option<String>,
    event: Option<String>,
    head_branch: Option<String>,
    head_sha: Option<String>,
    head_repository: Option<Object<GithubId>>,
}

// Serde's derived struct visitor also accepts positional sequences. The webhook
// contract permits named JSON objects for each field that represents an object.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> std::result::Result<Self, D::Error> {
        struct ObjectVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<M: MapAccess<'de>>(
                self,
                map: M,
            ) -> std::result::Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }

        input.deserialize_map(ObjectVisitor(std::marker::PhantomData))
    }
}

fn present_object<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> std::result::Result<Option<Object<T>>, D::Error> {
    Object::deserialize(input).map(Some)
}

fn parse_event<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T> {
    if body.len() > MAX_WORKFLOW_BODY {
        return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large"));
    }
    let malformed = invalid("invalid_github_workflow_event");
    let body = std::str::from_utf8(body).map_err(|_| malformed)?;
    // GitHub adds fields independently of this consumer. Bound their nesting
    // as well, then let serde validate JSON syntax and the fields we consume.
    let mut depth = 0_usize;
    let mut quoted = false;
    let mut escaped = false;
    for byte in body.bytes() {
        if quoted {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => quoted = false,
                _ => {}
            }
        } else {
            match byte {
                b'"' => quoted = true,
                b'{' | b'[' => {
                    depth += 1;
                    if depth > MAX_WORKFLOW_DEPTH {
                        return Err(malformed);
                    }
                }
                b'}' | b']' => depth = depth.checked_sub(1).ok_or(malformed)?,
                _ => {}
            }
        }
    }
    let mut input = serde_json::Deserializer::from_str(body);
    let Object(event) = Object::deserialize(&mut input).map_err(|_| malformed)?;
    input.end().map_err(|_| malformed)?;
    Ok(event)
}

struct Registration {
    problem_id: String,
    installation_id: String,
    repository_id: String,
    target_id: String,
    target_digest: String,
    baseline_sha: String,
}

impl Registration {
    fn read(problem: &Document) -> Result<Self> {
        let repository = problem
            .get_document("repository")
            .map_err(|_| BAD_REGISTRY)?;
        let target = problem.get_document("target").map_err(|_| BAD_REGISTRY)?;
        let baseline_sha = registered_str(target, "baselineSha")?;
        if !sha(baseline_sha) {
            return Err(BAD_REGISTRY);
        }
        let problem_id = registered_str(problem, "problemId")?;
        if !crate::problem_ids::valid(problem_id) {
            return Err(BAD_REGISTRY);
        }

        Ok(Self {
            problem_id: problem_id.to_owned(),
            installation_id: stored_id(repository, "installationId")?,
            repository_id: stored_id(repository, "id")?,
            target_id: registered_str(target, "id")?.to_owned(),
            target_digest: registered_str(target, "digest")?.to_owned(),
            baseline_sha: baseline_sha.to_owned(),
        })
    }

    fn proof_filter(&self) -> Document {
        proof_binding(
            &self.installation_id,
            &self.repository_id,
            &self.target_id,
            &self.target_digest,
            &self.baseline_sha,
        )
    }
}

pub(crate) fn proof_binding(
    installation_id: &str,
    repository_id: &str,
    target_id: &str,
    target_digest: &str,
    baseline_sha: &str,
) -> Document {
    doc! {
        "installationId": installation_id,
        "repositoryId": repository_id,
        "targetId": target_id,
        "targetDigest": target_digest,
        "baselineSha": baseline_sha
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ProofVerdict {
    Proved,
    Disproved,
}

impl ProofVerdict {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "proved" => Some(Self::Proved),
            "disproved" => Some(Self::Disproved),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Proved => "proved",
            Self::Disproved => "disproved",
        }
    }

    pub(crate) fn filter(self, mut filter: Document) -> Document {
        filter.insert("verdict", self.as_str());
        verified_proofs(filter)
    }
}

pub(crate) fn verified_proofs(mut filter: Document) -> Document {
    let ids = doc! {"bsonType": "string", "pattern": GITHUB_ID_PATTERN};
    let sha256 = doc! {"bsonType": "string", "pattern": SHA256_PATTERN};
    // The verifier has always written exact attempt identity and these receipt
    // digests. A verdict or run URL alone is insufficient evidence.
    filter.insert("$jsonSchema", doc! {
        "required": ["_id", "verdict", "proofSha", "installationId", "repositoryId", "targetId",
                     "targetDigest", "baselineSha", "runId", "runAttempt", "pullRequestNumber",
                     "receiptEvidence"],
        "anyOf": [
            {
                "not": {"required": ["trureturingRevision"]}
            },
            {
                "required": ["trureturingRevision"],
                "properties": {"receiptEvidence": {"properties": {"checkerRevision": {"enum":
                    provisioning::PAPER_POLICIES.iter().filter(|policy| policy.resolve_upstream)
                        .map(|policy| policy.checker).collect::<Vec<_>>()
                }}}}
            },
        ],
        "properties": {
            "trureturingRevision": {"bsonType": "string", "pattern": r"^[0-9a-f]{40}\z"},
            "_id": {"bsonType": "objectId"},
            "verdict": {"enum": ["proved", "disproved"]},
            "proofSha": {"bsonType": "string", "pattern": PROOF_SHA_PATTERN},
            "installationId": &ids,
            "repositoryId": &ids,
            "targetId": {"bsonType": "string", "minLength": 1},
            "targetDigest": &sha256,
            "baselineSha": {"bsonType": "string", "pattern": PROOF_SHA_PATTERN},
            "runId": &ids,
            "runAttempt": {"bsonType": ["int", "long"], "minimum": 1_i64},
            "runUrl": {"bsonType": ["string", "null"]},
            "pullRequestNumber": &ids,
            "receiptEvidence": {
                "bsonType": "object",
                "required": ["workflowRevision", "checkerRevision", "checkSuiteNodeId",
                             "artifactId", "artifactDigest", "inputDigest", "kernelLogSha256"],
                "anyOf": [
                    {"not": {"required": ["workflowKind"]},
                     "properties": {
                        "workflowRevision": {"enum": receipt::ACCEPTED_REVISIONS},
                        "checkerRevision": {"enum": [receipt::CHECKER]},
                     }},
                    {"required": ["workflowKind"],
                     "properties": {
                        "workflowKind": {"enum": [receipt::TOPIC_SOURCE]},
                        "workflowRevision": {"bsonType": "string", "pattern": PROOF_SHA_PATTERN},
                        "checkerRevision": {"enum": provisioning::PAPER_POLICIES.map(|policy| policy.checker)},
                     }},
                ],
                "properties": {
                    "checkSuiteNodeId": {"bsonType": "string", "minLength": 1},
                    "artifactId": &ids,
                    "artifactDigest": {"bsonType": "string", "pattern": r"^sha256:[0-9a-f]{64}\z"},
                    "inputDigest": &sha256,
                    "kernelLogSha256": &sha256
                }
            }
        }
    });
    filter
}

pub(crate) fn registered_proofs(mut binding: Document, problem_id: &str) -> Document {
    binding.insert(
        "$or",
        [
            doc! {"problemId": {"$exists": false}},
            doc! {"$expr": {"$eq": ["$problemId", problem_id]}},
        ],
    );
    binding
}

fn catalog_binding() -> Document {
    proof_binding(
        "$repository.installationId",
        "$repository.id",
        "$target.id",
        "$target.digest",
        "$target.baselineSha",
    )
}

fn receipt_equalities(binding_prefix: &str) -> Vec<Document> {
    catalog_binding()
        .keys()
        .map(|field| doc! {"$eq": [format!("${field}"), format!("{binding_prefix}{field}")]})
        .collect()
}

// Both the public conclusion and an annotated solution must belong to this
// exact published target and satisfy the same receipt verification criteria.
fn receipt_lookup(
    as_field: &str,
    variables: Document,
    selection: Document,
    projection: Document,
) -> Document {
    let equality = receipt_equalities("$$");
    let mut bindings = catalog_binding();
    bindings.insert("problem", "$problemId");
    bindings.extend(variables);
    doc! {
        "$lookup": {
            "from": store::PROOF_RECORDS,
            "localField": "repository.id",
            "foreignField": "repositoryId",
            "let": bindings,
            "pipeline": [
                {"$match": verified_proofs(doc! {"$expr": {"$and": equality}})},
                {"$match": registered_proofs(doc! {"$expr": selection}, "$$problem")},
                {"$sort": {"_id": 1}},
                {"$limit": 1},
                {"$project": projection}
            ],
            "as": as_field
        }
    }
}

fn selected_decision(decision: &str) -> Document {
    doc! {"$cond": [
        {"$eq": [{"$type": decision}, "missing"]},
        {"$eq": [{"$type": "$problemId"}, "missing"]},
        {"$eq": ["$_id", decision]}
    ]}
}

pub(crate) fn with_proof_decision() -> Document {
    receipt_lookup(
        "proofConclusion",
        doc! {"decision": "$proofDecision"},
        selected_decision("$$decision"),
        doc! {"_id": 0, "verdict": 1},
    )
}

pub(crate) fn accepted_solution(proof: &str, merge: &str, repository_url: &str) -> Document {
    doc! { "$and": [
        {"$eq": ["$_id", proof]},
        problems::valid_repository_url(repository_url),
        {"$eq": [{"$type": "$author.login"}, "string"]},
        {"$ne": ["$author.login", ""]},
        {"$regexMatch": {
            "input": {"$cond": [{"$eq": [{"$type": "$author.githubId"}, "string"]}, "$author.githubId", ""]},
            "regex": GITHUB_ID_PATTERN
        }},
        {"$lte": [
            {"$convert": {"input": "$author.githubId", "to": "decimal", "onError": null, "onNull": null}},
            {"$toDecimal": u64::MAX.to_string()}
        ]},
        {"$regexMatch": {
            "input": {"$cond": [{"$eq": [{"$type": merge}, "string"]}, merge, ""]},
            "regex": r"^[0-9a-f]{40}\z"
        }}
    ]}
}

pub(crate) fn with_accepted_solution() -> Document {
    receipt_lookup(
        "acceptedSolutionReceipt",
        doc! { "proof": "$acceptedSolution.proofId", "merge": "$acceptedSolution.mergeSha", "url": "$repository.url" },
        accepted_solution("$$proof", "$$merge", "$$url"),
        doc! {"_id": 1, "author": 1, "verdict": 1, "pullRequestNumber": 1, "pullRequestCreatedAt": 1,
        "runId": 1, "runAttempt": 1, "runUrl": 1, "proofSha": 1, "trureturingRevision": 1},
    )
}

// A full board joins by an indexed equality, then validates the unwound
// receipts together. The target, problem ID and evidence checks are the same
// ones used by a single-problem lookup.
fn batch_receipts(
    local_field: &str,
    foreign_field: &str,
    mut catalog_fields: Document,
    selection: Document,
) -> [Document; 4] {
    catalog_fields.insert("binding", catalog_binding());
    catalog_fields.insert("problemId", "$problemId");
    let mut matches = receipt_equalities("$catalog.binding.");
    matches.push(selection);
    let filter = registered_proofs(doc! {"$expr": {"$and": matches}}, "$catalog.problemId");
    [
        doc! {"$lookup": {"from": store::PROOF_RECORDS, "localField": local_field,
        "foreignField": foreign_field, "as": "receipt"}},
        doc! {"$unwind": "$receipt"},
        doc! {"$replaceWith": {"$mergeObjects": ["$receipt", {"catalog": catalog_fields}]}},
        doc! {"$match": verified_proofs(filter)},
    ]
}

// Produce a marker for each proven or disproven catalog row. Any valid
// legacy decision is sufficient to exclude that row from the open board.
pub(crate) fn settled_catalog_rows() -> Vec<Document> {
    let mut stages = vec![doc! {"$match": problems::ready()}];
    stages.extend(batch_receipts(
        "repository.id",
        "repositoryId",
        doc! {"id": "$_id", "decision": "$proofDecision"},
        selected_decision("$catalog.decision"),
    ));
    stages.push(doc! {"$project": {"_id": "$catalog.id", "settled": {"$literal": true}}});
    stages
}

pub(crate) fn author_receipts(github_id: &str) -> Document {
    verified_proofs(doc! {
        "author.githubId": github_id,
        "$expr": {"$eq": ["$author.githubId", github_id]},
    })
}

// The receipt-first inverse of the catalog join. An explicit receipt problem ID
// and all five frozen binding fields must agree even when a repository is reused.
pub(crate) fn author_problem_lookup(mut projection: Document) -> Document {
    let mut filter = problems::ready();
    let binding = catalog_binding();
    let mut variables = doc! {"citationProblem": "$problemId"};
    let mut matches = Vec::new();
    for (field, path) in binding.iter() {
        variables.insert(field, format!("${field}"));
        matches.push(doc! {"$eq": [path, format!("$${field}")]});
    }
    matches.push(doc! {"$or": [
        {"$eq": [{"$type": "$$citationProblem"}, "missing"]},
        {"$eq": ["$problemId", "$$citationProblem"]}
    ]});
    filter.insert("$expr", doc! {"$and": matches});
    filter.extend(
        doc! {"title": {"$type": "string", "$ne": ""}, "repository.url": {"$type": "string"}},
    );
    let pipeline = [
        doc! {"$match": filter},
        doc! {"$sort": {"problemId": -1}},
        doc! {"$limit": 1},
    ];
    projection.insert("_id", 0);
    projection.insert("problemId", 1);
    doc! {"$lookup": {
        "from": store::PROBLEMS, "localField": "repositoryId", "foreignField": "repository.id",
        "let": variables, "pipeline": pipeline.into_iter().chain([doc! {"$project": projection}]).collect::<Vec<_>>(),
        "as": "problem"
    }}
}

#[derive(Clone, Default, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProofHonorsTotals {
    pub(crate) accepted_solutions: u64,
    pub(crate) formalizations: u64,
    pub(crate) open_resolutions: u64,
    pub(crate) uncategorized: u64,
    pub(crate) proved: u64,
    pub(crate) disproved: u64,
}

impl ProofHonorsTotals {
    pub(crate) fn consistent(&self) -> bool {
        catalog_policy::proof_honors_totals_consistent(
            self.accepted_solutions,
            self.formalizations,
            self.open_resolutions,
            self.uncategorized,
            self.proved,
            self.disproved,
        )
    }

    pub(crate) fn add(&mut self, category: HonorCategory, verdict: ProofVerdict) {
        self.accepted_solutions += 1;
        match category {
            HonorCategory::Formalization => self.formalizations += 1,
            HonorCategory::OpenResolution => self.open_resolutions += 1,
            HonorCategory::Uncategorized => self.uncategorized += 1,
        }
        match verdict {
            ProofVerdict::Proved => self.proved += 1,
            ProofVerdict::Disproved => self.disproved += 1,
        }
    }
}

impl HonorCategory {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Formalization => "formalization",
            Self::OpenResolution => "open-resolution",
            Self::Uncategorized => "uncategorized",
        }
    }
}

// Use the verified truth table to build the equivalent MongoDB expression.
pub(crate) fn honor_category(tags: &str) -> Document {
    let form_keys = doc! {"$map": {
        "input": {"$filter": {
            "input": {"$cond": [{"$isArray": tags}, tags, []]},
            "as": "tag", "cond": {"$eq": ["$$tag.category", "form"]}
        }},
        "as": "tag", "in": "$$tag.key"
    }};
    let category = |proved, open| catalog_policy::honor_category(proved, open).as_str();
    doc! {"$let": {
        "vars": {"forms": form_keys},
        "in": {"$cond": [
            {"$in": [crate::tags::PROVED_IN_SOURCE, "$$forms"]},
            {"$cond": [{"$or": [{"$in": ["open-question", "$$forms"]}, {"$in": ["conjecture", "$$forms"]}]},
                category(true, true), category(true, false)]},
            {"$cond": [{"$or": [{"$in": ["open-question", "$$forms"]}, {"$in": ["conjecture", "$$forms"]}]},
                category(false, true), category(false, false)]}
        ]}
    }}
}

pub(crate) fn with_contribution_receipt() -> Document {
    // Publishing permits one annotated contribution. Select its reference as a
    // unit so its kind and SHA always describe the same source.
    let reference = doc! {"$arrayElemAt":[{"$filter":{
        "input":{"$ifNull":["$references",[]]}, "as":"ref",
        "cond":{"$and":[
            {"$eq":[{"$type":"$$ref.role"},"string"]},
            {"$eq":[{"$type":"$$ref.contribution"},"object"]}
        ]}
    }},0]};
    receipt_lookup(
        "contributionReceipt",
        doc! {
            "reference": reference,
            "verdict": decision_verdict(),
        },
        doc! {"$and": [
            {"$eq": ["$proofSha", "$$reference.contribution.proofSha"]},
            {"$eq": ["$verdict", "$$verdict"]},
            {"$or":[
                {"$in":["$$reference.contribution.kind",["open-resolution","special-case"]]},
                {"$and":[
                    {"$eq":["$verdict","proved"]},
                    {"$in":["$$reference.contribution.kind",["formalized-proof","independent-proof"]]}
                ]}
            ]}
        ]},
        doc! {"_id":0, "proofSha":1, "kind":"$$reference.contribution.kind"},
    )
}

pub(crate) fn decision_verdict() -> Document {
    doc! {"$arrayElemAt": ["$proofConclusion.verdict", 0]}
}

fn registered_str<'a>(doc: &'a Document, field: &str) -> Result<&'a str> {
    doc.get_str(field)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or(BAD_REGISTRY)
}

pub(crate) fn decimal(value: &str) -> bool {
    !value.starts_with('0')
        && value.parse::<u64>().is_ok()
        && value.bytes().all(|b| b.is_ascii_digit())
}

fn stored_id(doc: &Document, field: &str) -> Result<String> {
    let id = registered_str(doc, field)?;
    if decimal(id) {
        Ok(id.to_owned())
    } else {
        Err(BAD_REGISTRY)
    }
}

pub(crate) fn sha(value: &str) -> bool {
    matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn verify_signature(key: &hmac::Key, headers: &HeaderMap, body: &[u8]) -> Result<()> {
    let mut signatures = headers.get_all("x-hub-signature-256").iter();
    let value = signatures
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("sha256="))
        .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(BAD_SIGNATURE)?;
    if signatures.next().is_some() {
        return Err(BAD_SIGNATURE);
    }

    let mut signature = [0u8; 32];
    for (i, byte) in signature.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).map_err(|_| BAD_SIGNATURE)?;
    }
    hmac::verify(key, body, &signature).map_err(|_| BAD_SIGNATURE)
}

async fn webhook(State(app): State<App>, headers: HeaderMap, body: Bytes) -> Result<StatusCode> {
    if body.len() > MAX_WORKFLOW_BODY {
        return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large"));
    }
    let app_signature = app
        .github_webhook_key
        .as_ref()
        .is_some_and(|key| verify_signature(key, &headers, &body).is_ok());
    let repository_signature = app
        .github_repository_webhook_key
        .as_ref()
        .is_some_and(|key| verify_signature(key, &headers, &body).is_ok());
    if !app_signature && !repository_signature {
        if app.github_webhook_key.is_none() && app.github_repository_webhook_key.is_none() {
            return Err(WEBHOOK_UNAVAILABLE);
        }
        return Err(BAD_SIGNATURE);
    }

    if headers.get("x-github-event").and_then(|v| v.to_str().ok()) == Some("pull_request") {
        return enforce_pull_event(&app, &body, repository_signature).await;
    }
    if headers.get("x-github-event").and_then(|v| v.to_str().ok()) != Some("workflow_run") {
        return Ok(StatusCode::NO_CONTENT);
    }

    let event: WorkflowEvent = parse_event(&body)?;
    let Object(run) = event.workflow_run;
    let repository_id = event.repository.0.id;
    let capture_source = event.action == "in_progress"
        && run.status == "in_progress"
        && receipt::can_capture_source(run.path.as_deref(), run.event.as_deref());
    let completed = event.action == "completed"
        && run.status == "completed"
        && run.conclusion.as_deref() == Some("success");
    if !capture_source && !completed {
        return Ok(StatusCode::NO_CONTENT);
    }
    if run.id == 0
        || run.run_attempt <= 0
        || run.workflow_id == 0
        || repository_id == 0
        || run.repository.0.id != repository_id
        || event
            .installation
            .as_ref()
            .is_some_and(|installation| installation.0.id == 0)
    {
        return Err(invalid("invalid_github_workflow_identity"));
    }

    if event.installation.is_none() && !repository_signature {
        return Ok(StatusCode::NO_CONTENT);
    }

    let review_branch = run.head_branch.as_deref().filter(|branch| {
        completed
            && matches!(
                run.event.as_deref(),
                Some("pull_request" | "pull_request_target")
            )
            && branch.starts_with("feat/source-review-")
    });
    if review_branch.is_some() || run.path.as_deref() == Some(provisioning::PUBLISH_WORKFLOW) {
        let Some(head) = run.head_sha.as_deref().filter(|head| sha(head)) else {
            return Ok(StatusCode::NO_CONTENT);
        };
        let trigger = run.event.as_deref().unwrap_or("");
        if !repository_signature
            || run.head_repository.as_ref().map(|repo| repo.0.id) != Some(repository_id)
            || (review_branch.is_none()
                && (run.head_branch.as_deref() != Some("main")
                    || !matches!(trigger, "workflow_run" | "workflow_dispatch")))
        {
            return Ok(StatusCode::NO_CONTENT);
        }
        let intake = app.problem_provisioner.publisher_completed(
            repository_id,
            event.installation.map(|installation| installation.0.id),
            provisioning::PublisherRun {
                id: run.id,
                attempt: run.run_attempt,
                workflow: run.workflow_id,
                head,
                event: trigger,
            },
            review_branch,
        );
        // The deadline applies to durable intake; provider validation runs independently.
        let accepted = tokio::time::timeout(Duration::from_secs(8), intake)
            .await
            .map_err(|_| WEBHOOK_UNAVAILABLE)?
            .map_err(|_| WEBHOOK_UNAVAILABLE)?;
        return Ok(if accepted {
            StatusCode::ACCEPTED
        } else {
            StatusCode::NO_CONTENT
        });
    }

    let Some(problem) = ready_repository(&app, repository_id).await? else {
        return Ok(StatusCode::NO_CONTENT);
    };
    let registration = Registration::read(&problem)?;
    if let Some(Object(installation)) = event.installation.as_ref() {
        if registration.installation_id != installation.id.to_string() {
            return Ok(StatusCode::NO_CONTENT);
        }
    }
    let url = registered_repository_url(&problem)?;
    let attempt = receipt::Attempt {
        registration: &registration,
        slug: url.path().trim_start_matches('/'),
        repository: repository_id,
        run: run.id,
        attempt: run.run_attempt,
    };
    if capture_source {
        return tokio::time::timeout(
            Duration::from_secs(6),
            attempt.capture_source(&app, run.workflow_id),
        )
        .await
        .unwrap_or(Err(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "workflow_source_capture_timed_out",
        )));
    }
    // The signed payload can rule out unrelated workflows. The verifier
    // still checks the exact run and its source using the installation API.
    let queue = receipt::can_be_proof_workflow(run.path.as_deref(), run.event.as_deref());
    store_attempt(&app, &attempt, run.workflow_id, queue).await?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
struct PullEvent {
    action: String,
    repository: Object<GithubId>,
    #[serde(default, deserialize_with = "present_object")]
    installation: Option<Object<GithubId>>,
    number: u64,
    pull_request: Object<PullEventDetails>,
}

#[derive(Deserialize)]
struct PullEventDetails {
    merged: bool,
}

async fn enforce_pull_event(
    app: &App,
    body: &[u8],
    repository_signature: bool,
) -> Result<StatusCode> {
    let event: PullEvent = parse_event(body)?;
    let sweep = event.action == "closed" && event.pull_request.0.merged;
    if !sweep && !matches!(event.action.as_str(), "opened" | "reopened" | "edited") {
        return Ok(StatusCode::NO_CONTENT);
    }
    let repository = event.repository.0.id;
    if repository == 0
        || event.number == 0
        || (event.installation.is_none() && !repository_signature)
    {
        return Ok(StatusCode::NO_CONTENT);
    }
    let Some(problem) = ready_repository(app, repository).await? else {
        return Ok(StatusCode::NO_CONTENT);
    };
    let registration = Registration::read(&problem)?;
    if event
        .installation
        .is_some_and(|Object(id)| id.id.to_string() != registration.installation_id)
    {
        return Ok(StatusCode::NO_CONTENT);
    }
    update_pull_access(
        app,
        &problem,
        &registration,
        if sweep { None } else { Some(event.number) },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn reconcile_open_proof_pulls(app: &App, problem: &Document) -> Result<()> {
    let registration = Registration::read(problem)?;
    update_pull_access(app, problem, &registration, None).await
}

async fn update_pull_access(
    app: &App,
    problem: &Document,
    registration: &Registration,
    pull: Option<u64>,
) -> Result<()> {
    let repository = registration
        .repository_id
        .parse()
        .map_err(|_| BAD_REGISTRY)?;
    let url = registered_repository_url(problem)?;
    let slug = url.path().trim_start_matches('/');
    let access = app
        .problem_provisioner
        .proof_access(&registration.installation_id, repository)
        .await
        .map_err(|_| WEBHOOK_UNAVAILABLE)?;
    let base = receipt::protected_main(&access, slug, repository)
        .await
        .map_err(merge_check_error)?;
    let inbox = app.store.proof_attempts().await?;
    if let Some(first) = registration
        .first_solution(&access, slug, inbox, &base, true, None)
        .await
        .map_err(merge_check_error)?
    {
        if !problem.contains_key("acceptedSolution") {
            if let Err(error) = registration.save_first_solution(app, problem, &first).await {
                tracing::error!(event = "first_solution_save_failed", code = error.1);
            }
        }
        registration
            .close_ineligible_pulls(&access, slug, repository, &first.owner, pull)
            .await
            .map_err(merge_check_error)?;
    }
    Ok(())
}

async fn ready_repository(app: &App, repository: u64) -> Result<Option<Document>> {
    let problems = app.store.db.collection::<Document>("proofProblems");
    let mut query = problems::ready();
    query.insert("repository.id", repository.to_string());
    let mut rows = problems.find(query).limit(2).await?;
    let first = rows.try_next().await?;
    if first.is_some() && rows.try_next().await?.is_some() {
        return Err(BAD_REGISTRY);
    }
    Ok(first)
}

fn registered_repository_url(problem: &Document) -> Result<url::Url> {
    let repository = problem
        .get_document("repository")
        .map_err(|_| BAD_REGISTRY)?;
    problems::repository_url(registered_str(repository, "url")?).ok_or(BAD_REGISTRY)
}

async fn store_attempt(
    app: &App,
    attempt: &receipt::Attempt<'_>,
    workflow: u64,
    queue: bool,
) -> Result<()> {
    let received = DateTime::now();
    let binding = attempt.inbox_binding();
    let mut snapshot = binding.clone();
    snapshot.extend(doc! {
        "workflowId": workflow.to_string(),
        "receivedAt": received,
        "expiresAt": DateTime::from_millis(received.timestamp_millis() + INBOX_RETENTION_MS)
    });
    if queue {
        snapshot.insert("receiptDueAt", received);
    }
    let inbox = app.store.proof_attempts().await?;
    let key = doc! {"_id": attempt.key()};
    let stored = inbox
        .update_one(key.clone(), doc! {"$setOnInsert": snapshot})
        .upsert(true)
        .await?;
    if !queue {
        return Ok(());
    }
    if stored.upserted_id.is_some() {
        app.proof_wakeup.notify_one();
        return Ok(());
    }
    // An in-progress delivery or earlier replay may have created the row.
    // Redelivery can queue a released attempt with verification budget left.
    let mut registered = key;
    registered.extend(binding);
    registered.insert("workflowId", workflow.to_string());
    let mut available = registered.clone();
    available.extend(claimable_receipt());
    available.extend(doc! {
        "receiptDueAt": {"$exists": false},
        "receiptPublished": {"$ne": true},
    });
    let queued = inbox
        .update_one(available, doc! {"$set": {"receiptDueAt": received}})
        .await?;
    if queued.modified_count == 1 {
        app.proof_wakeup.notify_one();
        return Ok(());
    }
    // A concurrent intake or worker may already have queued or checked it.
    // Read the durable state before acknowledging a write that changed nothing.
    registered.extend(doc! {
        "$and": [
            {"$or": [
                {"expiresAt": {"$gt": received}},
                {"verifiedReceipt": {"$exists": true}}
            ]},
            {"$or": [
                {"receiptDueAt": {"$exists": true}},
                {"receiptStatus": {"$in": ["proved", "unverified"]}},
                {"receiptPublished": true},
                {"receiptClaims": {"$gte": RECEIPT_MAX_CLAIMS}}
            ]}
        ]
    });
    if inbox
        .find_one(registered)
        .projection(doc! {"_id": 1})
        .await?
        .is_none()
    {
        return Err(CHANGED);
    }
    Ok(())
}

pub(crate) async fn run_pending(app: &App) {
    if !app.problem_provisioner.configured() {
        std::future::pending::<()>().await;
    }
    let backfill = async {
        if let Err(error) = recover_accepted_solutions(app).await {
            tracing::error!(event = "first_solution_recovery_failed", code = error.1);
        }
    };
    let pr_dates = async {
        if let Err(error) = recover_pr_creation_times(app, "https://api.github.com").await {
            tracing::error!(event = "pull_creation_time_recovery_failed", code = error.1);
        }
    };
    tokio::join!(backfill, pr_dates, run_receipt_inbox(app));
}

async fn run_receipt_inbox(app: &App) {
    app.problem_provisioner.migrate_proof_hooks(app).await;
    loop {
        match process_pending(app).await {
            Ok(RECEIPT_BATCH_SIZE) => continue,
            Ok(_) => {}
            Err(error) => {
                tracing::error!(event = "proof_completion_recovery_failed", code = error.1)
            }
        }
        tokio::select! {
            _ = app.proof_wakeup.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(60)) => {},
        }
    }
}

/// Process one bounded batch of due, signed completions.
pub(crate) async fn process_pending(app: &App) -> Result<usize> {
    process_pending_with_timeout(app, RECEIPT_TIMEOUT).await
}

pub(crate) async fn process_pending_with_timeout(
    app: &App,
    verification_timeout: Duration,
) -> Result<usize> {
    if !app.problem_provisioner.configured() {
        return Ok(0);
    }
    let inbox = receipt_storage(app.store.proof_attempts()).await??;
    let cutoff = DateTime::now();
    for count in 0..RECEIPT_BATCH_SIZE {
        // The due time also serves as the lease. A replica can reclaim it
        // after expiry if verification or cleanup was interrupted.
        let lease = DateTime::from_millis(DateTime::now().timestamp_millis() + RECEIPT_LEASE_MS);
        let mut due = claimable_receipt();
        due.insert("receiptDueAt", doc! {"$lte": cutoff});
        let Some(saved) = receipt_storage(
            inbox
                .find_one_and_update(
                    due,
                    vec![doc! {"$set": {
                        "receiptDueAt": lease,
                        // Charge the claim before any provider or finalization work.
                        "receiptClaims": {"$cond": [
                            {"$or": [
                                {"$ne": [{"$type": "$verifiedReceipt"}, "missing"]},
                                {"$eq": ["$receiptPublished", true]}
                            ]},
                            "$receiptClaims",
                            {"$add": [{"$ifNull": ["$receiptClaims", 0]}, 1]}
                        ]}
                    }}],
                )
                .hint(Hint::Name(store::PROOF_DUE_INDEX.to_owned()))
                .sort(doc! {"receiptDueAt": 1})
                .return_document(ReturnDocument::Before)
                .projection(doc! {"verifiedReceipt": 0}),
        )
        .await??
        else {
            return Ok(count);
        };
        let claim = doc! {"_id": saved.get("_id"), "receiptDueAt": lease};
        let (verification, reset) = provisioning::with_rate_limit(tokio::time::timeout(
            verification_timeout,
            // The timer and task-local quota scope both retain this future. Keep
            // the receipt's full verification state off the worker's stack.
            Box::pin(process_saved(app, &saved, inbox, &claim)),
        ))
        .await;
        let verification = verification.unwrap_or_else(|_| {
            tracing::warn!(event = "proof_completion_verification_timeout");
            Ok(ReceiptStatus::pending(VERIFICATION_TIMED_OUT))
        });
        match (verification, reset) {
            (Ok(outcome), Some(reset)) if outcome.reason.is_some() || outcome.merge_pending => {
                // Keep the signed work and restore the budgets from immediately before
                // this lease. A concurrent replay keeps ownership of its completed result.
                let mut filter = claim.clone();
                filter.insert("mergeStatus", doc! {"$exists":false});
                let mut fields =
                    doc! {"receiptDueAt": DateTime::from_millis(reset.saturating_mul(1000))};
                for counter in ["receiptClaims", "mergeClaims"] {
                    fields.insert(counter, saved.get_i32(counter).unwrap_or_default());
                }
                let mut changes = Document::new();
                if outcome.reason.is_none() {
                    // Verification succeeded. Only the follow-up merge is waiting for GitHub.
                    fields.insert("receiptStatus", outcome.status);
                    fields.insert("receiptPublished", true);
                    changes.insert("$unset", doc! {"receiptReason":""});
                }
                changes.insert("$set", fields);
                receipt_storage(inbox.update_one(filter, changes)).await??;
            }
            (Ok(outcome), _) => {
                let release = !retry_receipt(&saved, lease, outcome);
                receipt_storage(save_receipt_status(inbox, claim, outcome, release)).await??;
            }
            (Err(error), _) if error.0 == CHANGED.0 => {
                let mut unverified = claim;
                unverified.insert("verifiedReceipt", doc! {"$exists": false});
                receipt_storage(
                    inbox.update_one(unverified, doc! {"$unset": {"receiptDueAt": ""}}),
                )
                .await??;
            }
            (Err(error), _) => return Err(error),
        }
    }
    Ok(RECEIPT_BATCH_SIZE)
}

async fn receipt_storage<F: std::future::IntoFuture>(operation: F) -> Result<F::Output> {
    tokio::time::timeout(RECEIPT_STORAGE_TIMEOUT, operation)
        .await
        .map_err(|_| RECEIPT_STORAGE_TIMED_OUT)
}

fn claimable_receipt() -> Document {
    doc! {"$or": [
        {"verifiedReceipt": {"$exists": true}},
        {
            "$expr": {"$gt": ["$expiresAt", "$$NOW"]},
            "receiptClaims": {"$not": {"$gte": RECEIPT_MAX_CLAIMS}}
        }
    ]}
}

fn retry_receipt(saved: &Document, lease: DateTime, outcome: ReceiptStatus) -> bool {
    // The claim returned the counter before incrementing it.
    policy::retry_receipt(
        outcome
            .reason
            .is_some_and(|reason| reason == VERIFICATION_TIMED_OUT || receipt::retryable(reason)),
        saved.get_i32("receiptClaims").unwrap_or_default(),
        RECEIPT_MAX_RETRIES,
        saved
            .get_datetime("expiresAt")
            .is_ok_and(|expires| *expires > lease),
    )
}

#[test]
fn receipt_deadline_respects_retry_budget_and_expiry() {
    let lease = DateTime::from_millis(RECEIPT_LEASE_MS);
    let outcome = ReceiptStatus::pending(VERIFICATION_TIMED_OUT);
    let mut saved = doc! {
        "expiresAt": DateTime::from_millis(RECEIPT_LEASE_MS + 1),
        "receiptClaims": RECEIPT_MAX_RETRIES - 1,
    };
    assert!(retry_receipt(&saved, lease, outcome));
    saved.insert("receiptClaims", RECEIPT_MAX_RETRIES);
    assert!(!retry_receipt(&saved, lease, outcome));
    saved.remove("receiptClaims");
    saved.insert("expiresAt", lease);
    assert!(!retry_receipt(&saved, lease, outcome));
    saved.remove("expiresAt");
    assert!(!retry_receipt(&saved, lease, outcome));
}

async fn process_saved(
    app: &App,
    saved: &Document,
    inbox: &Collection<Document>,
    claim: &Document,
) -> Result<ReceiptStatus> {
    let id = |field| {
        saved
            .get_str(field)
            .ok()
            .filter(|id| decimal(id))
            .and_then(|id| id.parse::<u64>().ok())
            .ok_or(CHANGED)
    };
    let repository = id("repositoryId")?;
    let run = id("runId")?;
    let workflow = id("workflowId")?;
    let number = saved
        .get_i64("runAttempt")
        .ok()
        .filter(|attempt| *attempt > 0)
        .ok_or(CHANGED)?;
    let problem = ready_repository(app, repository).await?.ok_or(CHANGED)?;
    let registration = Registration::read(&problem).map_err(|_| CHANGED)?;
    let url = registered_repository_url(&problem).map_err(|_| CHANGED)?;
    let attempt = receipt::Attempt {
        registration: &registration,
        slug: url.path().trim_start_matches('/'),
        repository,
        run,
        attempt: number,
    };
    if saved.get_str("_id").ok() != Some(attempt.key().as_str()) {
        return Err(CHANGED);
    }
    let mut outcome = process(app, &attempt, Some(workflow)).await?;
    if outcome.merge_pending {
        outcome.merge_pending =
            reconcile_merge_status(app, &attempt, &problem, inbox, claim, saved).await?;
    }
    Ok(outcome)
}

#[derive(Clone, Copy, Serialize)]
struct ReceiptStatus {
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip)]
    merge_pending: bool,
}

impl ReceiptStatus {
    fn verified(verdict: ProofVerdict) -> Self {
        Self {
            status: verdict.as_str(),
            reason: None,
            merge_pending: false,
        }
    }

    fn pending(reason: &'static str) -> Self {
        Self {
            status: "unverified",
            reason: Some(reason),
            merge_pending: false,
        }
    }
}

async fn process(
    app: &App,
    attempt: &receipt::Attempt<'_>,
    signed_workflow: Option<u64>,
) -> Result<ReceiptStatus> {
    let inbox = app.store.proof_attempts().await?;
    let key = doc! {"_id": attempt.key()};
    let binding = attempt.inbox_binding();
    let check_snapshot = |saved: &Document, workflow: Option<u64>| {
        binding
            .iter()
            .all(|(field, value)| saved.get(field) == Some(value))
            && workflow.is_none_or(|id| saved.get_str("workflowId").ok() == Some(&id.to_string()))
    };
    if let Some(saved) = inbox.find_one(key.clone()).await? {
        if !check_snapshot(&saved, signed_workflow) {
            return Err(CHANGED);
        }
        if let Some(receipt) = saved.get("verifiedReceipt") {
            let receipt = receipt.as_document().ok_or(CHANGED)?;
            let citation = archived_citation(receipt)?;
            let outcome = publish_receipt(app, attempt, citation.clone()).await?;
            if signed_workflow.is_none() {
                let mut update = key;
                update.extend(binding);
                save_receipt_status(inbox, update, outcome, false).await?;
            }
            return Ok(outcome);
        }
        if saved.get_bool("receiptPublished").ok() == Some(true) {
            // The first public citation for a commit can belong to another run.
            let verdict = saved
                .get_str("receiptStatus")
                .ok()
                .and_then(ProofVerdict::parse)
                .ok_or(CHANGED)?;
            return Ok(ReceiptStatus::verified(verdict));
        }
        if saved.get_str("receiptStatus").ok() == Some("proved") {
            // A proved status from before the publication marker needs its own citation.
            let mut legacy = attempt.registration.proof_filter();
            legacy.extend(doc! {
                "problemId": {"$exists": false},
                "runId": attempt.run.to_string(),
                "runAttempt": attempt.attempt,
            });
            if let Some(record) = app
                .store
                .proof_records()
                .await?
                .find_one(verified_proofs(legacy))
                .collation(identifier_collation())
                .await?
            {
                return Ok(ReceiptStatus::verified(record.verdict));
            }
        }
    }
    let access = match app
        .problem_provisioner
        .proof_access(&attempt.registration.installation_id, attempt.repository)
        .await
    {
        Ok(access) => access,
        Err(error) => {
            let reason = if error.is_transport_unavailable()
                || error.http_status().is_some_and(receipt::temporary_status)
            {
                "installation_read_temporarily_unavailable"
            } else {
                "installation_read_unavailable"
            };
            return Ok(ReceiptStatus::pending(reason));
        }
    };
    let run = match attempt.fetch_run(&access).await {
        Ok(run) => run,
        Err(reason) => return Ok(ReceiptStatus::pending(reason)),
    };
    if signed_workflow.is_some_and(|workflow| workflow != run.workflow_id) {
        return Ok(ReceiptStatus::pending("workflow_id_mismatch"));
    }
    // Publisher replay can recover a missed delivery. Persist only after the
    // installation API supplies the exact successful attempt's identity.
    if signed_workflow.is_none() {
        store_attempt(app, attempt, run.workflow_id, false).await?;
    }
    let Some(saved) = inbox
        .find_one(key.clone())
        .projection(doc! {"verifiedReceipt": 0})
        .await?
    else {
        return Ok(ReceiptStatus::pending("inbox_attempt_unavailable"));
    };
    if !check_snapshot(&saved, Some(run.workflow_id)) {
        return Err(CHANGED);
    }
    let result = Box::pin(attempt.verify(app, &access, &run, &saved)).await?;
    let outcome = match result {
        Ok((citation, archive)) => {
            let mut snapshot = key.clone();
            snapshot.extend(binding.clone());
            snapshot.insert("workflowId", run.workflow_id.to_string());
            let archive = Binary {
                subtype: mongodb::bson::spec::BinarySubtype::Generic,
                bytes: archive,
            };
            let mut unwritten = snapshot.clone();
            unwritten.extend(doc! {
                "verifiedReceipt": {"$exists": false},
                "expiresAt": {"$gt": DateTime::now()}
            });
            // Keep the original artifact even when its verdict differs from the
            // published decision. Once archived, replay needs no provider access.
            let saved = inbox.update_one(unwritten, vec![
                doc! {"$set": {
                    "verifiedReceipt": {"$literal": {"citation": &citation, "archive": archive}},
                    "receiptDueAt": {"$ifNull": ["$receiptDueAt", DateTime::now()]}
                }},
                doc! {"$unset": "expiresAt"},
            ]).await?;
            if saved.matched_count == 0 {
                snapshot.insert("verifiedReceipt.citation", &citation);
                if inbox
                    .find_one(snapshot)
                    .projection(doc! {"_id": 1})
                    .await?
                    .is_none()
                {
                    return Err(CHANGED);
                }
            } else if signed_workflow.is_none() {
                app.proof_wakeup.notify_one();
            }
            publish_receipt(app, attempt, citation).await?
        }
        Err(reason) => ReceiptStatus::pending(reason),
    };
    if signed_workflow.is_none() {
        let mut update = key;
        update.extend(binding);
        update.insert("workflowId", run.workflow_id.to_string());
        save_receipt_status(inbox, update, outcome, false).await?;
    }
    Ok(outcome)
}

async fn publish_receipt(
    app: &App,
    attempt: &receipt::Attempt<'_>,
    mut citation: Document,
) -> Result<ReceiptStatus> {
    let raw = citation.get_str("verdict").map_err(|_| CHANGED)?;
    let same_attempt = citation.get_str("runId").ok() == Some(&attempt.run.to_string())
        && citation.get_i64("runAttempt").ok() == Some(attempt.attempt);
    let verdict = match policy::publication(
        same_attempt,
        raw == receipt::POLICY_UPGRADE,
        citation.get_document("topicProof").is_ok(),
        raw == ProofVerdict::Proved.as_str(),
        raw == ProofVerdict::Disproved.as_str(),
    ) {
        policy::Publication::Maintenance => {
            return Ok(ReceiptStatus {
                status: receipt::POLICY_UPGRADE,
                reason: None,
                merge_pending: true,
            })
        }
        policy::Publication::Proof => ProofVerdict::Proved,
        policy::Publication::Disproof => ProofVerdict::Disproved,
        policy::Publication::Reject => return Err(CHANGED),
    };
    let merge_pending = citation.remove("topicProof").is_some();
    citation.insert("problemId", &attempt.registration.problem_id);
    app.store
        .insert_verified_proof(attempt.registration.proof_filter(), citation)
        .await?;
    let _ = app
        .hot_problems
        .tell(votes::MarkResolved {
            problem_id: attempt.registration.problem_id.clone(),
        })
        .await;
    Ok(ReceiptStatus {
        merge_pending,
        ..ReceiptStatus::verified(verdict)
    })
}

fn archived_citation(record: &Document) -> Result<&Document> {
    let citation = record.get_document("citation").map_err(|_| CHANGED)?;
    let archive = record.get_binary_generic("archive").map_err(|_| CHANGED)?;
    let evidence = citation
        .get_document("receiptEvidence")
        .map_err(|_| CHANGED)?;
    if evidence.get_str("artifactDigest").ok()
        != Some(&format!("sha256:{}", receipt::hash(archive)))
    {
        return Err(CHANGED);
    }
    Ok(citation)
}

async fn reconcile_merge_status(
    app: &App,
    attempt: &receipt::Attempt<'_>,
    problem: &Document,
    inbox: &Collection<Document>,
    claim: &Document,
    saved: &Document,
) -> Result<bool> {
    if saved.contains_key("mergeStatus") {
        return Ok(false);
    }
    let Some(row) = receipt_storage(
        inbox
            .find_one_and_update(claim.clone(), doc! {"$inc": {"mergeClaims": 1}})
            .projection(
                doc! {"verifiedReceipt.citation": 1, "mergeClaims": 1, "mergeCommitSha": 1},
            ),
    )
    .await??
    else {
        return Ok(false);
    };
    let attempts = row.get_i32("mergeClaims").unwrap_or_default();
    let citation = row
        .get_document("verifiedReceipt")
        .and_then(|receipt| receipt.get_document("citation"))
        .map_err(|_| CHANGED)?;
    let publish = async {
        let access = app
            .problem_provisioner
            .proof_access(&attempt.registration.installation_id, attempt.repository)
            .await
            .map_err(|error| {
                if error.is_transport_unavailable()
                    || error.http_status().is_some_and(receipt::temporary_status)
                {
                    "installation_read_temporarily_unavailable"
                } else {
                    "installation_read_unavailable"
                }
            })?;
        if citation.get_str("verdict").ok() != Some(receipt::POLICY_UPGRADE)
            && attempt
                .slug
                .split_once('/')
                .is_some_and(|(owner, _)| owner == provisioning::repository_owner())
        {
            let landed = land_verified_attempt(app, attempt, problem, &access, citation)
                .await
                .map_err(|error| error.1)?;
            return Ok(landed.merge_commit_sha);
        }
        attempt
            .publish_merge_status(app, &access, citation, row.get_str("mergeCommitSha").ok())
            .await
    };
    let outcome = if attempts < RECEIPT_MAX_CLAIMS {
        publish.await
    } else {
        Err("merge_status_retry_exhausted")
    };
    if provisioning::publisher_retry_at().is_some() && outcome.is_err() {
        return Ok(true);
    }
    let update = match outcome {
        Ok(merge) => doc! {"mergeStatus": "success", "mergeCommitSha": merge},
        Err(reason) if receipt::retryable(reason) && attempts < RECEIPT_MAX_RETRIES => {
            return Ok(true)
        }
        Err(reason) => doc! {"mergeStatus": reason},
    };
    receipt_storage(inbox.update_one(claim.clone(), doc! {"$set": update})).await??;
    Ok(false)
}

async fn save_receipt_status(
    inbox: &Collection<Document>,
    mut update: Document,
    outcome: ReceiptStatus,
    release: bool,
) -> Result<()> {
    let mut status = doc! {"receiptStatus": outcome.status};
    let mut unset = Document::new();
    if let Some(reason) = outcome.reason {
        // A verification deadline can elapse after the archive is durable.
        // Preserve its publication lease, including archives saved by a replay.
        update.insert("receiptPublished", doc! {"$ne": true});
        update.insert("verifiedReceipt", doc! {"$exists": false});
        status.insert("receiptReason", reason);
    } else {
        status.insert("receiptPublished", true);
        unset.insert("receiptReason", "");
    }
    if !outcome.merge_pending && (release || outcome.reason.is_none()) {
        unset.insert("receiptDueAt", "");
    }
    let mut changes = doc! {"$set": status};
    if !unset.is_empty() {
        changes.insert("$unset", unset);
    }
    inbox.update_one(update, changes).await?;
    Ok(())
}

async fn queue_archived_merge_replay(app: &App, attempt: &receipt::Attempt<'_>) -> Result<()> {
    let mut filter = attempt.inbox_binding();
    filter.extend(doc! {
        "_id": attempt.key(),
        "verifiedReceipt.citation.topicProof": {"$exists": true},
        "receiptDueAt": {"$exists": false},
    });
    let inbox = app.store.proof_attempts().await?;
    let update = doc! {
        "$set": {"receiptDueAt": DateTime::now()},
        "$unset": {"mergeStatus": "", "mergeClaims": ""},
    };
    if receipt_storage(inbox.update_one(filter, update))
        .await??
        .modified_count
        == 1
    {
        app.proof_wakeup.notify_one();
    }
    Ok(())
}

async fn replay_attempt(
    State(app): State<App>,
    headers: HeaderMap,
    Path((identifier, run, attempt)): Path<(String, u64, i64)>,
) -> Result<Json<ReceiptStatus>> {
    auth::publisher(
        &app,
        &headers,
        axum::http::Method::POST,
        &permissions::REVIEW_PROOFS,
    )
    .await?;
    let problem = ready_attempt_problem(&app, &identifier, run, attempt).await?;
    let registration = Registration::read(&problem)?;
    let url = registered_repository_url(&problem)?;
    let attempt = receipt::Attempt {
        registration: &registration,
        slug: url.path().trim_start_matches('/'),
        repository: registration
            .repository_id
            .parse()
            .map_err(|_| BAD_REGISTRY)?,
        run,
        attempt,
    };
    let status = tokio::time::timeout(Duration::from_secs(35), process(&app, &attempt, None))
        .await
        .unwrap_or_else(|_| Ok(ReceiptStatus::pending(VERIFICATION_TIMED_OUT)))?;
    if status.merge_pending {
        queue_archived_merge_replay(&app, &attempt).await?;
    }
    Ok(Json(status))
}

async fn ready_attempt_problem(
    app: &App,
    identifier: &str,
    run: u64,
    attempt: i64,
) -> Result<Document> {
    if run == 0 || attempt <= 0 {
        return Err(invalid("invalid_proof_attempt"));
    }
    let filter =
        ready_problem_filter(identifier).ok_or_else(|| invalid("invalid_proof_attempt"))?;
    app.store
        .db
        .collection::<Document>("proofProblems")
        .find_one(filter)
        .collation(identifier_collation())
        .await?
        .ok_or(MISSING)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LandedProof {
    merge_commit_sha: String,
}

async fn merge_attempt(
    State(app): State<App>,
    headers: HeaderMap,
    Path((identifier, run, number)): Path<(String, u64, i64)>,
    body: Bytes,
) -> Result<Json<LandedProof>> {
    auth::publisher(
        &app,
        &headers,
        axum::http::Method::POST,
        &permissions::REVIEW_PROOFS,
    )
    .await?;
    if !body.is_empty() {
        return Err(invalid("unexpected_proof_merge_body"));
    }
    let problem = ready_attempt_problem(&app, &identifier, run, number).await?;
    let registration = Registration::read(&problem)?;
    let url = registered_repository_url(&problem)?;
    let attempt = receipt::Attempt {
        registration: &registration,
        slug: url.path().trim_start_matches('/'),
        repository: registration
            .repository_id
            .parse()
            .map_err(|_| BAD_REGISTRY)?,
        run,
        attempt: number,
    };
    if ready_repository(&app, attempt.repository)
        .await?
        .and_then(|row| row.get_object_id("_id").ok())
        != problem.get_object_id("_id").ok()
    {
        return Err(CHANGED);
    }
    let mut archived = attempt.inbox_binding();
    let key = attempt.key();
    archived.insert("_id", &key);
    archived.insert(
        "verifiedReceipt.citation.topicProof",
        doc! {"$type": "object"},
    );
    let inbox = app.store.proof_attempts().await?;
    let row = receipt_storage(inbox.find_one(archived))
        .await??
        .ok_or(MISSING)?;
    let record = row.get_document("verifiedReceipt").map_err(|_| CHANGED)?;
    let citation = archived_citation(record)?;
    let access = app
        .problem_provisioner
        .proof_access(&registration.installation_id, attempt.repository)
        .await
        .map_err(|_| {
            ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "proof_merge_provider_unavailable",
            )
        })?;
    Ok(Json(
        land_verified_attempt(&app, &attempt, &problem, &access, citation).await?,
    ))
}

async fn land_verified_attempt(
    app: &App,
    attempt: &receipt::Attempt<'_>,
    problem: &Document,
    access: &provisioning::ProofAccess<'_>,
    citation: &Document,
) -> Result<LandedProof> {
    let registration = attempt.registration;
    let key = attempt.key();
    let verdict = citation.get_str("verdict").map_err(|_| CHANGED)?;
    if (verdict != receipt::POLICY_UPGRADE && ProofVerdict::parse(verdict).is_none())
        || citation.get_str("runId").ok() != Some(&attempt.run.to_string())
        || citation.get_i64("runAttempt").ok() != Some(attempt.attempt)
    {
        return Err(CHANGED);
    }
    let evidence = attempt
        .merge_evidence(citation)
        .map_err(merge_check_error)?;
    let problems = app.store.problems().await?;
    let mut snapshot = problems::ready();
    snapshot.extend(doc! {
        "_id": problem.get_object_id("_id").map_err(|_| BAD_REGISTRY)?,
        "problemId": &registration.problem_id,
        "repository.id": &registration.repository_id,
        "repository.installationId": &registration.installation_id,
        "target.id": &registration.target_id,
        "target.digest": &registration.target_digest,
        "target.baselineSha": &registration.baseline_sha,
    });
    let current = receipt_storage(
        problems
            .find_one(snapshot.clone())
            .projection(doc! {"proofMerge": 1}),
    )
    .await??
    .ok_or(CHANGED)?;
    let active = current.get_document("proofMerge").ok();
    if active.is_some_and(|active| active.get_str("attemptKey").ok() != Some(key.as_str())) {
        return Err(MERGE_LOCKED);
    }
    let landed = attempt
        .landed_merge(access, &evidence)
        .await
        .map_err(|error| {
            if active.is_some() {
                MERGE_UNKNOWN
            } else {
                merge_check_error(error)
            }
        })?;
    let lock_matches = active.is_some_and(|lock| {
        lock.get_str("base").ok() == Some(evidence.base.as_str())
            && lock.get_str("head").ok() == Some(evidence.head.as_str())
            && lock
                .get_str("reportedSha")
                .ok()
                .is_none_or(|reported| Some(reported) == landed.as_deref())
    });
    match policy::recover_merge(landed.is_some(), active.is_some(), lock_matches) {
        policy::MergeRecovery::Confirm => {
            let merge_commit_sha = landed.ok_or(MERGE_UNKNOWN)?;
            if let Some(active) = active {
                release_proof_merge(
                    problems,
                    snapshot,
                    active.get_object_id("id").map_err(|_| CHANGED)?,
                )
                .await?;
            }
            return attempt
                .record_landing(app, problem, access, &evidence, citation, merge_commit_sha)
                .await;
        }
        policy::MergeRecovery::Unknown => return Err(MERGE_UNKNOWN),
        policy::MergeRecovery::Prepare => {}
    }
    // Complete provider preflight before claiming the one outstanding merge write.
    // The strict base rule and the head SHA on the PUT still bind the prepared request.
    attempt
        .current_merge_candidate(app, access, &evidence, verdict == receipt::POLICY_UPGRADE)
        .await
        .map_err(merge_check_error)?;
    let request = attempt
        .prepare_merge(access, &evidence)
        .await
        .map_err(merge_check_error)?;
    let lock = ObjectId::new();
    let mut unlocked = snapshot.clone();
    unlocked.insert("proofMerge", doc! {"$exists": false});
    if receipt_storage(problems.update_one(
        unlocked,
        doc! {"$set": {"proofMerge": {
            "id": lock,
            "attemptKey": &key,
            "base": &evidence.base,
            "head": &evidence.head,
        }}},
    ))
    .await??
    .matched_count
        != 1
    {
        return Err(MERGE_LOCKED);
    }
    let result = receipt::send_merge(request).await;
    let expected = match result {
        receipt::MergeRequest::Rejected(reason) => {
            release_proof_merge(problems, snapshot, lock).await?;
            return Err(merge_check_error(reason));
        }
        receipt::MergeRequest::Reported(commit) => {
            let mut active = snapshot.clone();
            active.insert("proofMerge.id", lock);
            receipt_storage(
                problems.update_one(active, doc! {"$set": {"proofMerge.reportedSha": &commit}}),
            )
            .await??;
            Some(commit)
        }
        receipt::MergeRequest::Unknown => None,
    };
    let merge_commit_sha = attempt
        .landed_merge(access, &evidence)
        .await
        .map_err(|_| MERGE_UNKNOWN)?
        .ok_or(MERGE_UNKNOWN)?;
    if expected
        .as_ref()
        .is_some_and(|expected| expected != &merge_commit_sha)
    {
        return Err(MERGE_UNKNOWN);
    }
    release_proof_merge(problems, snapshot, lock).await?;
    attempt
        .record_landing(app, problem, access, &evidence, citation, merge_commit_sha)
        .await
}

async fn release_proof_merge(
    problems: &Collection<Document>,
    mut snapshot: Document,
    lock: ObjectId,
) -> Result<()> {
    snapshot.insert("proofMerge.id", lock);
    receipt_storage(problems.update_one(snapshot, doc! {"$unset": {"proofMerge": ""}})).await??;
    Ok(())
}

fn merge_check_error(reason: &'static str) -> ApiError {
    let status = if reason == "github_temporarily_unavailable"
        || reason == "repository_permission_unverified"
        || reason == "proof_merge_provider_unavailable"
    {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::CONFLICT
    };
    ApiError(status, reason)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProofRecord {
    trureturing_revision: Option<String>,
    pub(crate) verdict: ProofVerdict,
    pub(crate) proof_sha: String,
    run_id: Option<String>,
    run_attempt: Option<i64>,
    run_url: Option<String>,
    pull_request_number: Option<String>,
    #[serde(default, deserialize_with = "optional_pr_time")]
    pull_request_created_at: Option<String>,
    #[serde(default, deserialize_with = "optional_attribution")]
    author: Option<ProofAuthor>,
    #[serde(default, deserialize_with = "optional_attribution")]
    author_retry_at: Option<DateTime>,
}

#[derive(Deserialize)]
pub(crate) struct AcceptedProofRow {
    #[serde(rename = "_id")]
    id: ObjectId,
    #[serde(flatten)]
    record: ProofRecord,
}

impl AcceptedProofRow {
    pub(crate) fn into_inscription(self, repository: &url::Url) -> ProofInscription {
        let proof = self.record.public(repository.as_str());
        ProofInscription {
            verdict: proof.verdict,
            proof_sha: proof.proof_sha,
            commit_url: proof.proof_url,
            citation: proof.citation,
            verified_at: verified_at(self.id),
        }
    }
}

pub(crate) fn verified_at(id: ObjectId) -> String {
    let timestamp =
        time::OffsetDateTime::from_unix_timestamp(id.timestamp().timestamp_millis() / 1000)
            .expect("ObjectId's u32 timestamp fits OffsetDateTime");
    format!(
        "{}T{:02}:{:02}:{:02}Z",
        timestamp.date(),
        timestamp.hour(),
        timestamp.minute(),
        timestamp.second()
    )
}

// Attribution is enriched independently of the receipt and may be absent.
fn optional_attribution<'de, D, T>(input: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = Bson::deserialize(input)?;
    Ok(mongodb::bson::deserialize_from_bson(value).ok())
}

// PR creation time is optional display metadata in both provider responses and old records.
pub(crate) fn optional_pr_time<'de, D>(input: D) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value: Option<String> = optional_attribution(input)?;
    Ok(value
        .and_then(|raw| DateTime::parse_rfc3339_str(raw).ok())
        .and_then(|time| time.try_to_rfc3339_string().ok()))
}

#[derive(Clone, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProofAuthor {
    pub(crate) github_id: String,
    pub(crate) login: String,
}

#[derive(Deserialize)]
struct GithubPull {
    number: u64,
    #[serde(default, deserialize_with = "optional_pr_time")]
    created_at: Option<String>,
    base: GithubPullBase,
    user: Option<GithubUser>,
}

#[derive(Deserialize)]
struct GithubPullBase {
    repo: GithubId,
}

#[derive(Deserialize)]
struct GithubUser {
    id: u64,
    login: String,
}

async fn checked_pull(
    http: &reqwest::Client,
    endpoint: &str,
    repository_id: &str,
    pull_request_number: &str,
) -> std::result::Result<Option<GithubPull>, reqwest::Error> {
    let pull: GithubPull = http
        .get(endpoint)
        .header("User-Agent", "lean4human")
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(2))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok((pull.base.repo.id.to_string() == repository_id
        && pull.number.to_string() == pull_request_number)
        .then_some(pull))
}

impl GithubPull {
    fn attribution(self) -> Option<(ProofAuthor, Option<String>)> {
        let user = self.user?;
        (user.id > 0 && !user.login.is_empty()).then(|| {
            (
                ProofAuthor {
                    github_id: user.id.to_string(),
                    login: user.login,
                },
                self.created_at,
            )
        })
    }
}

async fn recover_pr_creation_times(app: &App, api_origin: &str) -> Result<()> {
    let records = app.store.proof_records().await?;
    let missing = verified_proofs(doc! {"pullRequestCreatedAt": null});
    let mut pairs = records.aggregate([
        doc! {"$match": &missing},
        doc! {"$group": {"_id": {"repositoryId": "$repositoryId", "pullRequestNumber": "$pullRequestNumber"}}},
    ]).await?;
    while let Some(row) = pairs.try_next().await? {
        let pair = row.get_document("_id").map_err(|_| BAD_REGISTRY)?;
        let repository = pair.get_str("repositoryId").map_err(|_| BAD_REGISTRY)?;
        let number = pair
            .get_str("pullRequestNumber")
            .map_err(|_| BAD_REGISTRY)?;
        if !decimal(repository) || !decimal(number) {
            continue;
        }
        let endpoint = format!("{api_origin}/repositories/{repository}/pulls/{number}");
        let pull = match checked_pull(&app.http, &endpoint, repository, number).await {
            Ok(pull) => pull,
            Err(error) => {
                tracing::warn!(
                    event = "pull_creation_time_lookup_failed",
                    upstream_status = error.status().map(|s| s.as_u16())
                );
                if matches!(
                    error.status(),
                    Some(StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS)
                ) {
                    break;
                }
                continue;
            }
        };
        if let Some(created_at) = pull.and_then(|pull| pull.created_at) {
            let mut filter = missing.clone();
            filter.extend(pair.clone());
            records
                .update_many(filter, doc! {"$set": {"pullRequestCreatedAt": created_at}})
                .await?;
        }
    }
    Ok(())
}

async fn refresh_author(
    records: &Collection<ProofRecord>,
    http: &reqwest::Client,
    endpoint: &str,
    registration: &Registration,
    proof: &mut ProofRecord,
    now: DateTime,
) {
    let mut filter = proof.verdict.filter(registered_proofs(
        registration.proof_filter(),
        &registration.problem_id,
    ));
    filter.extend(doc! {
        "proofSha": &proof.proof_sha,
        "pullRequestNumber": &proof.pull_request_number,
        "author": null
    });
    let mut claim = filter.clone();
    claim.insert(
        "$or",
        [
            doc! {"authorRetryAt": null},
            doc! {"authorRetryAt": {"$lte": now}},
        ],
    );
    let retry_at = DateTime::from_millis(now.timestamp_millis() + AUTHOR_RETRY_MS);
    if !records
        .update_one(claim, doc! {"$set": {"authorRetryAt": retry_at}})
        .await
        .is_ok_and(|update| update.matched_count == 1)
    {
        return;
    }
    let Some(number) = proof.pull_request_number.as_deref() else {
        return;
    };
    if let Some((author, created_at)) =
        checked_pull(http, endpoint, &registration.repository_id, number)
            .await
            .ok()
            .flatten()
            .and_then(GithubPull::attribution)
    {
        if let Ok(author_doc) = serialize_to_document(&author) {
            let mut attribution = doc! {"author": author_doc};
            if let Some(created_at) = created_at {
                attribution.insert("pullRequestCreatedAt", &created_at);
                proof.pull_request_created_at = Some(created_at);
            }
            let _ = records
                .update_one(
                    filter,
                    doc! {
                        "$set": attribution,
                        "$unset": {"authorRetryAt": ""}
                    },
                )
                .await;
        }
        proof.author = Some(author);
    }
}

#[derive(Deserialize)]
struct HistoryQuery {
    after: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct History {
    status: problems::ProofStatus,
    proofs: Vec<PublicProof>,
    next_cursor: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PublicProof {
    verdict: ProofVerdict,
    pub(crate) proof_sha: String,
    pub(crate) proof_url: String,
    #[serde(flatten)]
    pub(crate) citation: ProofCitation,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProofInscription {
    verdict: ProofVerdict,
    proof_sha: String,
    commit_url: String,
    #[serde(flatten)]
    citation: ProofCitation,
    /// UTC verification time from the accepted proof receipt's ObjectId.
    #[schema(format = DateTime)]
    verified_at: String,
}

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProofCitation {
    #[serde(skip_serializing_if = "Option::is_none")]
    trureturing_revision: Option<String>,
    run_id: Option<String>,
    run_attempt: Option<i64>,
    run_url: Option<String>,
    pull_request_number: Option<String>,
    pull_request_url: Option<String>,
    /// GitHub creation time of the associated PR, when present in its metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    pull_request_created_at: Option<String>,
    author: Option<ProofAuthor>,
}

impl ProofRecord {
    pub(crate) fn run_url(&self, repository_url: &str) -> Option<String> {
        let prefix = format!("{repository_url}/actions/runs/");
        match (self.run_id.as_deref(), self.run_attempt) {
            (Some(id), Some(attempt)) if decimal(id) && attempt > 0 => {
                return Some(format!("{prefix}{id}/attempts/{attempt}"));
            }
            (None, None) => {}
            _ => return None,
        }
        let url = self.run_url.as_deref()?;
        let suffix = url.strip_prefix(&prefix)?;
        let valid = match suffix.split_once("/attempts/") {
            Some((id, attempt)) => decimal(id) && decimal(attempt),
            None => decimal(suffix),
        };
        valid.then(|| url.to_owned())
    }

    pub(crate) fn public(self, repository_url: &str) -> PublicProof {
        let run_url = self.run_url(repository_url);
        PublicProof {
            verdict: self.verdict,
            proof_url: format!("{repository_url}/commit/{}", self.proof_sha),
            proof_sha: self.proof_sha,
            citation: ProofCitation {
                trureturing_revision: self.trureturing_revision,
                run_url,
                pull_request_url: self
                    .pull_request_number
                    .as_deref()
                    .filter(|number| decimal(number))
                    .map(|number| format!("{repository_url}/pull/{number}")),
                pull_request_created_at: self.pull_request_created_at,
                run_id: self.run_id,
                run_attempt: self.run_attempt,
                pull_request_number: self.pull_request_number,
                author: self
                    .author
                    .filter(|author| decimal(&author.github_id) && !author.login.is_empty()),
            },
        }
    }
}

fn ready_problem_filter(identifier: &str) -> Option<Document> {
    let mut filter = problems::ready();
    filter.extend(problems::problem_identifier_filter(identifier)?);
    Some(filter)
}

fn identifier_collation() -> Collation {
    Collation::builder().locale("simple").build()
}

async fn history(
    State(app): State<App>,
    Path(identifier): Path<String>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<History>> {
    let filter = ready_problem_filter(&identifier).ok_or(MISSING)?;
    if query.after.as_deref().is_some_and(|value| !sha(value)) {
        return Err(invalid("invalid_proof_cursor"));
    }

    let problem = app
        .store
        .problems_with_decisions()
        .aggregate([
            doc! {"$match": filter},
            with_proof_decision(),
            doc! {"$set": {"selectedVerdict": decision_verdict()}},
        ])
        .collation(identifier_collation())
        .await?
        .try_next()
        .await?
        .ok_or(MISSING)?;
    let verdict = problem
        .get_str("selectedVerdict")
        .ok()
        .and_then(ProofVerdict::parse);
    let status = problems::ProofStatus::from(verdict);
    if verdict.is_none() {
        return Ok(Json(History {
            status,
            proofs: Vec::new(),
            next_cursor: None,
        }));
    }
    let registration = Registration::read(&problem)?;
    let repository_url = registered_repository_url(&problem)?;
    let records = app.store.proof_records().await?;
    let mut page_filter = verified_proofs(registered_proofs(
        registration.proof_filter(),
        &registration.problem_id,
    ));
    if let Some(after) = &query.after {
        page_filter.insert("proofSha", doc! {"$gt": after});
    }
    let mut proofs: Vec<ProofRecord> = records
        .find(page_filter)
        .collation(identifier_collation())
        .sort(doc! {"proofSha": 1})
        .limit(PAGE_SIZE as i64 + 1)
        .await?
        .try_collect()
        .await?;
    let next_cursor = crate::pagination::retain_page(&mut proofs, PAGE_SIZE)
        .map(|last| proofs[last].proof_sha.clone());

    let now = DateTime::now();
    let slug = repository_url.path().trim_start_matches('/');
    if let Some(proof) = proofs.iter_mut().find(|proof| {
        proof.author.is_none()
            && proof.pull_request_number.as_deref().is_some_and(decimal)
            && proof.author_retry_at.is_none_or(|retry_at| retry_at <= now)
    }) {
        let number = proof.pull_request_number.as_deref().ok_or(BAD_REGISTRY)?;
        let endpoint = format!("https://api.github.com/repos/{slug}/pulls/{number}");
        refresh_author(records, &app.http, &endpoint, &registration, proof, now).await;
    }

    Ok(Json(History {
        status,
        proofs: proofs
            .into_iter()
            .map(|proof| proof.public(repository_url.as_str()))
            .collect(),
        next_cursor,
    }))
}

pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route(
            "/api/github/webhook",
            post(webhook).layer(DefaultBodyLimit::max(MAX_WORKFLOW_BODY)),
        )
        .route("/api/v1/problems/{problemId}/proofs", get(history))
        .route(
            "/api/v1/admin/problems/{problemId}/accepted-solution/reconcile",
            post(acceptance::reconcile),
        )
        .route(
            "/api/v1/admin/problems/{problemId}/proof-attempts/{run}/{attempt}/replay",
            post(replay_attempt),
        )
        .route(
            "/api/v1/admin/problems/{problemId}/proof-attempts/{run}/{attempt}/merge",
            post(merge_attempt),
        )
}

#[cfg(test)]
#[path = "../tests/proofs.rs"]
mod tests;

// Flat reads keep verification and joins local to the API. The evidence
// projection carries the same verification inputs as verified_proofs.
pub(crate) fn receipt_projection() -> Document {
    doc! {
        "_id": 1, "author.githubId": 1, "author.login": 1, "verdict": 1,
        "proofSha": 1, "pullRequestNumber": 1, "pullRequestCreatedAt": 1,
        "runId": 1, "runAttempt": 1, "runUrl": 1, "trureturingRevision": 1,
        "repositoryId": 1, "installationId": 1, "targetId": 1, "targetDigest": 1,
        "baselineSha": 1, "problemId": 1,
        "receiptEvidence.workflowKind": 1, "receiptEvidence.workflowRevision": 1,
        "receiptEvidence.checkerRevision": 1, "receiptEvidence.checkSuiteNodeId": 1,
        "receiptEvidence.artifactId": 1, "receiptEvidence.artifactDigest": 1,
        "receiptEvidence.inputDigest": 1, "receiptEvidence.kernelLogSha256": 1,
    }
}

pub(crate) async fn flat_find(
    collection: &Collection<Document>,
    filter: Document,
    projection: Document,
) -> Result<Vec<Document>> {
    Ok(collection
        .find(filter)
        .projection(projection)
        .read_concern(mongodb::options::ReadConcern::majority())
        .max_time(problems::MAX_TIME)
        .await?
        .try_collect()
        .await?)
}

fn str_field(row: &Document, key: &str) -> Option<bool> {
    row.get_str(key).ok().map(|s| !s.is_empty())
}

fn valid_evidence(row: &Document) -> bool {
    let Ok(evidence) = row.get_document("receiptEvidence") else {
        return false;
    };
    let Ok(workflow) = evidence.get_str("workflowRevision") else {
        return false;
    };
    let Ok(checker) = evidence.get_str("checkerRevision") else {
        return false;
    };
    let checker_policy = provisioning::PAPER_POLICIES
        .iter()
        .find(|policy| policy.checker == checker);
    let trusted = match evidence.get("workflowKind") {
        None => receipt::ACCEPTED_REVISIONS.contains(&workflow) && checker == receipt::CHECKER,
        Some(Bson::String(kind)) if kind == receipt::TOPIC_SOURCE => {
            sha(workflow) && checker_policy.is_some()
        }
        _ => false,
    };
    let upstream = match row.get("trureturingRevision") {
        None => true,
        Some(Bson::String(revision)) => {
            revision.len() == 40
                && sha(revision)
                && checker_policy.is_some_and(|policy| policy.resolve_upstream)
        }
        _ => false,
    };
    let sha256 = |value: &str| value.len() == 64 && sha(value);
    trusted
        && upstream
        && str_field(evidence, "checkSuiteNodeId") == Some(true)
        && evidence.get_str("artifactId").is_ok_and(receipt_id)
        && evidence
            .get_str("artifactDigest")
            .ok()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .is_some_and(sha256)
        && ["inputDigest", "kernelLogSha256"]
            .into_iter()
            .all(|key| evidence.get_str(key).is_ok_and(sha256))
}

// Receipt IDs follow the archived schema. Public author IDs additionally
// need to fit u64, since the public ranking and URL use numeric IDs.
fn receipt_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && !value.starts_with('0')
        && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn verified_row(row: &Document) -> Option<AcceptedProofRow> {
    let id = row.get_object_id("_id").ok()?;
    let verdict = ProofVerdict::parse(row.get_str("verdict").ok()?)?;
    let proof_sha = row.get_str("proofSha").ok()?;
    let run_attempt = match row.get("runAttempt") {
        Some(Bson::Int32(attempt)) => i64::from(*attempt),
        Some(Bson::Int64(attempt)) => *attempt,
        _ => return None,
    };
    if run_attempt < 1
        || !sha(proof_sha)
        || !row.get_str("baselineSha").is_ok_and(sha)
        || !row
            .get_str("targetDigest")
            .is_ok_and(|v| v.len() == 64 && sha(v))
        || str_field(row, "targetId") != Some(true)
        || ![
            "installationId",
            "repositoryId",
            "runId",
            "pullRequestNumber",
        ]
        .into_iter()
        .all(|key| row.get_str(key).is_ok_and(receipt_id))
        || !matches!(row.get("runUrl"), None | Some(Bson::String(_) | Bson::Null))
        || !valid_evidence(row)
    {
        return None;
    }
    let author = row.get_document("author").ok().and_then(|author| {
        Some(ProofAuthor {
            github_id: author.get_str("githubId").ok()?.to_owned(),
            login: author.get_str("login").ok()?.to_owned(),
        })
    });
    let text = |key| row.get_str(key).ok().map(str::to_owned);
    let pull_request_created_at = row
        .get_str("pullRequestCreatedAt")
        .ok()
        .and_then(|value| DateTime::parse_rfc3339_str(value).ok())
        .and_then(|time| time.try_to_rfc3339_string().ok());
    Some(AcceptedProofRow {
        id,
        record: ProofRecord {
            trureturing_revision: text("trureturingRevision"),
            verdict,
            proof_sha: proof_sha.to_owned(),
            run_id: text("runId"),
            run_attempt: Some(run_attempt),
            run_url: text("runUrl"),
            pull_request_number: text("pullRequestNumber"),
            pull_request_created_at,
            author,
            author_retry_at: None,
        },
    })
}

#[derive(Clone)]
pub(crate) struct ProjectionReceipt {
    pub(crate) id: ObjectId,
    pub(crate) repository_id: String,
    pub(crate) problem_id: Option<String>,
    pub(crate) record: ProofRecord,
    // Presence and BSON type matter for historical settlement.
    scope: Option<Bson>,
    installation_id: String,
    target_id: String,
    target_digest: String,
    baseline_sha: String,
}

impl ProjectionReceipt {
    pub(crate) fn read(row: &Document) -> Option<Self> {
        let AcceptedProofRow { id, record } = verified_row(row)?;
        let text = |key| row.get_str(key).ok().map(str::to_owned);
        Some(Self {
            id,
            record,
            repository_id: text("repositoryId")?,
            problem_id: text("problemId"),
            scope: row.get("problemId").cloned(),
            installation_id: text("installationId")?,
            target_id: text("targetId")?,
            target_digest: text("targetDigest")?,
            baseline_sha: text("baselineSha")?,
        })
    }

    pub(crate) fn author(&self) -> Option<&ProofAuthor> {
        self.record
            .author
            .as_ref()
            .filter(|author| decimal(&author.github_id) && !author.login.is_empty())
    }

    pub(crate) fn pull_request_number(&self) -> &str {
        self.record
            .pull_request_number
            .as_deref()
            .unwrap_or_default()
    }

    pub(crate) fn inscription(&self, repository: &url::Url) -> ProofInscription {
        AcceptedProofRow {
            id: self.id,
            record: self.record.clone(),
        }
        .into_inscription(repository)
    }

    pub(crate) fn login_order(&self) -> (u128, i64, std::cmp::Reverse<&str>) {
        (
            self.record
                .run_id
                .as_deref()
                .and_then(|s| s.parse().ok())
                .unwrap_or_default(),
            self.record.run_attempt.unwrap_or_default(),
            std::cmp::Reverse(self.author().map_or("", |author| &author.login)),
        )
    }
}

pub(crate) fn problem_projection(honors: bool) -> Document {
    let mut projection = doc! {
        "_id": 1, "problemId": 1, "repository.id": 1, "repository.installationId": 1,
        "repository.url": 1, "target.id": 1, "target.digest": 1, "target.baselineSha": 1,
        "proofDecision": 1, "acceptedSolution.proofId": 1, "acceptedSolution.mergeSha": 1,
    };
    if honors {
        projection.extend(doc! {
            "title": 1, "translations.en.title": 1, "translations.zh.title": 1,
            "tags.category": 1, "tags.key": 1,
        });
    }
    projection
}

pub(crate) fn projected_title<'a>(row: &'a Document, locale: &str) -> Option<&'a str> {
    row.get_document("translations")
        .and_then(|translations| translations.get_document(locale))
        .and_then(|translated| translated.get_str("title"))
        .ok()
}

pub(crate) fn projected_category(row: &Document) -> HonorCategory {
    if let Some(category) = row
        .get_str("honorCategory")
        .ok()
        .and_then(|category| serde_json::from_value(json!(category)).ok())
    {
        return category;
    }
    let mut proved = false;
    let mut open = false;
    if let Ok(tags) = row.get_array("tags") {
        for tag in tags.iter().filter_map(Bson::as_document) {
            if tag.get_str("category").ok() == Some("form") {
                match tag.get_str("key") {
                    Ok(crate::tags::PROVED_IN_SOURCE) => proved = true,
                    Ok("conjecture" | "open-question") => open = true,
                    _ => {}
                }
            }
        }
    }
    catalog_policy::honor_category(proved, open)
}

pub(crate) struct CatalogRow {
    pub(crate) problem: Document,
    pub(crate) decision: Option<ProofVerdict>,
    pub(crate) accepted: Option<Arc<ProjectionReceipt>>,
}

impl CatalogRow {
    pub(crate) fn problem_id(&self) -> &str {
        self.problem.get_str("problemId").unwrap_or_default()
    }

    pub(crate) fn repository(&self) -> Option<url::Url> {
        let text = self
            .problem
            .get_document("repository")
            .ok()?
            .get_str("url")
            .ok()?;
        problems::repository_url(text)
    }

    pub(crate) fn materialized_fields(&self) -> Option<Value> {
        let receipt = self.accepted.as_ref()?;
        let author = receipt.author()?;
        let Value::Object(mut fields) = serde_json::to_value(&receipt.record).ok()? else {
            return None;
        };
        fields.remove("author");
        fields.remove("authorRetryAt");
        fields.extend([
            ("githubId".into(), json!(author.github_id)),
            ("login".into(), json!(author.login)),
            ("receiptId".into(), json!(receipt.id.to_hex())),
            (
                "verifiedAt".into(),
                json!(receipt.id.timestamp().timestamp_millis()),
            ),
            ("repositoryId".into(), json!(receipt.repository_id)),
            ("repositoryUrl".into(), json!(self.repository()?.as_str())),
            ("installationId".into(), json!(receipt.installation_id)),
            ("targetId".into(), json!(receipt.target_id)),
            ("targetDigest".into(), json!(receipt.target_digest)),
            ("baselineSha".into(), json!(receipt.baseline_sha)),
            ("scoped".into(), json!(receipt.scope.is_some())),
            ("decision".into(), json!(self.decision?)),
            (
                "honorCategory".into(),
                json!(projected_category(&self.problem)),
            ),
            ("title".into(), json!(self.problem.get_str("title").ok())),
            (
                "titleEn".into(),
                json!(projected_title(&self.problem, "en")),
            ),
            (
                "titleZh".into(),
                json!(projected_title(&self.problem, "zh")),
            ),
        ]);
        Some(Value::Object(fields))
    }

    pub(crate) fn read_materialized(mut fields: Document) -> Option<Self> {
        let text = |key| fields.get_str(key).ok().map(str::to_owned);
        let problem_id = text("_id")?;
        let scope = fields.get_bool("scoped").ok()?.then(|| problem_id.clone());
        let receipt = ProjectionReceipt {
            id: ObjectId::parse_str(text("receiptId")?).ok()?,
            repository_id: text("repositoryId")?,
            problem_id: scope.clone(),
            scope: scope.map(Bson::String),
            installation_id: text("installationId")?,
            target_id: text("targetId")?,
            target_digest: text("targetDigest")?,
            baseline_sha: text("baselineSha")?,
            record: {
                let mut record: ProofRecord =
                    mongodb::bson::deserialize_from_document(fields.clone()).ok()?;
                record.author = Some(ProofAuthor {
                    github_id: text("githubId")?,
                    login: text("login")?,
                });
                record
            },
        };
        let decision = ProofVerdict::parse(fields.get_str("decision").ok()?)?;
        let mut problem = doc! {
            "problemId": problem_id, "repository": {"url": text("repositoryUrl")?},
            "honorCategory": text("honorCategory")?,
        };
        if let Some(title) = fields.remove("title") {
            problem.insert("title", title);
        }
        problem.insert(
            "translations",
            doc! {
                "en": {"title": fields.remove("titleEn").unwrap_or(Bson::Null)},
                "zh": {"title": fields.remove("titleZh").unwrap_or(Bson::Null)},
            },
        );
        Some(Self {
            problem,
            decision: Some(decision),
            accepted: Some(Arc::new(receipt)),
        })
    }
}

fn accepted_id(problem: &Document) -> Option<ObjectId> {
    problem
        .get_document("acceptedSolution")
        .ok()?
        .get_object_id("proofId")
        .ok()
}

pub(crate) fn receipt_matches(problem: &Document, receipt: &ProjectionReceipt) -> bool {
    let (Ok(repository), Ok(target), Ok(problem_id)) = (
        problem.get_document("repository"),
        problem.get_document("target"),
        problem.get_str("problemId"),
    ) else {
        return false;
    };
    repository.get_str("id").ok() == Some(receipt.repository_id.as_str())
        && repository.get_str("installationId").ok() == Some(receipt.installation_id.as_str())
        && target.get_str("id").ok() == Some(receipt.target_id.as_str())
        && target.get_str("digest").ok() == Some(receipt.target_digest.as_str())
        && target.get_str("baselineSha").ok() == Some(receipt.baseline_sha.as_str())
        && (receipt.scope.is_none() || receipt.problem_id.as_deref() == Some(problem_id))
}

pub(crate) async fn project_catalog(
    store: &store::Store,
    accepted_only: bool,
) -> Result<Vec<CatalogRow>> {
    let mut filter = problems::ready();
    if accepted_only {
        filter.insert("acceptedSolution.proofId", doc! {"$type": "objectId"});
    }
    project_problems(store, filter, accepted_only).await
}

pub(crate) async fn project_problem(store: &store::Store, id: &str) -> Result<Option<CatalogRow>> {
    let mut filter = problems::ready();
    filter.insert("problemId", id);
    Ok(project_problems(store, filter, true).await?.pop())
}

async fn project_problems(
    store: &store::Store,
    filter: Document,
    accepted_only: bool,
) -> Result<Vec<CatalogRow>> {
    let problems = flat_find(
        &store.problems_with_decisions(),
        filter,
        problem_projection(accepted_only),
    )
    .await?;
    resolve_catalog(store, problems, Vec::new()).await
}

pub(crate) async fn author_catalog(
    store: &store::Store,
    author: &str,
    stamp: Option<mongodb::bson::Timestamp>,
) -> Result<(Vec<Arc<ProjectionReceipt>>, Vec<CatalogRow>)> {
    let records = flat_find(
        &store.durable_collection(store::PROOF_RECORDS),
        doc! {"author.githubId": author},
        receipt_projection(),
    )
    .await?;
    let receipts: Vec<_> = records
        .iter()
        .filter_map(|row| {
            (row.get_document("author").ok()?.get_str("githubId").ok()? == author)
                .then(|| ProjectionReceipt::read(row))
                .flatten()
                .map(Arc::new)
        })
        .collect();
    if let Some(rows) = store
        .honors_projection
        .read(store, Some(author), stamp)
        .await
    {
        return Ok((receipts, rows));
    }
    if receipts.is_empty() {
        return Ok((receipts, Vec::new()));
    }
    let mut filter = problems::ready();
    filter.insert(
        "acceptedSolution.proofId",
        doc! {"$in": receipts.iter().map(|receipt| receipt.id).collect::<Vec<_>>()},
    );
    let problems = flat_find(
        &store.problems_with_decisions(),
        filter,
        problem_projection(true),
    )
    .await?;
    let author_rows = resolve_catalog(store, problems, receipts.clone()).await?;
    Ok((receipts, author_rows))
}

/// Resolve the selected decision separately from the accepted solution. When
/// a decision field is absent the oldest verified unscoped receipt wins.
async fn resolve_catalog(
    store: &store::Store,
    problems: Vec<Document>,
    known: Vec<Arc<ProjectionReceipt>>,
) -> Result<Vec<CatalogRow>> {
    use std::collections::{HashMap, HashSet};
    let records = store.durable_collection(store::PROOF_RECORDS);
    let mut receipts: HashMap<_, _> = known.into_iter().map(|row| (row.id, row)).collect();
    let mut ids = HashSet::new();
    for problem in &problems {
        ids.extend(
            [
                accepted_id(problem),
                problem.get_object_id("proofDecision").ok(),
            ]
            .into_iter()
            .flatten()
            .filter(|id| !receipts.contains_key(id)),
        );
    }
    if !ids.is_empty() {
        let rows = flat_find(
            &records,
            doc! {"_id": {"$in": ids.into_iter().collect::<Vec<_>>()}},
            receipt_projection(),
        )
        .await?;
        receipts.extend(
            rows.iter()
                .filter_map(ProjectionReceipt::read)
                .map(|row| (row.id, Arc::new(row))),
        );
    }
    let accepted_receipt = |problem: &Document| {
        receipts
            .get(&accepted_id(problem)?)
            .filter(|receipt| receipt_matches(problem, receipt))
    };
    let legacy_repos: HashSet<_> = problems
        .iter()
        .filter_map(|problem| {
            if problem.contains_key("proofDecision") {
                return None;
            }
            problem.get_document("repository").ok()?.get_str("id").ok()
        })
        .collect();
    let mut legacy: HashMap<String, Vec<ProjectionReceipt>> = HashMap::new();
    if !legacy_repos.is_empty() {
        let rows = flat_find(
            &records,
            doc! {"repositoryId": {"$in": legacy_repos.into_iter().collect::<Vec<_>>()},
            "problemId": {"$exists": false}},
            receipt_projection(),
        )
        .await?;
        for row in rows.iter().filter_map(ProjectionReceipt::read) {
            legacy
                .entry(row.repository_id.clone())
                .or_default()
                .push(row);
        }
        for receipts in legacy.values_mut() {
            receipts.sort_unstable_by_key(|receipt| receipt.id);
        }
    }
    Ok(problems
        .into_iter()
        .map(|problem| {
            let candidate = accepted_receipt(&problem);
            let decision = match problem.get("proofDecision") {
                Some(Bson::ObjectId(id)) => receipts
                    .get(id)
                    .map(Arc::as_ref)
                    .filter(|receipt| receipt_matches(&problem, receipt)),
                Some(_) => None,
                None => {
                    let legacy = problem
                        .get_document("repository")
                        .ok()
                        .and_then(|repository| repository.get_str("id").ok())
                        .and_then(|id| legacy.get(id))
                        .and_then(|rows| {
                            rows.iter()
                                .find(|receipt| receipt_matches(&problem, receipt))
                        });
                    legacy
                }
            }
            .map(|receipt| receipt.record.verdict);
            let mut row = CatalogRow {
                problem,
                decision,
                accepted: candidate.cloned(),
            };
            let valid = row.decision.is_some()
                && row.repository().is_some()
                && row
                    .accepted
                    .as_ref()
                    .is_some_and(|receipt| receipt.author().is_some())
                && row
                    .problem
                    .get_document("acceptedSolution")
                    .and_then(|ptr| ptr.get_str("mergeSha"))
                    .is_ok_and(|merge| merge.len() == 40 && sha(merge));
            if !valid {
                row.accepted = None;
            }
            row
        })
        .collect())
}
