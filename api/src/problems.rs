use super::*;
use crate::catalog_policy as policy;
use crate::proofs::{
    decision_verdict, proof_binding, registered_proofs, sha, with_accepted_solution,
    with_contribution_receipt, with_proof_decision, AcceptedProofRow, ProofCitation,
    ProofInscription, ProofRecord, ProofVerdict,
};
use crate::publishing::MAX_SUBJECT_BYTES;
use crate::snapshots::{GetSnapshot, PeriodicSnapshot, SnapshotSource};
use crate::tags::{system_key, system_tags, Tag, TagCategory};
use axum::extract::{Path, RawQuery};
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, Bson, DateTime, Document},
    options::{Collation, IndexOptions},
    Collection, IndexModel,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use tokio::sync::OnceCell;
use url::Url;
use utoipa::ToSchema;

#[path = "problems/overview.rs"]
pub(crate) mod overview_view;

const INVALID_QUERY: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_catalog_query");
const INVALID_RECORD: ApiError =
    ApiError(StatusCode::SERVICE_UNAVAILABLE, "catalog_data_unavailable");
pub(crate) const MAX_TIME: Duration = Duration::from_secs(3);
const PROOF_PAGE_SIZE: usize = 20;
const MAX_LEGACY_SUBJECT_CHARS: usize = 80;
// Eight percent-encoded legacy labels can take 7,680 bytes before keys and other filters.
const MAX_BROWSE_QUERY_BYTES: usize = 10 * 1024;
// MongoDB prefilter for stored identifiers. Rust uses problem_ids::valid at the boundary.
const PROBLEM_ID_PATTERN: &str = r"^L4H-[0-9]{8}-[0-9]{6}-[0-9A-F]{4}(?:[0-9A-F]{2}){0,6}-(?=[A-Za-z0-9-]*[A-Za-z])[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*\z";

/// Internal diagnostic attached to a failed catalog page's HTTP completion event.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CatalogFailure {
    pub stage: &'static str,
    pub kind: &'static str,
    pub code: Option<i32>,
    error: ApiError,
}

pub(crate) type CatalogResult<T> = std::result::Result<T, CatalogFailure>;

impl CatalogFailure {
    pub(crate) fn data(stage: &'static str, error: ApiError) -> Self {
        Self {
            stage,
            kind: error.1,
            code: None,
            error,
        }
    }

    pub(crate) fn mongo(stage: &'static str, error: mongodb::error::Error) -> Self {
        use mongodb::error::{ErrorKind, WriteFailure};
        let (kind, code) = match error.kind.as_ref() {
            ErrorKind::Command(c) => ("command", Some(c.code)),
            ErrorKind::Write(WriteFailure::WriteError(w)) => ("write", Some(w.code)),
            ErrorKind::Write(WriteFailure::WriteConcernError(w)) => ("write_concern", Some(w.code)),
            ErrorKind::ServerSelection { .. } => ("server_selection", None),
            ErrorKind::ConnectionPoolCleared { .. } => ("pool_cleared", None),
            ErrorKind::Io(_) => ("io", None),
            ErrorKind::Authentication { .. } => ("authentication", None),
            ErrorKind::InvalidResponse { .. } => ("invalid_response", None),
            ErrorKind::Bson(_) => ("bson", None),
            _ => ("driver", None),
        };
        Self {
            stage,
            kind,
            code,
            error: error.into(),
        }
    }
}

impl From<CatalogFailure> for ApiError {
    fn from(failure: CatalogFailure) -> Self {
        failure.error
    }
}

impl IntoResponse for CatalogFailure {
    fn into_response(self) -> Response {
        let mut response = self.error.into_response();
        if response.status().is_server_error() {
            response.extensions_mut().insert(self);
        }
        response
    }
}

#[derive(Default)]
pub struct PublicProblems {
    tags_prepared: OnceCell<()>,
    collection: OnceCell<Collection<Document>>,
}

impl PublicProblems {
    pub(crate) async fn collection(
        &self,
        store: &store::Store,
    ) -> CatalogResult<&Collection<Document>> {
        self.collection
            .get_or_try_init(|| async {
                let collection = store.db.collection_with_options(
                    "proofProblems",
                    mongodb::options::CollectionOptions::builder()
                        .read_concern(mongodb::options::ReadConcern::majority())
                        .build(),
                );
                collection
                    .create_index(
                        IndexModel::builder()
                            .keys(doc! { "stage": 1, "problemId": -1 })
                            .options(
                                IndexOptions::builder()
                                    .name("public_ready_problem_id_order".to_owned())
                                    .collation(catalog_collation())
                                    .build(),
                            )
                            .build(),
                    )
                    .await
                    .map_err(|e| CatalogFailure::mongo("catalog_index", e))?;
                Ok(collection)
            })
            .await
    }
    pub(crate) async fn tagged_collection(
        &self,
        store: &store::Store,
    ) -> CatalogResult<&Collection<Document>> {
        let collection = self.collection(store).await?;
        self.tags_prepared
            .get_or_try_init(|| store.migrate_problem_tags())
            .await?;
        Ok(collection)
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ProofStatus {
    #[default]
    Unproved,
    Proved,
    Disproved,
}

impl From<Option<ProofVerdict>> for ProofStatus {
    fn from(verdict: Option<ProofVerdict>) -> Self {
        match verdict {
            None => Self::Unproved,
            Some(ProofVerdict::Proved) => Self::Proved,
            Some(ProofVerdict::Disproved) => Self::Disproved,
        }
    }
}

struct Browse {
    locale: &'static str,
    query: String,
    tags: TagFilters,
    direction: policy::Direction,
    before: Option<String>,
    after: Option<String>,
    limit: usize,
}

pub(crate) fn problem_identifier_filter(value: &str) -> Option<Document> {
    crate::problem_ids::valid(value).then(|| doc! {"problemId": value})
}

pub(crate) fn catalog_collation() -> Collation {
    Collation::builder().locale("simple").build()
}

fn bounded(value: &str, max: usize) -> Result<&str> {
    let value = value.trim();
    if value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(INVALID_QUERY);
    }
    Ok(value)
}

fn params(raw: Option<&str>, max_bytes: usize) -> Result<url::form_urlencoded::Parse<'_>> {
    let raw = raw.unwrap_or_default();
    if raw.len() > max_bytes {
        return Err(INVALID_QUERY);
    }
    Ok(url::form_urlencoded::parse(raw.as_bytes()))
}

// Legacy URLs have one OR group across all categories. A typed URL has one
// OR group per category, and a problem must match every requested group.
#[derive(Default)]
struct TagFilters {
    groups: BTreeMap<Option<&'static str>, Vec<String>>,
    system: BTreeMap<TagCategory, Vec<String>>,
    aliases: std::collections::BTreeSet<TagCategory>,
}

fn editorial_category_names() -> Vec<&'static str> {
    TagCategory::ALL
        .into_iter()
        .filter(|c| c.is_editorial())
        .map(|c| c.as_str())
        .collect()
}

impl TagFilters {
    fn push(&mut self, param: &str, value: &str) -> Result<()> {
        let category = if param == "subject" {
            None
        } else {
            let alias = matches!(param, "status" | "background");
            let name = if alias {
                param
            } else {
                param.strip_prefix("tag.").ok_or(INVALID_QUERY)?
            };
            let category = TagCategory::ALL
                .into_iter()
                .find(|c| c.as_str() == name)
                .ok_or(INVALID_QUERY)?;
            if !category.is_editorial() {
                let all = category == TagCategory::Status && value == "all";
                let valid = all || system_key(category, value);
                let keys = self.system.entry(category).or_default();
                let action = policy::system_filter(policy::FilterState {
                    valid_key: valid,
                    legacy_alias_seen: self.aliases.contains(&category),
                    legacy_parameter: alias,
                    has_keys: !keys.is_empty(),
                    duplicate: keys.iter().any(|key| key == value),
                    selects_all: all,
                    already_all: keys.iter().any(|key| key == "all"),
                });
                match action {
                    policy::FilterAction::Reject => return Err(INVALID_QUERY),
                    policy::FilterAction::Keep => return Ok(()),
                    policy::FilterAction::Append => {}
                }
                if alias {
                    self.aliases.insert(category);
                }
                keys.push(value.to_owned());
                return Ok(());
            }
            Some(category.as_str())
        };
        let key = value.trim();
        let selected = self.groups.values().map(Vec::len).sum();
        if !policy::editorial_key(
            crate::tag_filter_budget::can_add(selected),
            key.len(),
            key.chars().count(),
            key.chars().any(char::is_control),
            MAX_SUBJECT_BYTES,
            MAX_LEGACY_SUBJECT_CHARS,
        ) {
            return Err(INVALID_QUERY);
        }
        self.groups
            .entry(category)
            .or_default()
            .push(key.to_owned());
        Ok(())
    }

    fn catalog_match(&self) -> Document {
        let clauses: Vec<_> = self
            .groups
            .iter()
            .map(|(category, keys)| {
                let mut tag_query = doc! {"key": {"$in": keys}};
                let mut alias_query = doc! {"alias": {"$in": keys}};
                if let Some(category) = category {
                    tag_query.insert("category", *category);
                    alias_query.insert("category", *category);
                } else {
                    let editorial = doc! {"$in":editorial_category_names()};
                    tag_query.insert("category", editorial.clone());
                    alias_query.insert("category", editorial);
                }
                doc! {"$or": [
                    {"tags": {"$elemMatch": tag_query}},
                    {"tagKeyAliases": {"$elemMatch": alias_query}}
                ]}
            })
            .collect();
        doc! {"$and": clauses}
    }

    fn option_priority(&self, option: &TagOption) -> bool {
        self.groups.iter().any(|(category, keys)| {
            category.is_none_or(|category| category == option.tag.category.as_str())
                && (keys.contains(&option.tag.key)
                    || option.aliases.iter().any(|alias| keys.contains(alias)))
        })
    }
}

impl Browse {
    fn parse(raw: Option<&str>) -> Result<Self> {
        let mut browse = Self {
            locale: &LOCALES.default_locale,
            query: String::new(),
            tags: TagFilters::default(),
            direction: policy::Direction::Initial,
            before: None,
            after: None,
            limit: 20,
        };
        let mut seen = std::collections::HashSet::new();
        for (key, value) in params(raw, MAX_BROWSE_QUERY_BYTES)? {
            if matches!(key.as_ref(), "subject" | "status" | "background")
                || key.starts_with("tag.")
            {
                browse.tags.push(&key, &value)?;
                continue;
            }
            if !seen.insert(key.clone().into_owned()) {
                return Err(INVALID_QUERY);
            }
            match key.as_ref() {
                "locale" => browse.locale = registered_locale(&value).ok_or(INVALID_QUERY)?,
                "q" => browse.query = bounded(&value, 120)?.to_owned(),
                "before" | "after" if crate::problem_ids::valid(&value) => {
                    let cursor = if key == "before" {
                        &mut browse.before
                    } else {
                        &mut browse.after
                    };
                    *cursor = Some(value.into_owned());
                }
                "limit" if value.len() <= 19 && value.bytes().all(|byte| byte.is_ascii_digit()) => {
                    browse.limit = value
                        .parse::<usize>()
                        .ok()
                        .filter(|n| (1..=50).contains(n))
                        .ok_or(INVALID_QUERY)?;
                }
                _ => return Err(INVALID_QUERY),
            }
        }
        browse.direction = policy::direction(browse.after.is_some(), browse.before.is_some())
            .ok_or(INVALID_QUERY)?;
        let has_new_group = browse
            .tags
            .system
            .keys()
            .any(|category| !browse.tags.aliases.contains(category));
        if policy::default_unproved(
            has_new_group,
            browse.tags.system.contains_key(&TagCategory::Status),
        ) {
            // Historical bare, tag-only and background= links defaulted to unresolved.
            browse.tags.push("status", "unproved")?;
        }
        Ok(browse)
    }

    fn filter(&self) -> Document {
        let mut filter = ready();
        if !self.tags.groups.is_empty() {
            filter.extend(self.tags.catalog_match());
            filter.insert("tagMigrationError", doc! {"$exists":false});
        }
        if let Some(keys) = self.tags.system.get(&TagCategory::Background) {
            let mut matches = vec![doc! {"references.role": {"$in":keys}}];
            if keys.iter().any(|key| key == "unknown") {
                let roles: Vec<_> = system_tags()
                    .filter(|tag| tag.category == TagCategory::Background && tag.key != "unknown")
                    .map(|tag| tag.key)
                    .collect();
                matches.push(doc! {"references.role": {"$nin":roles}});
            }
            // Keep this OR group independent of literal title searches and tag aliases.
            filter = doc! {"$and": [filter, {"$or":matches}]};
        }
        if !self.query.is_empty() {
            let pattern = doc! { "$regex": literal_regex(&self.query), "$options": "i" };
            let mut matches = vec![doc! { "title": &pattern }];
            for locale in display_locales(self.locale) {
                matches.push(doc! { format!("translations.{locale}.title"): &pattern });
            }
            if let Some(id) = problem_identifier_filter(&self.query) {
                matches.push(id);
            }
            filter.insert("$or", matches);
        }
        filter
    }
}

pub(crate) fn translated(locale: &str, field: &str, original: impl Into<Bson>) -> Bson {
    let paths: Vec<Bson> = display_locales(locale)
        .map(|code| {
            let path = format!("$translations.{code}.{field}");
            Bson::Document(doc! {"$cond": [{"$eq": [&path, ""]}, Bson::Null, &path]})
        })
        .chain(std::iter::once(original.into()))
        .collect();
    doc! {"$ifNull": paths}.into()
}

// A subject is an exact string value. Even keys containing dots or dollar signs are data.
fn subject_translation(locale: &str, key: &str) -> Document {
    let entries = format!("$translations.{locale}.subjects");
    doc! {"$let": {
        "vars": {"entry": {"$arrayElemAt": [{"$filter": {
            "input": entries, "as": "entry", "cond": {"$eq": ["$$entry.key", key]}
        }}, 0]}},
        "in": "$$entry.label"
    }}
}

pub(crate) fn translated_subjects(locale: &str) -> Document {
    let labels: Vec<Bson> = display_locales(locale)
        .map(|code| Bson::Document(subject_translation(code, "$$key")))
        .chain(std::iter::once(Bson::from("$$key")))
        .collect();
    doc! {"$map": {
        "input": {"$ifNull": ["$subjects", []]}, "as": "key", "in": {"$ifNull": labels}
    }}
}

fn literal_regex(value: &str) -> String {
    let mut escaped = String::new();
    for c in value.chars() {
        if r"\.^$|?*+()[]{}".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

// Keep publication and proof facts visible while an operator repairs historical metadata.
pub(crate) fn display_tag_fields() -> Document {
    doc! {"$set": {
        "tags": {"$cond": ["$tagMigrationError", [], "$tags"]},
        "subjects": {"$cond": ["$tagMigrationError", [], "$subjects"]}
    }}
}

pub(crate) fn ready() -> Document {
    doc! {"stage": "ready", "$jsonSchema": {
        "required": ["problemId"],
        "properties": {
            "problemId": {"bsonType": "string", "pattern": PROBLEM_ID_PATTERN, "maxLength": 100}
        }
    }}
}

#[derive(Clone, Default, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Literature {
    pub(crate) roles: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) open_as_of: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) contribution: Option<LiteratureContribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) origin: Option<LiteratureOrigin>,
}

impl Literature {
    pub(crate) fn append_tags(&self, tags: &mut Vec<Tag>, status: ProofStatus) {
        let status_key = match status {
            ProofStatus::Proved => "proved",
            ProofStatus::Disproved => "disproved",
            ProofStatus::Unproved => "unproved",
        };
        tags.retain(|tag| tag.category.is_editorial());
        tags.extend(system_tags().filter(|tag| {
            let category = match tag.category {
                TagCategory::Status => policy::SystemCategory::Status,
                TagCategory::Background => policy::SystemCategory::Background,
                TagCategory::Contribution => policy::SystemCategory::Contribution,
                _ => policy::SystemCategory::Editorial,
            };
            policy::show_system_tag(
                category,
                tag.key == status_key,
                self.roles.contains(&tag.key),
                self.roles.is_empty(),
                tag.key == "unknown",
                self.contribution
                    .as_ref()
                    .is_some_and(|c| c.kind == tag.key),
            )
        }));
    }
}

#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LiteratureOrigin {
    /// Proposers identified by the cited source, in credit order.
    pub(crate) proposers: Vec<String>,
    /// Year of the proposal as documented by the cited source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) year: Option<u16>,
    /// Year of the cited work. Display as the source year when the proposal year is unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_year: Option<u16>,
    /// Zero-based position in the problem detail's reference list.
    pub(crate) reference_index: usize,
}

#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LiteratureContribution {
    pub(crate) kind: String,
    pub(crate) explanation: String,
    pub(crate) proof_sha: String,
    /// Zero-based position in the problem detail's reference list.
    pub(crate) reference_index: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContributionReceipt {
    proof_sha: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LiteratureRow {
    #[serde(default)]
    references: Vec<publishing::Reference>,
    verified_contribution: Option<ContributionReceipt>,
}

impl LiteratureRow {
    pub(crate) fn public(&self, locale: &str) -> Literature {
        let verified = self
            .verified_contribution
            .as_ref()
            .map(|r| r.proof_sha.as_str());
        publishing::literature(&self.references, locale, verified)
    }
}

pub(crate) fn publication_time() -> Document {
    doc! {"$cond": [
        {"$eq": [{"$type": "$publishedAt"}, "date"]},
        {"$dateToString": {"date": "$publishedAt"}},
        null
    ]}
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SummaryRow {
    problem_id: String,
    title: String,
    published_at: Option<String>,
    #[serde(flatten)]
    subjects: Subjects,
    tags: Vec<Tag>,
    status: ProofStatus,
    repository: Option<Bson>,
    accepted_proof: Option<AcceptedProofRow>,
    #[serde(flatten)]
    literature: LiteratureRow,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ProblemSummary {
    /// Permanent, exact-case proposition identifier.
    problem_id: String,
    title: String,
    /// Time the publication record was frozen, in UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    published_at: Option<String>,
    #[serde(flatten)]
    subjects: Subjects,
    tags: Vec<Tag>,
    status: ProofStatus,
    literature: Literature,
    #[serde(skip_serializing_if = "Option::is_none")]
    inscription: Option<ProofInscription>,
}

fn inscription(
    status: ProofStatus,
    accepted_proof: Option<AcceptedProofRow>,
    repository: Option<&Url>,
) -> Option<ProofInscription> {
    if !policy::inscription_visible(
        !matches!(status, ProofStatus::Unproved),
        accepted_proof.is_some(),
        repository.is_some(),
    ) {
        return None;
    }
    accepted_proof
        .zip(repository)
        .map(|(proof, repository)| proof.into_inscription(repository))
}

impl ProblemSummary {
    fn from_row(mut row: SummaryRow, locale: &str) -> Result<Self> {
        let literature = row.literature.public(locale);
        literature.append_tags(&mut row.tags, row.status);
        let problem_id = public_problem_id(row.problem_id)?;
        let base = row
            .repository
            .as_ref()
            .and_then(Bson::as_document)
            .and_then(|repository| repository.get_str("url").ok())
            .and_then(repository_url);
        Ok(Self {
            problem_id,
            title: row.title,
            published_at: row.published_at,
            subjects: row.subjects,
            tags: row.tags,
            status: row.status,
            literature,
            inscription: inscription(row.status, row.accepted_proof, base.as_ref()),
        })
    }
}

pub(crate) fn public_problem_id(problem_id: String) -> Result<String> {
    crate::problem_ids::valid(&problem_id)
        .then_some(problem_id)
        .ok_or(INVALID_RECORD)
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ProblemPage {
    problems: Vec<ProblemSummary>,
    next_before: Option<String>,
    previous_after: Option<String>,
}

/// Browse published problems. The default view shows unproved problems.
#[utoipa::path(get, path = "/api/v1/problems", operation_id = "listProofProblems",
    params(
        ("locale" = Option<String>, Query, description = "Registered site language for display and translated title search. Defaults to English. Missing fields use English, then original text."),
        ("q" = Option<String>, Query, description = "Literal title substring or exact-case proposition identifier, up to 120 characters"),
        ("status" = Option<String>, Query, description = "unproved (default), proved, disproved, or all"),
        ("background" = Option<String>, Query, description = "Evidence role: written-proof, open-as-of, original-conjecture, prior-solution, or unknown for no recorded role. Combines with status and other filters."),
        ("subject" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Up to eight repeated stable subjectKeys, matched by union. Each key can be up to 192 UTF-8 bytes or 80 Unicode characters."),
        ("tag.status" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Lean result keys: unproved, proved, disproved. Use all alone to select every status."),
        ("tag.background" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Literature roles or unknown. Repeated keys in this category match any."),
        ("tag.contribution" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Verified contribution kinds. Repeated keys in this category match any."),
        ("tag.subject" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Repeated subject keys match any within this category. Every selected category must match (up to eight keys total)."),
        ("tag.source" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Repeated source keys match any within this category. Every selected category must match (up to eight keys total)."),
        ("tag.form" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Repeated form keys match any within this category. Every selected category must match (up to eight keys total)."),
        ("tag.collection" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Repeated collection keys match any within this category. Every selected category must match (up to eight keys total)."),
        ("before" = Option<String>, Query, description = "Canonical problemId for the next page. Use with the same filters"),
        ("after" = Option<String>, Query, description = "Canonical problemId for the previous page. Exclusive with before"),
        ("limit" = Option<u32>, Query, description = "Page size from 1 to 50, default 20")
    ),
    responses((status = 200, description = "Page of published problems matching the requested filters", body = ProblemPage), (status = 400, description = "Invalid catalog query"), (status = 503, description = "Catalog unavailable"))
)]
async fn list(State(app): State<App>, RawQuery(raw): RawQuery) -> CatalogResult<Json<ProblemPage>> {
    let browse = Browse::parse(raw.as_deref()).map_err(|e| CatalogFailure::data("query", e))?;
    let collection = app.public_problems.tagged_collection(&app.store).await?;
    let sort = if matches!(browse.direction, policy::Direction::Newer) {
        1
    } else {
        -1
    };
    let mut pipeline = vec![doc! { "$match": browse.filter() }];
    if let Some(cursor) = &browse.before {
        pipeline.push(doc! {"$match": {"problemId": {"$lt": cursor}}});
    }
    if let Some(cursor) = &browse.after {
        pipeline.push(doc! {"$match": {"problemId": {"$gt": cursor}}});
    }
    pipeline.push(doc! {"$sort": {"problemId": sort}});
    let limit = doc! {"$limit": browse.limit as i64 + 1};
    let statuses = browse
        .tags
        .system
        .get(&TagCategory::Status)
        .filter(|keys| !keys.iter().any(|key| key == "all"));
    let contributions = browse.tags.system.get(&TagCategory::Contribution);
    let plan = policy::evidence_filters(
        statuses.is_some(),
        statuses.is_some_and(|keys| keys.len() == 1 && keys[0] == "unproved"),
        contributions.is_some(),
    );
    if matches!(plan.limit_at, policy::LimitAt::Catalog) {
        pipeline.push(limit.clone());
    }
    if let Some(keys) = contributions {
        // Eliminate unrelated annotations before verifying receipts. The receipt
        // match below still decides whether the contribution may be exposed.
        pipeline.push(doc! {"$match":{"references.contribution.kind":{"$in":keys}}});
    }
    if let Some(verdicts) = statuses.filter(|keys| !keys.iter().any(|key| key == "unproved")) {
        // A settled problem needs a receipt of the requested kind in its repository.
        // The decision lookup below still verifies the exact target and selects the
        // authoritative receipt, including for problems predating proofDecision.
        pipeline.extend([
            doc! {"$lookup": {
                "from": store::PROOF_RECORDS,
                "localField": "repository.id", "foreignField": "repositoryId",
                "pipeline": [
                    {"$match": {"verdict": {"$in": verdicts}}},
                    {"$limit": 1}, {"$project": {"_id": 1}}
                ],
                "as": "candidateReceipt"
            }},
            doc! {"$match": {"candidateReceipt.0": {"$exists": true}}},
        ]);
    }
    pipeline.extend([
        with_proof_decision(),
        doc! {"$set": {"status": {"$ifNull": [decision_verdict(), "unproved"]}}},
    ]);
    if let Some(keys) = statuses {
        pipeline.push(doc! {"$match": {"status": {"$in":keys}}});
        if matches!(plan.limit_at, policy::LimitAt::Status) {
            pipeline.push(limit.clone());
        }
    }
    if plan.read_contribution {
        pipeline.push(with_contribution_receipt());
    }
    if let Some(keys) = contributions {
        pipeline.extend([
            doc! {"$match":{"contributionReceipt.kind":{"$in":keys}}},
            limit,
        ]);
    }
    pipeline.extend([
        with_accepted_solution(),
        display_tag_fields(),
        doc! {"$project": {
            "_id": 0, "problemId": 1, "title": translated(browse.locale, "title", "$title"),
            "publishedAt": publication_time(),
            "subjectKeys": {"$ifNull": ["$subjects", []]}, "subjects": translated_subjects(browse.locale), "tags": {"$ifNull": ["$tags", []]}, "status": 1,
            "references": 1, "verifiedContribution": {"$arrayElemAt": ["$contributionReceipt", 0]},
            "repository.url": 1, "acceptedProof": {"$arrayElemAt": ["$acceptedSolutionReceipt", 0]}
        }},
    ]);
    let mut rows: Vec<SummaryRow> = collection
        .aggregate(pipeline)
        .with_type()
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await
        .map_err(|e| CatalogFailure::mongo("aggregate", e))?
        .try_collect()
        .await
        .map_err(|e| CatalogFailure::mongo("read_cursor", e))?;
    let more = crate::pagination::retain_page(&mut rows, browse.limit).is_some();
    if matches!(browse.direction, policy::Direction::Newer) {
        rows.reverse();
    }
    let problems = rows
        .into_iter()
        .map(|row| ProblemSummary::from_row(row, browse.locale))
        .collect::<Result<Vec<_>>>()
        .map_err(|e| CatalogFailure::data("summary", e))?;
    let cursors = policy::page_cursors(&browse.direction, !problems.is_empty(), more);
    let next_before = problems
        .last()
        .filter(|_| cursors.older)
        .map(|problem| problem.problem_id.clone());
    let previous_after = problems
        .first()
        .filter(|_| cursors.newer)
        .map(|problem| problem.problem_id.clone());
    Ok(Json(ProblemPage {
        problems,
        next_before,
        previous_after,
    }))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OverviewRow {
    total_problems: u64,
    unproved_problems: u64,
    proved_problems: u64,
    disproved_problems: u64,
    discoverers: Vec<Option<String>>,
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct CatalogOverview {
    /// UTC time at which this successful read began.
    #[schema(format = DateTime)]
    updated_at: String,
    total_problems: u64,
    unproved_problems: u64,
    proved_problems: u64,
    disproved_problems: u64,
    inscribed_discoverers: u64,
}

async fn overview(
    State(app): State<App>,
    RawQuery(raw): RawQuery,
) -> Result<Json<CatalogOverview>> {
    if raw.is_some_and(|query| !query.is_empty()) {
        return Err(INVALID_QUERY);
    }
    app.catalog_overview.read().await.map(Json)
}

async fn catalog_overview(
    collection: &Collection<Document>,
    updated_at: String,
) -> Result<CatalogOverview> {
    let row = collection
        .aggregate([
            doc! {"$match": ready()},
            with_proof_decision(),
            with_accepted_solution(),
            doc! {"$project": {
                "_id": 0,
                "status": {"$ifNull": [decision_verdict(), "unproved"]},
                "discoverer": {"$cond": [
                    {"$gt": [{"$size": "$proofConclusion"}, 0]},
                    {"$ifNull": [{"$arrayElemAt": ["$acceptedSolutionReceipt.author.githubId", 0]}, Bson::Null]},
                    Bson::Null,
                ]}
            }},
            doc! {"$group": {
                "_id": Bson::Null,
                "totalProblems": {"$sum": 1},
                "unprovedProblems": {"$sum": {"$cond": [{"$eq": ["$status", "unproved"]}, 1, 0]}},
                "provedProblems": {"$sum": {"$cond": [{"$eq": ["$status", "proved"]}, 1, 0]}},
                "disprovedProblems": {"$sum": {"$cond": [{"$eq": ["$status", "disproved"]}, 1, 0]}},
                "discoverers": {"$addToSet": "$discoverer"}
            }},
        ])
        .with_type::<OverviewRow>()
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await?
        .try_next()
        .await?
        .unwrap_or_default();
    if !policy::overview_totals_consistent(
        row.total_problems,
        row.unproved_problems,
        row.proved_problems,
        row.disproved_problems,
    ) {
        return Err(INVALID_RECORD);
    }
    let inscribed_discoverers = row.discoverers.into_iter().flatten().count() as u64;
    Ok(CatalogOverview {
        updated_at,
        total_problems: row.total_problems,
        unproved_problems: row.unproved_problems,
        proved_problems: row.proved_problems,
        disproved_problems: row.disproved_problems,
        inscribed_discoverers,
    })
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Subjects {
    /// Display labels in the requested locale, in the same order as subjectKeys.
    subjects: Vec<String>,
    /// Stable original names to pass as subject filters in any language.
    subject_keys: Vec<String>,
}

#[derive(Deserialize)]
struct SubjectRow {
    #[serde(rename = "_id")]
    key: String,
    labels: HashMap<String, Option<String>>,
}

impl SubjectRow {
    fn label(&self, locale: &str) -> &str {
        display_locales(locale)
            .find_map(|code| self.labels.get(code).and_then(Option::as_deref))
            .unwrap_or(&self.key)
    }
}

async fn subjects(State(app): State<App>, RawQuery(raw): RawQuery) -> Result<Json<Subjects>> {
    let mut locale = None;
    let mut filters = TagFilters::default();
    for (key, value) in params(raw.as_deref(), MAX_BROWSE_QUERY_BYTES)? {
        match key.as_ref() {
            "locale" if locale.is_none() => {
                locale = Some(registered_locale(&value).ok_or(INVALID_QUERY)?)
            }
            "subject" => filters.push(&key, &value)?,
            _ => return Err(INVALID_QUERY),
        }
    }
    let selected = filters.groups.remove(&None).unwrap_or_default();
    let snapshot = app
        .catalog_taxonomy
        .ask(GetSnapshot)
        .await
        .map_err(|_| INVALID_RECORD)?;
    let locale = locale.unwrap_or(&LOCALES.default_locale);
    let mut rows: Vec<_> = snapshot.subjects.iter().collect();
    // The cached rows are already in simple collation key order.
    rows.sort_by_key(|row| !selected.contains(&row.key));
    let (subject_keys, subjects) = rows
        .into_iter()
        .take(100)
        .map(|row| (row.key.clone(), row.label(locale).to_owned()))
        .unzip();
    Ok(Json(Subjects {
        subject_keys,
        subjects,
    }))
}

async fn subject_rows(collection: &Collection<Document>) -> Result<Vec<SubjectRow>> {
    // Any ready problem can supply a label. Choose one deterministic label per locale.
    let mut group = doc! {"_id": "$subjects"};
    let mut labels = doc! {};
    for locale in &LOCALES.locales {
        let code = &locale.code;
        let field = format!("label_{code}");
        labels.insert(code, format!("${field}"));
        group.insert(field, doc! {"$max": subject_translation(code, "$subjects")});
    }
    let pipeline = [
        doc! {"$match": ready()},
        doc! {"$match":{"tagMigrationError":{"$exists":false}}},
        doc! {"$unwind": "$subjects"},
        doc! {"$match": {"subjects": {"$type": "string", "$ne": ""}}},
        doc! {"$group": group},
        doc! {"$project": {"labels": labels}},
    ];
    let mut rows: Vec<SubjectRow> = collection
        .aggregate(pipeline)
        .with_type()
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await?
        .try_collect()
        .await?;
    rows.sort_unstable_by(|a, b| a.key.as_str().cmp(b.key.as_str()));
    Ok(rows)
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
struct TagOption {
    #[serde(flatten)]
    tag: Tag,
    /// Historical keys in this request that resolve to this category and tag.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
}

#[derive(Serialize, ToSchema)]
struct TagOptions {
    tags: Vec<TagOption>,
}

async fn tags(State(app): State<App>, RawQuery(raw): RawQuery) -> Result<Json<TagOptions>> {
    let mut locale = None;
    let mut filters = TagFilters::default();
    for (key, value) in params(raw.as_deref(), MAX_BROWSE_QUERY_BYTES)? {
        match key.as_ref() {
            "locale" if locale.is_none() => {
                locale = Some(registered_locale(&value).ok_or(INVALID_QUERY)?)
            }
            _ => filters.push(&key, &value)?,
        }
    }
    let language = locale.unwrap_or(&LOCALES.default_locale);
    let snapshot = app
        .catalog_taxonomy
        .ask(GetSnapshot)
        .await
        .map_err(|_| INVALID_RECORD)?;
    let selected: HashSet<&str> = filters
        .groups
        .values()
        .flatten()
        .map(String::as_str)
        .collect();
    let system: Vec<_> = system_tags()
        .map(|tag| TagOption {
            tag,
            aliases: vec![],
        })
        .collect();
    let mut editorial: Vec<_> = snapshot.tags.iter().collect();
    editorial.sort_unstable_by_key(|row| {
        let tag = &row.option.tag;
        let label = match language {
            "en" => tag.en.as_str(),
            "zh" => tag.zh.as_str(),
            _ => "",
        };
        (
            !filters.option_priority(&row.option),
            !row.suggested.unwrap_or_default(),
            tag.category.as_str(),
            label,
            tag.key.as_str(),
        )
    });
    let mut tags: Vec<_> = editorial
        .into_iter()
        .take(policy::editorial_options_limit(system.len()))
        .map(|row| {
            let mut option = row.option.clone();
            option
                .aliases
                .retain(|alias| selected.contains(alias.as_str()));
            option
        })
        .collect();
    let (selected, rest): (Vec<_>, Vec<_>) = system.into_iter().partition(|option| {
        filters
            .system
            .get(&option.tag.category)
            .is_some_and(|keys| keys.contains(&option.tag.key))
    });
    tags.splice(0..0, selected);
    tags.extend(rest);
    Ok(Json(TagOptions { tags }))
}

#[derive(Deserialize)]
struct EditorialTagRow {
    #[serde(flatten)]
    option: TagOption,
    suggested: Option<bool>,
}

pub(super) struct Taxonomy {
    tags: Vec<EditorialTagRow>,
    subjects: Vec<SubjectRow>,
}

pub(super) type CatalogTaxonomyBoard = PeriodicSnapshot<TaxonomySource>;

pub(super) struct TaxonomySource(pub(super) Arc<store::Store>, pub(super) Arc<PublicProblems>);

impl SnapshotSource for TaxonomySource {
    type Snapshot = Arc<Taxonomy>;
    const UNAVAILABLE: ApiError = INVALID_RECORD;
    const TIMING_OPERATION: &'static str = "snapshot_taxonomy";

    async fn load(&self, _: DateTime) -> Result<Self::Snapshot> {
        let collection = self.1.tagged_collection(&self.0).await?;
        let (tags, subjects) =
            tokio::try_join!(editorial_tag_rows(collection), subject_rows(collection))?;
        Ok(Arc::new(Taxonomy { tags, subjects }))
    }
}

async fn editorial_tag_rows(collection: &Collection<Document>) -> Result<Vec<EditorialTagRow>> {
    let mut pipeline = vec![
        doc! {"$match": ready()},
        doc! {"$match":{"tagMigrationError":{"$exists":false}}},
        doc! {"$project": {"tags": 1, "tagKeyAliases": 1}},
        doc! {"$unwind": "$tags"},
        doc! {"$match":{"tags.category":{"$in":editorial_category_names()}}},
        // Include the standard editorial choice even when the catalog has no problems.
        doc! {"$unionWith": {"pipeline": [{"$documents": [{
            "tags": {"category": "form", "key": crate::tags::PROVED_IN_SOURCE,
                     "en": "Proved in the original source", "zh": "原文已证"},
            "suggested": true
        }]}]}},
    ];
    let aliases = doc! {"$map": {
        "input": {"$filter": {
            "input": {"$ifNull": ["$tagKeyAliases", []]}, "as": "a",
            "cond": {"$and": [
                {"$eq": ["$$a.category", "$tags.category"]},
                {"$eq": ["$$a.key", "$tags.key"]}
            ]}
        }},
        "as": "a", "in": "$$a.alias"
    }};
    pipeline.extend([
        doc! {"$group": {
            "_id": {"category": "$tags.category", "key": "$tags.key"},
            "en": {"$max": "$tags.en"}, "zh": {"$max": "$tags.zh"},
            "aliasSets": {"$addToSet": aliases},
            "suggested": {"$max": "$suggested"}
        }},
        doc! {"$set": {"aliases": {"$reduce": {"input": "$aliasSets", "initialValue": [],
            "in": {"$setUnion": ["$$value", "$$this"]}}}}},
        doc! {"$project": {"_id": 0, "category": "$_id.category", "key": "$_id.key", "en": 1, "zh": 1, "aliases": 1, "suggested": 1}},
    ]);
    let mut rows: Vec<EditorialTagRow> = collection
        .aggregate(pipeline)
        .with_type()
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await?
        .try_collect()
        .await?;
    for row in &mut rows {
        row.option.aliases.sort_unstable();
    }
    Ok(rows)
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reference {
    pub(crate) citation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) as_of: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) locator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepositoryRow {
    id: String,
    url: String,
    installation_id: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Repository {
    /// GitHub repository ID encoded as a decimal string.
    id: String,
    url: String,
    source_url: String,
    proof_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    contribution_url: Option<String>,
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Target {
    id: String,
    digest: String,
    baseline_sha: String,
    source_path: String,
    proof_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    contribution_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetailRow {
    problem_id: String,
    title: String,
    published_at: Option<String>,
    statement: String,
    source: String,
    assumptions: String,
    lean_statement: String,
    #[serde(flatten)]
    subjects: Subjects,
    tags: Vec<Tag>,
    #[serde(flatten)]
    literature: LiteratureRow,
    repository: RepositoryRow,
    target: Target,
    accepted_solution: Option<AcceptedSolutionReceipt>,
    verdict: Option<ProofVerdict>,
    accepted_proof: Option<AcceptedProofRow>,
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct AcceptedSolutionReceipt {
    github_id: String,
    login: String,
    pull_request_number: String,
    #[serde(
        default,
        deserialize_with = "crate::proofs::optional_pr_time",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(format = DateTime)]
    pull_request_created_at: Option<String>,
    merge_sha: String,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct AcceptedSolution {
    #[serde(flatten)]
    receipt: AcceptedSolutionReceipt,
    pull_request_url: String,
    merge_url: String,
}

impl AcceptedSolutionReceipt {
    fn public(self, repository: &Url) -> Result<AcceptedSolution> {
        Ok(AcceptedSolution {
            pull_request_url: github_link(repository, ["pull", &self.pull_request_number])?,
            merge_url: github_link(repository, ["commit", &self.merge_sha])?,
            receipt: self,
        })
    }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct PublicProof {
    proof_sha: String,
    commit_url: String,
    #[serde(flatten)]
    citation: ProofCitation,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ProblemDetail {
    problem_id: String,
    title: String,
    /// Time the publication record was frozen, in UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    published_at: Option<String>,
    status: ProofStatus,
    /// First solution accepted on the repository default branch, when the landing has been verified.
    accepted_solution: Option<AcceptedSolution>,
    statement: String,
    source: String,
    assumptions: String,
    lean_statement: String,
    #[serde(flatten)]
    subjects: Subjects,
    tags: Vec<Tag>,
    references: Vec<Reference>,
    literature: Literature,
    repository: Repository,
    target: Target,
    proofs: Vec<PublicProof>,
    next_proof_before: Option<String>,
    disproofs: Vec<PublicProof>,
    next_disproof_before: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inscription: Option<ProofInscription>,
}

fn external_url(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    policy::external_url(
        matches!(url.scheme(), "http" | "https"),
        url.host_str().is_some(),
        !url.username().is_empty(),
        url.password().is_some(),
    )
    .then_some(url)
}

// Stored GitHub repository links have an HTTPS origin and exactly two
// GitHub path segments. Apply this before grouping or truncating receipts.
pub(crate) fn valid_repository_url(field: &str) -> Document {
    doc! {"$regexMatch": {
        "input": {"$cond": [{"$eq": [{"$type": field}, "string"]}, field, ""]},
        "regex": r"\A(?i:https://github[.]com)(?::443)?/(?!\.{1,2}/)[A-Za-z0-9._-]+/(?!\.{1,2}(?:/|\z))[A-Za-z0-9._-]+/*\z"
    }}
}

pub(crate) fn repository_url(text: &str) -> Option<Url> {
    let mut base = external_url(text)?;
    if !policy::github_origin(
        base.origin().ascii_serialization() == "https://github.com",
        base.query().is_some(),
        base.fragment().is_some(),
    ) {
        return None;
    }
    let path = base.path().trim_end_matches('/');
    let mut parts = path.strip_prefix('/')?.split('/');
    if !parts.by_ref().take(2).all(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }) || path.matches('/').count() != 2
        || parts.next().is_some()
    {
        return None;
    }
    let path = path.to_owned();
    base.set_path(&path);
    Some(base)
}

pub(crate) fn github_link(
    root: &Url,
    parts: impl IntoIterator<Item = impl AsRef<str>>,
) -> Result<String> {
    let mut link = root.clone();
    {
        let mut path = link.path_segments_mut().map_err(|_| INVALID_RECORD)?;
        for part in parts {
            let part = part.as_ref();
            if !policy::path_segment(
                !part.is_empty(),
                matches!(part, "." | ".."),
                part.chars().any(char::is_control),
            ) {
                return Err(INVALID_RECORD);
            }
            path.push(part);
        }
    }
    Ok(link.into())
}

#[derive(Default)]
struct DetailQuery {
    locale: Option<&'static str>,
    proof: Option<String>,
    disproof: Option<String>,
}

fn detail_query(raw: Option<&str>) -> Result<DetailQuery> {
    let mut query = DetailQuery::default();
    for (key, value) in params(raw, 4096)? {
        let before = match key.as_ref() {
            "locale" if query.locale.is_none() => {
                query.locale = Some(registered_locale(&value).ok_or(INVALID_QUERY)?);
                continue;
            }
            "proofBefore" => &mut query.proof,
            "disproofBefore" => &mut query.disproof,
            _ => return Err(INVALID_QUERY),
        };
        if before.is_some() || !sha(&value) {
            return Err(INVALID_QUERY);
        }
        *before = Some(value.into_owned());
    }
    Ok(query)
}

#[derive(Default)]
struct EvidencePage {
    entries: Vec<PublicProof>,
    next_before: Option<String>,
}

async fn evidence_page(
    collection: &Collection<ProofRecord>,
    mut filter: Document,
    before: Option<String>,
    repository: &Url,
) -> Result<EvidencePage> {
    if let Some(before) = before {
        filter.insert("proofSha", doc! {"$lt": before});
    }
    let mut history: Vec<ProofRecord> = collection
        .find(filter)
        .projection(doc! {
            "_id": 0, "verdict": 1, "proofSha": 1, "trureturingRevision": 1, "runId": 1, "runAttempt": 1, "runUrl": 1, "pullRequestNumber": 1, "pullRequestCreatedAt": 1, "author": 1
        })
        .sort(doc! {"proofSha": -1})
        .limit(PROOF_PAGE_SIZE as i64 + 1)
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await?
        .try_collect()
        .await?;
    let next_before = crate::pagination::retain_page(&mut history, PROOF_PAGE_SIZE)
        .map(|last| history[last].proof_sha.clone());
    let entries = history
        .into_iter()
        .map(|record| {
            let proof = record.public(repository.as_str());
            PublicProof {
                commit_url: proof.proof_url,
                proof_sha: proof.proof_sha,
                citation: proof.citation,
            }
        })
        .collect();
    Ok(EvidencePage {
        entries,
        next_before,
    })
}

/// Read a published problem, its fixed conclusion and the verified receipts for its pinned target.
#[utoipa::path(get, path = "/api/v1/problems/{problemId}", operation_id = "getProofProblem",
    params(
        ("problemId" = String, Path, description = "Exact-case canonical proposition identifier"),
        ("locale" = Option<String>, Query, description = "Registered site language. Defaults to English. Missing fields use English, then original text."),
        ("proofBefore" = Option<String>, Query, description = "Cursor for the next page of verified proof commits"),
        ("disproofBefore" = Option<String>, Query, description = "Cursor for the next page of verified disproof commits")
    ),
    responses((status = 200, description = "Published problem details for the requested identifier", body = ProblemDetail), (status = 400, description = "Invalid detail query"), (status = 404, description = "No published problem for that identifier"), (status = 503, description = "Catalog unavailable"))
)]
async fn detail(
    State(app): State<App>,
    Path(value): Path<String>,
    RawQuery(raw): RawQuery,
) -> Result<Json<ProblemDetail>> {
    let mut filter = ready();
    filter.extend(problem_identifier_filter(&value).ok_or(MISSING)?);
    let query = detail_query(raw.as_deref())?;
    let locale = query.locale.unwrap_or(&LOCALES.default_locale);
    let collection = app.public_problems.tagged_collection(&app.store).await?;
    let mut row: DetailRow = collection
        .aggregate([
            doc! {"$match": filter},
            with_proof_decision(),
            with_contribution_receipt(),
            with_accepted_solution(),
            display_tag_fields(),
            doc! {"$project": {
                "_id": 0, "problemId": 1, "title": translated(locale, "title", "$title"),
                "publishedAt": publication_time(),
                "statement": translated(locale, "statement", doc! {"$ifNull": ["$frozen.statement", "$statement"]}),
                "source": translated(locale, "source", doc! {"$ifNull": ["$frozen.source", "$source"]}),
                "assumptions": translated(locale, "assumptions", doc! {"$ifNull": ["$frozen.assumptions", "$assumptions"]}),
                "leanStatement": {"$ifNull": ["$frozen.leanStatement", "$leanStatement"]},
                "subjectKeys": {"$ifNull": ["$subjects", []]}, "subjects": translated_subjects(locale), "tags": {"$ifNull": ["$tags", []]}, "references": 1,
                "repository.id": 1, "repository.url": 1, "repository.installationId": 1, "target": 1,
                "acceptedSolution": {"$arrayElemAt": [{"$map": {
                    "input": "$acceptedSolutionReceipt", "as": "receipt",
                    "in": {"githubId": "$$receipt.author.githubId", "login": "$$receipt.author.login",
                        "pullRequestNumber": "$$receipt.pullRequestNumber", "pullRequestCreatedAt": "$$receipt.pullRequestCreatedAt",
                        "mergeSha": "$acceptedSolution.mergeSha"}
                }}, 0]},
                "verdict": decision_verdict(),
                "acceptedProof": {"$arrayElemAt": ["$acceptedSolutionReceipt", 0]},
                "verifiedContribution": {"$arrayElemAt": ["$contributionReceipt", 0]}
            }},
        ])
        .with_type()
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await?
        .try_next()
        .await?
        .ok_or(MISSING)?;
    let base = repository_url(&row.repository.url).ok_or(INVALID_RECORD)?;
    if !sha(&row.target.baseline_sha) {
        return Err(INVALID_RECORD);
    }
    let pinned = |path: &str| {
        github_link(
            &base,
            ["blob", &row.target.baseline_sha]
                .into_iter()
                .chain(path.split('/')),
        )
    };
    let repository = Repository {
        id: row.repository.id.clone(),
        url: base.to_string(),
        source_url: pinned(&row.target.source_path)?,
        proof_url: pinned(&row.target.proof_path)?,
        contribution_url: row.target.contribution_url.as_ref().and_then(|stored| {
            let mut expected = base.join(&format!("{}/new/main", base.path())).ok()?;
            expected
                .query_pairs_mut()
                .append_pair("filename", &row.target.proof_path);
            (expected.as_str() == stored).then(|| stored.clone())
        }),
    };
    let (proofs, disproofs) = if row.verdict.is_some() {
        let evidence = app.store.proof_records().await?.clone_with_type();
        let binding = registered_proofs(
            proof_binding(
                row.repository
                    .installation_id
                    .as_deref()
                    .unwrap_or_default(),
                &row.repository.id,
                &row.target.id,
                &row.target.digest,
                &row.target.baseline_sha,
            ),
            &row.problem_id,
        );
        tokio::try_join!(
            evidence_page(
                &evidence,
                ProofVerdict::Proved.filter(binding.clone()),
                query.proof,
                &base
            ),
            evidence_page(
                &evidence,
                ProofVerdict::Disproved.filter(binding),
                query.disproof,
                &base
            ),
        )?
    } else {
        (EvidencePage::default(), EvidencePage::default())
    };
    let status = row.verdict.into();
    let literature = row.literature.public(locale);
    literature.append_tags(&mut row.tags, status);
    let references = row
        .literature
        .references
        .into_iter()
        .map(|reference| {
            let mut reference = reference.localized(locale);
            reference.url = reference
                .url
                .as_deref()
                .and_then(external_url)
                .map(Into::into);
            reference
        })
        .collect();
    let problem_id = public_problem_id(row.problem_id)?;
    Ok(Json(ProblemDetail {
        problem_id,
        title: row.title,
        published_at: row.published_at,
        status,
        accepted_solution: row
            .accepted_solution
            .map(|receipt| receipt.public(&base))
            .transpose()?,
        statement: row.statement,
        source: row.source,
        assumptions: row.assumptions,
        lean_statement: row.lean_statement,
        subjects: row.subjects,
        tags: row.tags,
        references,
        literature,
        repository,
        target: row.target,
        proofs: proofs.entries,
        next_proof_before: proofs.next_before,
        disproofs: disproofs.entries,
        next_disproof_before: disproofs.next_before,
        inscription: inscription(status, row.accepted_proof, Some(&base)),
    }))
}

#[derive(utoipa::OpenApi)]
#[openapi(
    paths(list, detail),
    components(schemas(
        CatalogOverview,
        ProofStatus,
        ProofVerdict,
        ProofInscription,
        ProblemPage,
        ProblemSummary,
        ProblemDetail,
        AcceptedSolution,
        AcceptedSolutionReceipt,
        Literature,
        LiteratureContribution,
        LiteratureOrigin,
        Reference,
        Repository,
        Target,
        PublicProof,
        Tag,
        TagCategory,
        TagOptions,
        TagOption,
        Subjects
    ))
)]
pub struct ProblemCatalog;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/problems", get(list))
        .route("/api/v1/problems/overview", get(overview))
        .route("/api/v1/problems/subjects", get(subjects))
        .route("/api/v1/problems/tags", get(tags))
        .route("/api/v1/problems/{problemId}", get(detail))
}
