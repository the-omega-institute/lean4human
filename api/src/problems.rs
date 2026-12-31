use super::*;
use crate::catalog_policy as policy;
use crate::proofs::{
    proof_binding, registered_proofs, sha, AcceptedProofRow, LibraryUse, ProofCitation,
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
#[path = "problems/public_evidence.rs"]
pub(crate) mod public_evidence;
pub(crate) mod solution_paper;

const INVALID_QUERY: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_catalog_query");
const INVALID_LIMIT: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_catalog_limit");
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
    // verus-boundary 2532e093f63e6dd5284c6e0fa12f9d1164383c086f3090d74151667d57158ba7 Attach the query stage and public API error code to the HTTP completion diagnostic.
    pub(crate) fn data(stage: &'static str, error: ApiError) -> Self {
        Self {
            stage,
            kind: error.1,
            code: None,
            error,
        }
    }

    // verus-boundary 06ce3ade6f02a504ab855bad5a8a987d62cd71f86947e3405e5ac23b54cb7219 Map MongoDB driver error variants and codes to the catalog completion diagnostic.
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
    // verus-boundary 5c3dfbfaea7517cd19b64fef736acd4a0f594d33eaf38d8575caf614d2dfc68e Extract the HTTP error from the richer internal diagnostic.
    fn from(failure: CatalogFailure) -> Self {
        failure.error
    }
}

impl IntoResponse for CatalogFailure {
    // verus-boundary a2355b7ffa40f4031640bf137061b85fd5c59def59f91cb2d142afaff20a49a7 Attach the server-error diagnostic to the Axum response extensions.
    fn into_response(self) -> Response {
        if self.error.1 == INVALID_LIMIT.1 {
            return (
                self.error.0,
                Json(json!({
                    "error": INVALID_QUERY.1, "parameter": "limit", "minimum": 1, "maximum": 50
                })),
            )
                .into_response();
        }
        let mut response = self.error.into_response();
        if response.status().is_server_error() {
            response.extensions_mut().insert(self);
        }
        response
    }
}

#[derive(Default)]
pub struct PublicProblems {
    paper_cache: solution_paper::Cache,
    pub(crate) receipts: crate::live::receipts::Changes,
    tags_prepared: OnceCell<()>,
    pub(super) evidence_prepared: OnceCell<()>,
    collection: OnceCell<Collection<Document>>,
}

impl PublicProblems {
    // verus-boundary 84a1141a01c815dc7c16822bf49aed2098c5a06e5e213eab41309c469ae9dbfe Wire the configured application storage into the catalog cache.
    pub(crate) fn with_files(files: Arc<crate::papers::files::Storage>) -> Self {
        Self {
            paper_cache: solution_paper::Cache::new(files),
            ..Self::default()
        }
    }

    // verus-boundary a7a16fa122b0530f0af65d23e072b606a55dbf6df86ed52000b7e2d8838ab77b Open the majority-read MongoDB collection and initialize its public catalog indexes.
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
                let indexes = [
                    ("public_ready_problem_id_order", doc! {"stage":1, "problemId":-1}),
                    ("public_hot_recent", doc! {"stage":1, "publicEvidence.status":1, "publishedAt":-1, "problemId":-1}),
                    ("public_status_problem_id_order", doc! {"stage":1, "publicEvidence.status":1, "problemId":-1}),
                    ("public_resolved_order", doc! {"stage":1, "resolvedAt":-1, "problemId":-1}),
                    ("public_tag_problem_id_order", doc! {"stage":1, "tags.key":1, "tags.category":1, "problemId":-1}),
                    ("public_alias_problem_id_order", doc! {"stage":1, "tagKeyAliases.alias":1, "tagKeyAliases.category":1, "problemId":-1}),
                ].map(|(name, keys)| IndexModel::builder()
                    .keys(keys)
                    .options(IndexOptions::builder().name(name.to_owned()).collation(catalog_collation()).build())
                    .build());
                collection
                    .create_indexes(indexes)
                    .await
                    .map_err(|e| CatalogFailure::mongo("catalog_index", e))?;
                Ok(collection)
            })
            .await
    }
    // verus-boundary e1b6095760d7da185556ad9672fcf24dcc054ab1c2e7d37d1936bee8e6dbd13d Wait for the MongoDB tag migration before exposing the indexed catalog handle.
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

    // verus-boundary e7cfee5ae0ec1093042b8171f598fb06385445e681a585322aae89ce91e7eaa1 Opens the catalog after reconciling older writers and recording completion; later replicas backfill missing evidence.
    pub(crate) async fn evidence_collection(
        &self,
        store: &store::Store,
    ) -> CatalogResult<&Collection<Document>> {
        let collection = self.tagged_collection(store).await?;
        self.evidence_prepared
            .get_or_try_init(|| async {
                // Written only by the direct-read release after its compatible writers
                // have replaced every earlier replica. An interrupted sweep has no receipt.
                let migrations = store.durable_collection("catalogSnapshots");
                let key = doc! {"_id":"public_evidence_read_v1"};
                if migrations
                    .find_one(key.clone())
                    .await
                    .map_err(|e| CatalogFailure::mongo("evidence_migration", e))?
                    .is_none()
                {
                    public_evidence::reconcile(store)
                        .await
                        .map_err(|e| CatalogFailure::data("evidence_reconcile", e))?;
                    migrations
                        .update_one(key, doc! {"$set":{"completed":true}})
                        .upsert(true)
                        .await
                        .map_err(|e| CatalogFailure::mongo("evidence_migration", e))?;
                } else {
                    public_evidence::backfill(store)
                        .await
                        .map_err(|e| CatalogFailure::data("evidence_backfill", e))?;
                }
                Ok::<(), CatalogFailure>(())
            })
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
    // verus-boundary 41638809e8281431944dbd9d541e317fdc41ef024f2536296f4f40e04c8ec489 Encode an optional proof verdict using the public catalog's three wire statuses.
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
    without_literature_solution: bool,
    solution_paper: Option<policy::SolutionPaperFilter>,
    tags: TagFilters,
    direction: policy::Direction,
    by_resolution: bool,
    cursor: Option<(Option<DateTime>, String)>,
    limit: usize,
}

// verus-boundary 7171d705c0dea02fc741fa90a50a2e60faf64048f26507530a1a26f9099d20ed Encode a validated proposition ID into a BSON filter for the catalog collection.
pub(crate) fn problem_identifier_filter(value: &str) -> Option<Document> {
    crate::problem_ids::valid(value).then(|| doc! {"problemId": value})
}

// verus-boundary 491b20b15350e53c4862da9000a93546d5d87f550f7b27a64c5800fddae6fbd0 Construct the MongoDB driver's simple collation options.
pub(crate) fn catalog_collation() -> Collation {
    Collation::builder().locale("simple").build()
}

// verus-boundary ad5eda55bb107089b9d7e7f0577a416540fa98b9a39f53ae56ab9f0a1d70522f Trim URL parameter text and apply query_text to its Unicode counts and control characters.
fn bounded(value: &str, max: usize) -> Result<&str> {
    let value = value.trim();
    if !policy::portal::query_text(
        value.chars().count(),
        max,
        value.chars().any(char::is_control),
    ) {
        return Err(INVALID_QUERY);
    }
    Ok(value)
}

// verus-boundary ea272f4b708e2a1103c6bdb26da8551863c4ee0e6bdf8f701cffc86d4e9024a0 Decode a bounded HTTP form query using the URL library.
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

// verus-boundary 8d7ddcce2e40774853bd1347704b1a81875a03e015ae922a79211fccd2c5e7ab Encode the categories accepted by is_editorial as names for MongoDB predicates.
fn editorial_category_names() -> Vec<&'static str> {
    TagCategory::ALL
        .into_iter()
        .filter(|c| c.is_editorial())
        .map(|c| c.as_str())
        .collect()
}

impl TagFilters {
    // verus-boundary e4ef93a209e4c89f07201276dfcbdb482110ffd3598ae880a179adf4b8c496d8 Decode category parameters into filter groups using system_filter and editorial_key.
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

    // verus-boundary 11da981c33b553dd758ff985561eeb931f54119762d28a6f5fa5b8b94743724c Encode selected tag groups and persisted aliases as a MongoDB element-match expression.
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

    // verus-boundary 8fd168e7138d4af45fdf94344aa5c1c70453e3e3e29250c6fa8e4943626eddaa Read the selected wire groups and apply prioritized_option to each tag and alias match.
    fn option_priority(&self, option: &TagOption) -> bool {
        self.groups.iter().any(|(category, keys)| {
            policy::portal::prioritized_option(
                category.is_none_or(|category| category == option.tag.category.as_str()),
                keys.contains(&option.tag.key),
                option.aliases.iter().any(|alias| keys.contains(alias)),
            )
        })
    }
}

// verus-boundary bafc5b890a18ccbec84bc1379951a9d53336ab693e007e09c57b912b905eeba6 Reads the validated search term from the same bounded form parser used by the catalog handler.
pub(super) fn catalog_search(raw: Option<&str>) -> bool {
    Browse::parse(raw).is_ok_and(|browse| !browse.query.is_empty())
}

impl Browse {
    // verus-boundary 9484b34a35437f333f018f99ef3983ce15eaeb972532d921247b5d18acdc68a2 Decode catalog cursors and paper filters and apply direction, page_limit, default_unproved and catalog_order_allowed.
    fn parse(raw: Option<&str>) -> Result<Self> {
        let mut browse = Self {
            locale: &LOCALES.default_locale,
            query: String::new(),
            without_literature_solution: false,
            solution_paper: None,
            tags: TagFilters::default(),
            direction: policy::Direction::Initial,
            by_resolution: false,
            cursor: None,
            limit: 20,
        };
        let mut seen = std::collections::HashSet::new();
        let mut cursor = None;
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
                "literatureSolution" if value == "unrecorded" => {
                    browse.without_literature_solution = true
                }
                "solutionPaper" => {
                    browse.solution_paper = Some(match value.as_ref() {
                        "available" => policy::SolutionPaperFilter::Available,
                        "doi" => policy::SolutionPaperFilter::Doi,
                        _ => return Err(INVALID_QUERY),
                    });
                }
                "q" => browse.query = bounded(&value, 120)?.to_owned(),
                "sort" if value == "resolved" => browse.by_resolution = true,
                "before" | "after" => cursor = Some(value.into_owned()),
                "limit" if value.len() <= 19 && value.bytes().all(|byte| byte.is_ascii_digit()) => {
                    browse.limit = value
                        .parse::<usize>()
                        .ok()
                        .filter(|n| policy::portal::page_limit(*n))
                        .ok_or(INVALID_LIMIT)?;
                }
                "limit" => return Err(INVALID_LIMIT),
                _ => return Err(INVALID_QUERY),
            }
        }
        browse.direction = policy::direction(seen.contains("after"), seen.contains("before"))
            .ok_or(INVALID_QUERY)?;
        if let Some(value) = cursor {
            let (at, id) = if browse.by_resolution {
                let (seconds, id) = value.split_once(':').ok_or(INVALID_QUERY)?;
                let seconds = seconds.parse::<u32>().map_err(|_| INVALID_QUERY)?;
                (Some(DateTime::from_millis(i64::from(seconds) * 1000)), id)
            } else {
                (None, value.as_str())
            };
            if !crate::problem_ids::valid(id) {
                return Err(INVALID_QUERY);
            }
            browse.cursor = Some((at, id.to_owned()));
        }
        let has_new_group = browse
            .tags
            .system
            .keys()
            .any(|category| !browse.tags.aliases.contains(category));
        if policy::default_unproved(
            has_new_group || browse.solution_paper.is_some(),
            browse.tags.system.contains_key(&TagCategory::Status),
        ) {
            // Historical bare, tag-only and background= links defaulted to unresolved.
            browse.tags.push("status", "unproved")?;
        }
        let statuses = browse.tags.system.get(&TagCategory::Status);
        if !policy::portal::catalog_order_allowed(
            browse.by_resolution,
            statuses.is_some_and(|keys| !keys.is_empty()),
            statuses.is_some_and(|keys| {
                keys.iter()
                    .any(|key| !matches!(key.as_str(), "proved" | "disproved"))
            }),
        ) {
            return Err(INVALID_QUERY);
        }
        Ok(browse)
    }

    // verus-boundary 2a292e3dbf4236cb54cbf7a9c8d79d89da0a7d7c703158666ecac9085c264c30 Encode paper candidates, excluded_solution_roles, selected tags, locale and literal search text as MongoDB predicates.
    fn filter(&self) -> Document {
        let mut filter = published_evidence();
        if self.solution_paper.is_some() {
            // Only narrow candidates here. Validate each release against its receipt before paging.
            filter.insert("solutionPaper.commit", doc! {"$type":"string"});
            filter.insert("publicEvidence.acceptedProof", doc! {"$type":"object"});
        }
        if let Some((proof, solution)) =
            policy::portal::excluded_solution_roles(self.without_literature_solution)
        {
            filter.insert("references.role", doc! {"$nin": [proof, solution]});
        }
        if let Some(keys) = self
            .tags
            .system
            .get(&TagCategory::Status)
            .filter(|keys| !keys.iter().any(|key| key == "all"))
        {
            filter.insert("publicEvidence.status", doc! {"$in":keys});
        }
        if let Some(keys) = self.tags.system.get(&TagCategory::Contribution) {
            filter.insert(
                "publicEvidence.verifiedContribution.kind",
                doc! {"$in":keys},
            );
        }
        if self.by_resolution {
            filter.insert("resolvedAt", doc! {"$type":"date"});
        }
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
        if let Some((at, id)) = &self.cursor {
            let op = if matches!(self.direction, policy::Direction::Newer) {
                "$gt"
            } else {
                "$lt"
            };
            let bound = match at {
                Some(time) => doc! {"$or":[
                    {"resolvedAt":{op:time}},
                    {"resolvedAt":time, "problemId":{op:id}}
                ]},
                None => doc! {"problemId": {op:id}},
            };
            filter = doc! {"$and":[filter, bound]};
        }
        filter
    }
}

// verus-boundary 909ecdebff367bc0093f4936bbb14d6e3549aee39d312d1754231eb6d2e157b0 Encode the registered language fallback chain as a BSON field expression.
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

// verus-boundary 0cd805e35e69076adbe2da7ee4f0a3a90312c64e4ae02fa03b7ebf01a8f37062 Projects localization candidates from MongoDB so the Rust validator can skip unreadable legacy values.
pub(crate) fn plain_candidates(locale: &str, field: &str, original: impl Into<Bson>) -> Bson {
    let mut fields: Vec<Bson> = display_locales(locale)
        .map(|code| Bson::String(format!("$translations.{code}.{field}")))
        .collect();
    match original.into() {
        Bson::Array(originals) => fields.extend(originals),
        original => fields.push(original),
    }
    Bson::Array(fields)
}

// verus-boundary 2ce329609cc94a674ef46cf65d1e548091f0462f1d4baab567060776c16502ce Select the first complete localized string accepted by the publication scanner.
pub(crate) fn plain_label(candidates: &[Option<String>], fallback: &str) -> String {
    candidates
        .iter()
        .flatten()
        .find_map(|s| publishing::readable_plain(s))
        .unwrap_or(fallback)
        .to_owned()
}

// verus-boundary db8d9cb4cbb944b1edc88a74894453e979b8ecb262cf3c7f4fa747bc2a36de3d Retain verified plain taxonomy labels and use a readable registered key when a legacy label contains mathematical notation.
pub(crate) fn public_tag(tag: &mut Tag) -> bool {
    if publishing::readable_plain(&tag.key).is_none() {
        return false;
    }
    if publishing::readable_plain(&tag.en).is_none() {
        tag.en = publishing::readable_plain(&tag.zh)
            .unwrap_or(&tag.key)
            .to_owned();
    }
    if publishing::readable_plain(&tag.zh).is_none() {
        tag.zh.clone_from(&tag.en);
    }
    true
}

// verus-boundary 8d8e4235885dec3a6af11af17d8af1b7a35c4a32a55f079bd67f1772ecd72e02 Select published catalog rows whose validated evidence has been written.
pub(crate) fn published_evidence() -> Document {
    doc! {"stage":"ready", "publicEvidence.version":{"$gt":0}}
}

// A subject is an exact string value. Even keys containing dots or dollar signs are data.
// verus-boundary 3dca72ac0126bc116ec99f3af7c4066708d0d0449556e02ecd2006583c2d44e6 Build the per-language subject label projection used by the MongoDB aggregation.
fn subject_translation(locale: &str, key: &str) -> Document {
    let entries = format!("$translations.{locale}.subjects");
    doc! {"$let": {
        "vars": {"entry": {"$arrayElemAt": [{"$filter": {
            "input": entries, "as": "entry", "cond": {"$eq": ["$$entry.key", key]}
        }}, 0]}},
        "in": "$$entry.label"
    }}
}

// verus-boundary 107f8706d4993589ec5dbeae17713f3f025742230613acec92c88971c18647f0 Encode a MongoDB map over stored keys with localized and original labels.
pub(crate) fn translated_subjects(locale: &str) -> Document {
    let labels: Vec<Bson> = display_locales(locale)
        .map(|code| Bson::Document(subject_translation(code, "$$key")))
        .chain(std::iter::once(Bson::from("$$key")))
        .collect();
    doc! {"$map": {
        "input": {"$ifNull": ["$subjects", []]}, "as": "key", "in": {"$ifNull": labels}
    }}
}

// verus-boundary dcf13888fa08a8ea24b8cfc6db77016c1dea7de4b3ebac97bbf945f4a4810588 Escape literal user text for the MongoDB regex syntax used by the title query.
pub(crate) fn literal_regex(value: &str) -> String {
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
// verus-boundary 54ef4a7260a7f1bc44da294c7765d75a30d7ffd3874f0c095013153e3ec4e917 Project displayable tags and subjects using the persisted migration status in BSON.
pub(crate) fn display_tag_fields() -> Document {
    doc! {"$set": {
        "tags": {"$cond": ["$tagMigrationError", [], "$tags"]},
        "subjects": {"$cond": ["$tagMigrationError", [], "$subjects"]}
    }}
}

// verus-boundary 42b6ab0c6ae214b6d4196333901e6b3fec215bb2719870c192940396f4e010ef Construct the MongoDB ready-stage and public proposition-ID schema filter.
pub(crate) fn ready() -> Document {
    doc! {"stage": "ready", "$jsonSchema": {
        "required": ["problemId"],
        "properties": {
            "problemId": {"bsonType": "string", "pattern": PROBLEM_ID_PATTERN, "maxLength": 100}
        }
    }}
}

#[derive(Clone, Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Literature {
    pub(crate) roles: Vec<String>,
    /// Original authors recorded for this target, independent of historical proposers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) original_authors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) open_as_of: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) contribution: Option<LiteratureContribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) origin: Option<LiteratureOrigin>,
}

impl Literature {
    // verus-boundary 5407f2149267c6c105b1402819308ca17f9864ce6ec32683e1325a85c6b08978 Filter older literature labels using the shared plain-text scanner while preserving reference positions and evidence identities.
    pub(crate) fn public_text(&mut self) {
        self.roles
            .retain(|role| publishing::readable_plain(role).is_some());
        self.open_as_of = self
            .open_as_of
            .take()
            .filter(|date| publishing::readable_plain(date).is_some());
        // A partial author list would misattribute a joint result.
        for names in std::iter::once(&mut self.original_authors)
            .chain(self.origin.as_mut().map(|origin| &mut origin.proposers))
        {
            names.retain(|name| !publishing::tool_author(name));
            if names
                .iter()
                .any(|name| publishing::readable_plain(name).is_none())
            {
                names.clear();
            }
        }
        self.origin = self.origin.take().filter(|origin| {
            crate::repository_policy::reference_origin(
                origin.proposers.len(),
                origin.year,
                origin.source_year,
            )
        });
        if let Some(claim) = &mut self.contribution {
            if publishing::readable_plain(&claim.explanation).is_none() {
                claim.explanation.clear();
            }
        }
    }

    // verus-boundary 028f97cfdf69f9c304154e9fe0b2455ff14fd1bec856d016d15e0b0edfa1a138 Attach public tag DTOs according to the verified show_system_tag decision.
    pub(crate) fn append_tags(&self, tags: &mut Vec<Tag>, status: ProofStatus) {
        let status_key = match status {
            ProofStatus::Proved => "proved",
            ProofStatus::Disproved => "disproved",
            ProofStatus::Unproved => "unproved",
        };
        tags.retain_mut(|tag| tag.category.is_editorial() && public_tag(tag));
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

#[derive(Clone, Deserialize, Serialize, ToSchema)]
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

#[derive(Clone, Deserialize, Serialize, ToSchema)]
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
    target_registration: Option<publishing::TargetRegistration>,
    verified_contribution: Option<ContributionReceipt>,
}

impl LiteratureRow {
    // verus-boundary f2c868e61e75773c9fee13178acfc016c341b424501aaf587bf67d1813d44f55 Pass deserialized source references and the verified receipt SHA to the publication adapter.
    pub(crate) fn public(&self, locale: &str) -> Literature {
        let verified = self
            .verified_contribution
            .as_ref()
            .map(|r| r.proof_sha.as_str());
        self.with_receipt(locale, verified)
    }

    // verus-boundary 7a2a8631ccf8817af671521c73a1323e4538f8f2f5ea74a55d024b61934c0d93 Pass frozen authors and the selected proof receipt to the localized reference projection.
    fn with_receipt(&self, locale: &str, verified: Option<&str>) -> Literature {
        let authors = self
            .target_registration
            .as_ref()
            .map(|r| r.authors.as_slice())
            .unwrap_or_default();
        publishing::literature(&self.references, authors, locale, verified)
    }
}

// verus-boundary cde13b44862655ff74839f259bc2948a36cc388844eef8efd58a56d874a85a38 Decode BSON references and pass them to the localized literature projection.
pub(crate) fn projected_literature(
    row: &Document,
    locale: &str,
    verified_sha: Option<&str>,
) -> Result<Literature> {
    let references: LiteratureRow =
        mongodb::bson::deserialize_from_document(row.clone()).map_err(|_| INVALID_RECORD)?;
    Ok(references.with_receipt(locale, verified_sha))
}

// verus-boundary 4791449f56aa1717666db3e5d952ad15e3acf2217f214d61322dc22eda4a0af9 Encode the publication timestamp conversion as a MongoDB aggregation expression.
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
    resolved_at: Option<DateTime>,
    title: Vec<Option<String>>,
    published_at: Option<String>,
    #[serde(flatten)]
    subjects: Subjects,
    tags: Vec<Tag>,
    status: ProofStatus,
    repository: Option<Bson>,
    accepted_proof: Option<AcceptedProofRow>,
    paper_evidence: Option<Document>,
    #[serde(skip)]
    solution_paper: Option<SolutionPaperSummary>,
    #[serde(flatten)]
    literature: LiteratureRow,
}

#[derive(Default, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct SolutionPaperSummary {
    /// Locally verified DOI for this exact release, when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    doi: Option<String>,
    /// Registry that verified this DOI, from the same publication receipt.
    #[serde(skip_serializing_if = "Option::is_none")]
    record_origin: Option<String>,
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
    /// Present when the accepted proof has a current downloadable solution paper.
    #[serde(skip_serializing_if = "Option::is_none")]
    solution_paper: Option<SolutionPaperSummary>,
}

// verus-boundary 68e0b4ccc2505394f6bcaf46d7473d43ba5cc33d5544acbe57271c98f7659cd4 Transform accepted proof fields into a GitHub-linked response after inscription_visible.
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
    // verus-boundary df6d0790d851f1cca5fed888429c85e374f6541940bebc5e1686f8fa0968f6a4 Decode the publication row, status, paper summary, localized fields and repository link for the catalog response.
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
            title: plain_label(&row.title, &problem_id),
            problem_id,
            published_at: row.published_at,
            subjects: row.subjects.public(),
            tags: row.tags,
            status: row.status,
            literature,
            inscription: inscription(row.status, row.accepted_proof, base.as_ref()),
            solution_paper: row.solution_paper,
        })
    }
}

// verus-boundary 7151358a860c774375f653f8c71ef3d50cec2f1f5ee94152d05cbc28dd907850 Map the canonical problem ID grammar result to the published HTTP value or invalid-record error.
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

// verus-boundary 430a9c4451e389d7bcbb954b83676ce0aad2eabd7c8b17c51046d2d644814ea1 Select the published evidence and localized fields in a single MongoDB find projection.
fn summary_projection(locale: &str) -> Document {
    doc! {
        "_id": 0, "problemId": 1, "title": plain_candidates(locale, "title", "$title"),
        "publishedAt": publication_time(),
        "resolvedAt": 1,
        "subjectKeys": {"$cond":["$tagMigrationError",[],{"$ifNull":["$subjects",[]]}]},
        "subjects": {"$cond":["$tagMigrationError",[],translated_subjects(locale)]},
        "tags": {"$cond":["$tagMigrationError",[],{"$ifNull":["$tags",[]]}]},
        "status": "$publicEvidence.status", "references": 1, "targetRegistration.authors": 1,
        "verifiedContribution": "$publicEvidence.verifiedContribution",
        "repository.url": 1, "acceptedProof": "$publicEvidence.acceptedProof"
    }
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
        ("literatureSolution" = Option<String>, Query, description = "Use unrecorded to exclude problems with a written-proof or prior-solution reference. Can be combined with source form, Lean status, search and cursors."),
        ("solutionPaper" = Option<String>, Query, description = "Use available for a current solution paper or doi for one with a locally verified version DOI. Includes all statuses unless explicitly filtered."),
        ("sort" = Option<String>, Query, description = "Use resolved with proved and/or disproved status to order by the deciding receipt timestamp, newest first. Pass page cursors unchanged."),
        ("tag.background" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Literature roles or unknown. Repeated keys in this category match any."),
        ("tag.contribution" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Verified contribution kinds. Repeated keys in this category match any."),
        ("tag.subject" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Repeated subject keys match any within this category. Every selected category must match (up to eight keys total)."),
        ("tag.source" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Repeated source keys match any within this category. Every selected category must match (up to eight keys total)."),
        ("tag.form" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Repeated form keys match any within this category. Every selected category must match (up to eight keys total)."),
        ("tag.collection" = Option<Vec<String>>, Query, style = Form, explode = true, description = "Repeated collection keys match any within this category. Every selected category must match (up to eight keys total)."),
        ("before" = Option<String>, Query, description = "Pass nextBefore from the previous response to read the next page with the same filters. A null nextBefore ends pagination."),
        ("after" = Option<String>, Query, description = "Pass previousAfter to read the previous page with the same filters. Use only when previousAfter is non-null and omit before."),
        ("limit" = Option<u32>, Query, minimum = 1, maximum = 50, description = "Page size from 1 to 50, default 20")
    ),
    responses((status = 200, description = "Page of published problems matching the requested filters", body = ProblemPage), (status = 400, description = "Invalid catalog query"), (status = 503, description = "Catalog unavailable"))
)]
// verus-boundary 4db624bbb911b9b9f64c80b1cf2e4609392299fd63b19636a44d6c11624b41cc Stream indexed MongoDB summaries, join release evidence by batch and apply solution_paper_matches before retain_page and page_cursors.
async fn list(State(app): State<App>, RawQuery(raw): RawQuery) -> CatalogResult<Json<ProblemPage>> {
    let browse = Browse::parse(raw.as_deref()).map_err(|e| CatalogFailure::data("query", e))?;
    let read = crate::telemetry::phase("problems", "read");
    let collection = app.public_problems.evidence_collection(&app.store).await?;
    let sort = if matches!(browse.direction, policy::Direction::Newer) {
        1
    } else {
        -1
    };
    let order = if browse.by_resolution {
        doc! {"resolvedAt":sort, "problemId":sort}
    } else {
        doc! {"problemId":sort}
    };
    // Reuse the verified receipt already projected for inscriptions. The source
    // acceptance must still name that exact receipt and merge.
    let mut projection = summary_projection(browse.locale);
    projection.insert("paperEvidence", doc! {"$cond":[{"$and":[
        {"$eq":[{"$type":"$solutionPaper.commit"},"string"]},
        {"$eq":["$acceptedSolution.proofId","$publicEvidence.acceptedProof._id"]},
        {"$eq":["$acceptedSolution.mergeSha","$publicEvidence.acceptedProof.mergeSha"]}
    ]},{
        "repository":{"id":"$repository.id","installationId":"$repository.installationId","url":"$repository.url"},
        "target":{"digest":"$target.digest"},
        "acceptedSolution":{"mergeSha":"$publicEvidence.acceptedProof.mergeSha"},
        "proof":"$publicEvidence.acceptedProof.proofSha",
        "solutionPaper":"$solutionPaper"
    },"$$REMOVE"]});
    // Unfiltered pages keep their indexed server limit. On filtered requests
    // stream bounded batches until one additional matching result proves more.
    const BATCH: u32 = 100;
    let deadline = tokio::time::Instant::now() + MAX_TIME;
    let mut cursor = collection
        .clone_with_type::<SummaryRow>()
        .find(browse.filter())
        .projection(projection)
        .sort(order)
        .limit(if browse.solution_paper.is_some() {
            0
        } else {
            browse.limit as i64 + 1
        })
        .batch_size(BATCH)
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await
        .map_err(|e| CatalogFailure::mongo("find", e))?
        .try_chunks(BATCH as usize);
    let mut rows = Vec::with_capacity(browse.limit + 1);
    while let Some(mut batch) = cursor
        .try_next()
        .await
        .map_err(|e| CatalogFailure::mongo("read_cursor", e.1))?
    {
        let papers: Vec<_> = batch
            .iter_mut()
            .filter_map(|row| {
                let paper =
                    solution_paper::current_paper(&row.problem_id, &row.paper_evidence.take()?)?;
                row.solution_paper = Some(SolutionPaperSummary::default());
                Some(paper)
            })
            .collect();
        if !papers.is_empty() {
            let dois =
                tokio::time::timeout_at(deadline, solution_paper::verified_dois(&app, &papers))
                    .await
                    .unwrap_or(Err(INVALID_RECORD));
            match dois {
                Ok(mut dois) => {
                    for row in &mut batch {
                        if let Some(published) = dois.remove(&row.problem_id) {
                            row.solution_paper = Some(published);
                        }
                    }
                }
                Err(error)
                    if matches!(
                        browse.solution_paper,
                        Some(policy::SolutionPaperFilter::Doi)
                    ) =>
                {
                    return Err(CatalogFailure::data("solution_paper_doi", error));
                }
                // Optional DOI failures must not hide independently verified PDFs.
                Err(_) => {}
            }
        }
        rows.extend(batch.into_iter().filter(|row| {
            policy::solution_paper_matches(
                browse.solution_paper,
                row.solution_paper.is_some(),
                row.solution_paper
                    .as_ref()
                    .is_some_and(|paper| paper.doi.is_some()),
            )
        }));
        if rows.len() > browse.limit {
            break;
        }
    }
    drop(read);
    let more = crate::pagination::retain_page(&mut rows, browse.limit).is_some();
    if matches!(browse.direction, policy::Direction::Newer) {
        rows.reverse();
    }
    let cursors = policy::page_cursors(&browse.direction, !rows.is_empty(), more);
    let cursor = |row: &SummaryRow| match row.resolved_at.filter(|_| browse.by_resolution) {
        Some(at) => format!("{}:{}", at.timestamp_millis() / 1000, row.problem_id),
        None => row.problem_id.clone(),
    };
    let next_before = rows.last().filter(|_| cursors.older).map(cursor);
    let previous_after = rows.first().filter(|_| cursors.newer).map(cursor);
    let problems = {
        let _enrich = crate::telemetry::phase("problems", "enrich");
        rows.into_iter()
            .map(|row| ProblemSummary::from_row(row, browse.locale))
            .collect::<Result<Vec<_>>>()
            .map_err(|e| CatalogFailure::data("summary", e))?
    };
    let _prepare = crate::telemetry::phase("problems", "prepare");
    Ok(Json(ProblemPage {
        problems,
        next_before,
        previous_after,
    }))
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
    /// Daily UTC reconstruction for the current public catalog, when dated evidence is complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    growth: Option<Vec<CatalogGrowthDay>>,
    #[serde(default, skip_serializing)]
    #[schema(ignore)]
    growth_basis: Option<String>,
}

impl CatalogOverview {
    // Keep the basis inside the replaced MongoDB subdocument. An older writer
    // replacing published will clear it, and neither public transport emits it.
    // verus-boundary d26a14bbb3e89310ad0710babaa9e0233d7e874106ecb2ef86d5301f0843a51f Encode the private resume digest only in the MongoDB publication subdocument.
    fn ledger_document(&self) -> Result<Document> {
        let mut doc = mongodb::bson::serialize_to_document(self).map_err(|_| INVALID_RECORD)?;
        if let Some(basis) = &self.growth_basis {
            doc.insert("growthBasis", basis);
        }
        Ok(doc)
    }
}

#[derive(Clone, Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct CatalogGrowthDay {
    #[schema(format = Date)]
    date: String,
    total_problems: u64,
    unproved_problems: u64,
    proved_problems: u64,
    disproved_problems: u64,
    published_problems: u64,
    first_solutions: u64,
}

// The scan walks the immutable _id index. Today's late arrivals are still
// mutable, so only contributions strictly before UTC midnight are bound.
// verus-boundary 3c82d07ddbfd264b24008800616d16979eb30cb1e6b7584b0c7b3293e5b19163 Stream dated BSON contributions and the last closed day through ring SHA-256.
fn growth_basis(
    rows: &[crate::proofs::CatalogRow],
    midnight: i64,
    closed: &[CatalogGrowthDay],
) -> Option<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::digest::{Context, SHA256};
    let mut hash = Context::new(&SHA256);
    hash.update(&midnight.to_be_bytes());
    hash.update(&(closed.len() as u64).to_be_bytes());
    for row in rows {
        let published = row
            .problem
            .get_datetime("publishedAt")
            .ok()?
            .timestamp_millis();
        if published >= midnight {
            continue;
        }
        let id = row.problem_id().as_bytes();
        hash.update(&(id.len() as u64).to_be_bytes());
        hash.update(id);
        hash.update(&published.to_be_bytes());
        match (row.decision, row.decided_at) {
            (Some(verdict), Some(at)) if at.timestamp_millis() < midnight => {
                hash.update(&[match verdict {
                    ProofVerdict::Proved => 1,
                    ProofVerdict::Disproved => 2,
                }]);
                hash.update(&at.timestamp_millis().to_be_bytes());
            }
            _ => hash.update(&[0]),
        }
        let accepted = row
            .accepted
            .as_ref()
            .map(|r| r.id.timestamp().timestamp_millis());
        hash.update(
            &accepted
                .filter(|at| *at < midnight)
                .unwrap_or(-1)
                .to_be_bytes(),
        );
    }
    if let Some(day) = closed.last() {
        hash.update(day.date.as_bytes());
        for count in [
            day.total_problems,
            day.unproved_problems,
            day.proved_problems,
            day.disproved_problems,
            day.published_problems,
            day.first_solutions,
        ] {
            hash.update(&count.to_be_bytes());
        }
    }
    Some(STANDARD.encode(hash.finish()))
}

// verus-boundary 1a2e37c3e2f4829278525259d9f463ad46e926733002da393959fc0bd817656c Read the published UTC cutoff and use growth_resume to select the verified prefix.
fn closed_growth(
    rows: &[crate::proofs::CatalogRow],
    previous: CatalogOverview,
    start: i64,
    cutoff: i64,
) -> Option<(Vec<CatalogGrowthDay>, Option<String>)> {
    let at = DateTime::parse_rfc3339_str(previous.updated_at)
        .ok()?
        .timestamp_millis();
    let (index, _) = policy::growth_bucket(start, cutoff, at, start)?;
    let mut days = previous.growth?;
    let basis = previous.growth_basis?;
    // Even after midnight the previous last day was only sampled up to at.
    days.pop()?;
    let midnight = start + index * 86_400_000;
    let (current, _) = policy::growth_bucket(start, cutoff, cutoff, start)?;
    let conserved = days.last().is_none_or(|day| {
        policy::overview_totals_consistent(
            day.total_problems,
            day.unproved_problems,
            day.proved_problems,
            day.disproved_problems,
        )
    });
    let same_day = policy::growth_resume(
        index,
        current,
        days.len(),
        growth_basis(rows, midnight, &days)? == basis,
        conserved,
    )?;
    Some((days, same_day.then_some(basis)))
}

// verus-boundary 3b4e5676024b46c676c5b1685aa310a6230da6d932b10814bff04521cf61f821 Parse the configured UTC calendar day in the nonnegative timestamp domain of growth_bucket.
fn growth_start(env: &crate::Settings) -> std::result::Result<time::Date, &'static str> {
    let raw = env
        .get("L4H_GROWTH_START")
        .map(String::as_str)
        .unwrap_or("2026-12-12");
    let date = time::Date::parse(raw, &time::format_description::well_known::Iso8601::DEFAULT)
        .map_err(|_| "invalid_growth_start")?;
    if date.to_string() != raw || date.year() < 1970 {
        return Err("invalid_growth_start");
    }
    Ok(date)
}

// verus-boundary 1fda27234432f12da0b85048244a515e8fd413d48386489d2d2c807d592ac10c Decode BSON dates into growth_bucket and emit growth_unproved for the refreshed suffix.
fn catalog_growth(
    first: time::Date,
    rows: &[crate::proofs::CatalogRow],
    updated_at: &str,
    previous: Option<CatalogOverview>,
) -> Option<(Vec<CatalogGrowthDay>, String, usize)> {
    let start = first.midnight().assume_utc().unix_timestamp() * 1000;
    let cutoff = DateTime::parse_rfc3339_str(updated_at)
        .ok()?
        .timestamp_millis();
    let bucket = |at: &DateTime, published: &DateTime| {
        let (index, daily) = policy::growth_bucket(
            start,
            cutoff,
            at.timestamp_millis(),
            published.timestamp_millis(),
        )?;
        Some((usize::try_from(index).ok()?, daily))
    };
    let (last, _) = policy::growth_bucket(start, cutoff, cutoff, start)?;
    let (mut days, reusable) = previous
        .and_then(|view| closed_growth(rows, view, start, cutoff))
        .unwrap_or_default();
    let from = days.len();
    let (mut total, mut proved, mut disproved) = days.last().map_or((0, 0, 0), |day| {
        (
            day.total_problems,
            day.proved_problems,
            day.disproved_problems,
        )
    });
    days.extend((from as i64..=last).map(|index| CatalogGrowthDay {
        date: (first + time::Duration::days(index)).to_string(),
        ..Default::default()
    }));
    for row in rows {
        let publication = row.problem.get_datetime("publishedAt").ok()?;
        let (published, daily) = bucket(publication, publication)?;
        if published >= from {
            days[published].total_problems += 1;
            days[published].published_problems += u64::from(daily);
        }
        if let Some(verdict) = row.decision {
            let (decided, _) = bucket(&row.decided_at?, publication)?;
            if decided >= from {
                match verdict {
                    ProofVerdict::Proved => days[decided].proved_problems += 1,
                    ProofVerdict::Disproved => days[decided].disproved_problems += 1,
                }
            }
        }
        if let Some(receipt) = &row.accepted {
            let (accepted, daily) = bucket(&receipt.id.timestamp(), publication)?;
            if accepted >= from {
                days[accepted].first_solutions += u64::from(daily);
            }
        }
    }
    for day in &mut days[from..] {
        total += day.total_problems;
        proved += day.proved_problems;
        disproved += day.disproved_problems;
        day.total_problems = total;
        day.proved_problems = proved;
        day.disproved_problems = disproved;
        day.unproved_problems = policy::growth_unproved(total, proved, disproved)?;
    }
    let basis = match reusable {
        Some(basis) => basis,
        None => growth_basis(rows, start + last * 86_400_000, &days[..days.len() - 1])?,
    };
    Some((days, basis, from))
}

// verus-boundary 8d49ab639f07f39399d21cfc599c7e1b5cc2f7248386320a144a9508d56f73b7 Read the durably published overview through the catalog ledger adapter.
async fn overview(
    State(app): State<App>,
    RawQuery(raw): RawQuery,
) -> Result<Json<CatalogOverview>> {
    if raw.is_some_and(|query| !query.is_empty()) {
        return Err(INVALID_QUERY);
    }
    app.catalog_overview.read().await.map(Json)
}

// verus-boundary 065bcbbece645e006039eb0bfd6c6a7c11492391fc92202f3e6d4d02b79274ca Read the complete MongoDB catalog and pass it to summarize_catalog.
pub(super) async fn catalog_overview(
    store: &store::Store,
    first: time::Date,
    updated_at: String,
    previous: Option<CatalogOverview>,
) -> Result<CatalogOverview> {
    let rows = crate::proofs::project_catalog(store, false).await?;
    summarize_catalog(first, rows, updated_at, previous)
}

// verus-boundary 06837bebf518c97663cc57e57da2291a84189202ed01d3f70bcfa7f99c411561 Encode aggregate receipt and author counts after overview_totals_consistent, retaining counts when the history is unavailable.
fn summarize_catalog(
    first: time::Date,
    rows: Vec<crate::proofs::CatalogRow>,
    updated_at: String,
    previous: Option<CatalogOverview>,
) -> Result<CatalogOverview> {
    let mut snapshot = CatalogOverview {
        growth: None,
        growth_basis: None,
        updated_at,
        total_problems: rows.len() as u64,
        unproved_problems: 0,
        proved_problems: 0,
        disproved_problems: 0,
        inscribed_discoverers: 0,
    };
    let mut discoverers = HashSet::new();
    for row in &rows {
        match row.decision {
            None => snapshot.unproved_problems += 1,
            Some(ProofVerdict::Proved) => snapshot.proved_problems += 1,
            Some(ProofVerdict::Disproved) => snapshot.disproved_problems += 1,
        }
        if let Some(id) = row
            .accepted
            .as_deref()
            .and_then(crate::proofs::ProjectionReceipt::author)
        {
            discoverers.insert(id.github_id.clone());
        }
    }
    if !policy::overview_totals_consistent(
        snapshot.total_problems,
        snapshot.unproved_problems,
        snapshot.proved_problems,
        snapshot.disproved_problems,
    ) {
        return Err(INVALID_RECORD);
    }
    snapshot.inscribed_discoverers = discoverers.len() as u64;
    let matches_counts = |day: &CatalogGrowthDay| {
        day.total_problems == snapshot.total_problems
            && day.unproved_problems == snapshot.unproved_problems
            && day.proved_problems == snapshot.proved_problems
            && day.disproved_problems == snapshot.disproved_problems
    };
    let reuse = previous.is_some();
    let mut growth = catalog_growth(first, &rows, &snapshot.updated_at, previous);
    if reuse
        && !growth
            .as_ref()
            .is_some_and(|(days, _, _)| days.last().is_some_and(matches_counts))
    {
        growth = catalog_growth(first, &rows, &snapshot.updated_at, None);
    }
    if let Some((days, basis, _)) = growth {
        snapshot.growth = Some(days);
        snapshot.growth_basis = Some(basis);
    }
    Ok(snapshot)
}

#[cfg(test)]
mod growth_tests {
    use super::*;
    use crate::proofs::CatalogRow;

    const END: &str = "2026-12-15T12:00:00Z";

    fn start() -> time::Date {
        growth_start(&crate::Settings::new()).unwrap()
    }

    #[test]
    fn changing_the_utc_start_rebuilds_once_then_reuses_closed_days() {
        let configured = |s: &str| {
            growth_start(&crate::Settings::from([(
                "L4H_GROWTH_START".into(),
                s.into(),
            )]))
        };
        assert_eq!(start().to_string(), "2026-12-12");
        for invalid in [
            "",
            "2026-02-29",
            "20261202",
            "1969-12-31",
            "2026-12-02T00:00:00Z",
        ] {
            assert_eq!(configured(invalid), Err("invalid_growth_start"));
        }
        let earlier = configured("2026-12-02").unwrap();
        let row = || published("2026-12-08T09:00:00Z");
        let old = summarize_catalog(start(), vec![row()], END.into(), None).unwrap();
        let (days, _, from) = catalog_growth(earlier, &[row()], END, Some(old.clone())).unwrap();
        assert_eq!(from, 0);
        assert_eq!(days[0].date, "2026-12-02");
        assert_eq!(days[0].total_problems, 0);
        assert_eq!(days[6].published_problems, 1);
        let fresh = summarize_catalog(earlier, vec![row()], END.into(), Some(old)).unwrap();
        let (_, _, from) = catalog_growth(earlier, &[row()], END, Some(fresh.clone())).unwrap();
        assert_eq!(from, days.len() - 1);
        let (later, _, from) = catalog_growth(start(), &[row()], END, Some(fresh)).unwrap();
        assert_eq!(from, 0);
        assert_eq!(later[0].total_problems, 1);
        assert_eq!(later[0].published_problems, 0);
    }

    fn at(raw: &str) -> DateTime {
        DateTime::parse_rfc3339_str(raw).unwrap()
    }

    fn published(raw: &str) -> CatalogRow {
        CatalogRow {
            problem: doc! { "publishedAt": at(raw) },
            decision: None,
            decided_at: None,
            accepted: None,
        }
    }

    fn inscribed(when: &str) -> CatalogRow {
        let mut solved = published("2026-12-12T23:59:59.999Z");
        solved.decision = Some(ProofVerdict::Proved);
        solved.decided_at = Some(at("2026-12-13T00:00:00Z"));
        let seconds = at(when).timestamp_millis() / 1000;
        solved.accepted = CatalogRow::read_materialized(doc! {
            "_id": "p", "scoped": true, "receiptId": format!("{seconds:08x}0000000000000000"),
            "repositoryId": "1", "installationId": "2", "repositoryUrl": "https://github.com/a/b",
            "targetId": "p", "targetDigest": "a".repeat(64), "baselineSha": "b".repeat(40),
            "proofSha": "c".repeat(40), "login": "solver", "githubId": "3",
            "honorCategory": "formalization", "otherSourceForm": false,
            "decision": "proved", "verdict": "proved",
        })
        .unwrap()
        .accepted;
        solved
    }

    #[test]
    fn opening_stock_midnight_decision_and_later_inscription() {
        let rebuild = || {
            let mut prior = published("2026-12-10T00:00:00Z");
            prior.decision = Some(ProofVerdict::Disproved);
            prior.decided_at = Some(at("2026-12-11T23:59:59Z"));
            let solved = inscribed(END);
            summarize_catalog(
                start(),
                vec![prior, solved, published(END)],
                END.into(),
                None,
            )
            .unwrap()
        };
        let summary = rebuild();
        let wire = serde_json::to_value(&summary).unwrap();
        assert_eq!(wire, serde_json::to_value(rebuild()).unwrap());
        assert_eq!(summary.inscribed_discoverers, 1);
        let days = summary.growth.unwrap();
        assert_eq!(days.len(), 4);
        for (day, (date, total, open, proved, new, solved)) in days.iter().zip([
            ("2026-12-12", 2, 1, 0, 1, 0),
            ("2026-12-13", 2, 0, 1, 0, 0),
            ("2026-12-14", 2, 0, 1, 0, 0),
            ("2026-12-15", 3, 1, 1, 1, 1),
        ]) {
            assert_eq!(
                serde_json::to_value(day).unwrap(),
                serde_json::json!({
                    "date": date, "totalProblems": total, "unprovedProblems": open,
                    "provedProblems": proved, "disprovedProblems": 1,
                    "publishedProblems": new, "firstSolutions": solved,
                })
            );
        }
        for key in [
            "totalProblems",
            "unprovedProblems",
            "provedProblems",
            "disprovedProblems",
        ] {
            assert_eq!(wire["growth"][3][key], wire[key]);
        }
    }

    #[test]
    fn same_day_refresh_computes_one_day_independent_of_history_length() {
        for (next, closed) in [
            ("2026-12-12T12:00:00Z", 0),
            ("2026-12-19T12:00:00Z", 7),
            ("2027-12-12T12:00:00Z", 365),
            ("2028-12-12T12:00:00Z", 731),
        ] {
            let previous = summarize_catalog(start(), vec![], next.into(), None).unwrap();
            let (days, _, from) = catalog_growth(start(), &[], next, Some(previous)).unwrap();
            assert_eq!(from..days.len(), closed..closed + 1);
        }
    }

    #[test]
    fn moving_closed_inscription_or_changing_verdict_rebuilds() {
        let original = || inscribed("2026-12-13T12:00:00Z");
        let previous = summarize_catalog(start(), vec![original()], END.into(), None).unwrap();
        let moved = inscribed("2026-12-14T12:00:00Z");
        let (days, _, from) =
            catalog_growth(start(), &[moved], END, Some(previous.clone())).unwrap();
        assert_eq!(
            (from, days[1].first_solutions, days[2].first_solutions),
            (0, 0, 1)
        );
        let mut corrected = original();
        corrected.decision = Some(ProofVerdict::Disproved);
        let (days, _, from) = catalog_growth(start(), &[corrected], END, Some(previous)).unwrap();
        assert_eq!(
            (from, days[1].proved_problems, days[1].disproved_problems),
            (0, 0, 1)
        );
    }

    #[test]
    fn same_day_refresh_reuses_closed_history_from_mongo_only() {
        let row = || published("2026-12-12T10:00:00Z");
        let previous = summarize_catalog(start(), vec![row()], END.into(), None).unwrap();
        let stored = previous.ledger_document().unwrap();
        assert!(stored.contains_key("growthBasis"));
        let restored: CatalogOverview = mongodb::bson::deserialize_from_document(stored).unwrap();
        let public = serde_json::to_value(&restored).unwrap();
        assert!(public.get("growthBasis").is_none());
        // A record arrives after the previous read with a time before that read.
        let rows = [row(), published("2026-12-15T00:00:00Z")];
        let next = "2026-12-15T13:01:00Z";
        let (days, _, from) = catalog_growth(start(), &rows, next, Some(restored)).unwrap();
        assert_eq!(from..days.len(), 3..4);
        assert_eq!(
            serde_json::to_value(&days[..from]).unwrap(),
            serde_json::Value::Array(public["growth"].as_array().unwrap()[..3].to_vec())
        );
        assert_eq!((days[3].total_problems, days[3].published_problems), (2, 1));
        let older_writer = serde_json::from_value(public).unwrap();
        assert_eq!(
            catalog_growth(start(), &rows, next, Some(older_writer))
                .unwrap()
                .2,
            0
        );
    }

    #[test]
    fn midnight_refresh_closes_last_sample_and_fills_missing_dates() {
        let row = || published("2026-12-12T12:00:00Z");
        let previous =
            summarize_catalog(start(), vec![row()], "2026-12-13T23:50:00Z".into(), None).unwrap();
        let mut solved = row();
        solved.decision = Some(ProofVerdict::Proved);
        solved.decided_at = Some(at("2026-12-13T23:59:59Z"));
        let rows = [
            solved,
            published("2026-12-13T23:55:00Z"),
            published("2026-12-16T00:00:00Z"),
        ];
        let now = "2026-12-16T00:01:00Z";
        let (days, _, from) = catalog_growth(start(), &rows, now, Some(previous)).unwrap();
        assert_eq!(from..days.len(), 1..5);
        assert_eq!(days[1].date, "2026-12-13");
        assert_eq!(
            (days[1].published_problems, days[1].proved_problems),
            (1, 1)
        );
        for day in &days[2..4] {
            assert_eq!(
                (
                    day.total_problems,
                    day.published_problems,
                    day.unproved_problems
                ),
                (2, 0, 1)
            );
        }
        assert_eq!(days[4].total_problems, 3);
        let (full, _, start) = catalog_growth(start(), &rows, now, None).unwrap();
        assert_eq!(start, 0);
        assert_eq!(
            serde_json::to_value(days).unwrap(),
            serde_json::to_value(full).unwrap()
        );
    }

    #[test]
    fn changed_evidence_or_inconsistent_history_rebuilds_from_the_start() {
        let row = || published("2026-12-12T12:00:00Z");
        let previous = summarize_catalog(start(), vec![row()], END.into(), None).unwrap();
        let moved = [published("2026-12-13T00:00:00Z")];
        let (days, _, from) = catalog_growth(start(), &moved, END, Some(previous.clone())).unwrap();
        assert_eq!(
            (from, days[0].total_problems, days[1].total_problems),
            (0, 0, 1)
        );
        let (days, _, from) = catalog_growth(start(), &[], END, Some(previous.clone())).unwrap();
        assert_eq!((from, days[0].total_problems), (0, 0));
        let mut corrupt = previous;
        corrupt.growth.as_mut().unwrap()[2].proved_problems = 1;
        let (days, _, from) = catalog_growth(start(), &[row()], END, Some(corrupt)).unwrap();
        assert_eq!((from, days[2].proved_problems), (0, 0));
    }

    #[test]
    fn object_id_can_only_date_a_verdict_to_the_second() {
        let mut row = published("2026-12-12T00:00:00.999Z");
        row.decision = Some(ProofVerdict::Proved);
        row.decided_at = Some(at("2026-12-12T00:00:00Z"));
        let (days, _, _) = catalog_growth(start(), &[row], END, None).unwrap();
        assert_eq!(days[0].proved_problems, 1);
        assert_eq!(days[0].first_solutions, 0);
    }

    #[test]
    fn unavailable_dates_preserve_counts_and_old_publications() {
        let mut missing = published(END);
        missing.problem.remove("publishedAt");
        for (mut row, decision_time) in [
            (missing, Some(at(END))),
            (published("2026-12-15T12:00:00.001Z"), Some(at(END))),
            (published(END), None),
            (published(END), Some(at("2026-12-14T23:59:59Z"))),
            (published(END), Some(at("2026-12-15T12:00:01Z"))),
        ] {
            row.decision = Some(ProofVerdict::Proved);
            row.decided_at = decision_time;
            let snapshot = summarize_catalog(start(), vec![row], END.into(), None).unwrap();
            let doc = mongodb::bson::serialize_to_document(&snapshot).unwrap();
            assert!(!doc.contains_key("growth"));
            let old: CatalogOverview = mongodb::bson::deserialize_from_document(doc).unwrap();
            assert_eq!((old.total_problems, old.proved_problems), (1, 1));
            assert!(serde_json::to_value(old).unwrap().get("growth").is_none());
        }
        assert!(catalog_growth(start(), &[], "2026-12-11T23:59:59.999Z", None).is_none());
        let (empty, _, _) = catalog_growth(start(), &[], "2026-12-12T00:00:00Z", None).unwrap();
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].total_problems, 0);
    }
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Subjects {
    /// Display labels in the requested locale, in the same order as subjectKeys.
    subjects: Vec<String>,
    /// Stable original names to pass as subject filters in any language.
    subject_keys: Vec<String>,
}

impl Subjects {
    // verus-boundary 156da88fbe7c3b714345abf9c6e78b534f5ae5d84a6953dfdad5b2791e263b3d Keep each readable subject attached to its filter key and use that key if its legacy label contains a formula.
    pub(crate) fn public(self) -> Self {
        let (subject_keys, subjects) = self
            .subject_keys
            .into_iter()
            .zip(self.subjects)
            .filter_map(|(key, label)| {
                let label = publishing::readable_plain(&label)
                    .or_else(|| publishing::readable_plain(&key))?
                    .to_owned();
                Some((key, label))
            })
            .unzip();
        Self {
            subject_keys,
            subjects,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct SubjectRow {
    #[serde(rename = "_id")]
    key: String,
    labels: HashMap<String, Option<String>>,
    count: u64,
}

impl SubjectRow {
    // verus-boundary 9cd115503f9bbd69ff73e5fdb1996ada7b6648c91fe4a37474256061afe853af Read localized labels from the MongoDB projection using display_locales fallback order.
    fn label(&self, locale: &str) -> Option<&str> {
        display_locales(locale)
            .find_map(|code| {
                self.labels
                    .get(code)
                    .and_then(Option::as_deref)
                    .and_then(publishing::readable_plain)
            })
            .or_else(|| publishing::readable_plain(&self.key))
    }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct SubjectOptions {
    #[serde(flatten)]
    labels: Subjects,
    /// Distinct ready problems per subject, in the same order as subjectKeys.
    problem_counts: Vec<u64>,
}

// verus-boundary 5a545da51643db568e4ce58fd075880c640925d1eddda2f438c433203abeb0f0 Rank ready subject options by selection and count before applying the API limit.
async fn subjects(State(app): State<App>, RawQuery(raw): RawQuery) -> Result<Json<SubjectOptions>> {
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
    rows.sort_unstable_by_key(|row| {
        (
            !selected.contains(&row.key),
            std::cmp::Reverse(row.count),
            row.key.as_str(),
        )
    });
    let ((subject_keys, subjects), problem_counts) = rows
        .into_iter()
        .filter_map(|row| {
            row.label(locale)
                .map(|label| ((row.key.clone(), label.to_owned()), row.count))
        })
        .take(100)
        .unzip();
    Ok(Json(SubjectOptions {
        labels: Subjects {
            subject_keys,
            subjects,
        },
        problem_counts,
    }))
}

// verus-boundary cedd581ccf83a5d2dbd7da6bd31f0e4908c1f5c499124d557ea16015239cba4c Execute the MongoDB aggregation for localized subject keys and labels.
async fn subject_rows(collection: &Collection<Document>) -> Result<Vec<SubjectRow>> {
    // Any ready problem can supply a label. Choose one deterministic label per locale.
    let mut per_problem = doc! {"_id": {"problem": "$_id", "key": "$subjects"}};
    let mut group = doc! {"_id": "$_id.key", "count": {"$sum": 1_i64}};
    let mut labels = doc! {};
    for locale in &LOCALES.locales {
        let code = &locale.code;
        let field = format!("label_{code}");
        labels.insert(code, format!("${field}"));
        per_problem.insert(
            &field,
            doc! {"$max": subject_translation(code, "$subjects")},
        );
        group.insert(field.clone(), doc! {"$max": format!("${field}")});
    }
    let pipeline = [
        doc! {"$match": ready()},
        doc! {"$match":{"tagMigrationError":{"$exists":false}}},
        doc! {"$unwind": "$subjects"},
        doc! {"$match": {"subjects": {"$type": "string", "$ne": ""}}},
        doc! {"$group": per_problem},
        doc! {"$group": group},
        doc! {"$project": {"labels": labels, "count": 1}},
    ];
    Ok(collection
        .aggregate(pipeline)
        .with_type()
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await?
        .try_collect()
        .await?)
}

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct TagOption {
    #[serde(flatten)]
    #[schema(schema_with = tag_option_fields)]
    tag: Tag,
    /// Historical keys in this request that resolve to this category and tag.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    aliases: Vec<String>,
    /// Distinct ready problems carrying this editorial tag. System tags omit this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false)]
    problem_count: Option<u64>,
}

// verus-boundary 467052e36c14be215be7ce1fdf85bdf2c378c00cf6d9bd83fa05b6e90031e507 Reuse the Tag fields in the flat OpenAPI option, allowing its aliases and count alongside them.
fn tag_option_fields() -> utoipa::openapi::RefOr<utoipa::openapi::schema::Schema> {
    use utoipa::{openapi::schema::Schema, openapi::RefOr, PartialSchema};

    let mut schema = Tag::schema();
    if let RefOr::T(Schema::Object(tag)) = &mut schema {
        tag.additional_properties = None;
    }
    schema
}

#[derive(Serialize, ToSchema)]
struct TagOptions {
    tags: Vec<TagOption>,
}

// verus-boundary 19d304b58f764512d56b954c512d39b5c41d9158fcb8ae84b9f218199ba5ae43 Decode filters and project the taxonomy snapshot using verified editorial priorities and option capacity.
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
            problem_count: None,
        })
        .collect();
    let mut editorial: Vec<_> = snapshot
        .tags
        .iter()
        .map(|row| {
            let tag = &row.option.tag;
            let label = match language {
                "en" => tag.en.as_str(),
                "zh" => tag.zh.as_str(),
                _ => "",
            };
            let tie_breakers = (
                !row.suggested.unwrap_or_default(),
                tag.category.as_str(),
                label,
                tag.key.as_str(),
            );
            (filters.option_priority(&row.option), tie_breakers, row)
        })
        .collect();
    editorial.sort_unstable_by(
        |&(left_selected, left_tie, left), &(right_selected, right_tie, right)| {
            policy::editorial_tag_order(
                left_selected,
                left.option.problem_count.unwrap_or_default(),
                right_selected,
                right.option.problem_count.unwrap_or_default(),
            )
            .then_with(|| left_tie.cmp(&right_tie))
        },
    );
    let limit = policy::editorial_options_limit(system.len());
    let quota = policy::editorial_category_quota(limit, editorial_category_names().len());
    let mut category_counts = BTreeMap::<TagCategory, usize>::new();
    let mut reserved = Vec::with_capacity(limit.min(editorial.len()));
    let mut remaining = Vec::new();
    for (index, &(selected, _, row)) in editorial.iter().enumerate() {
        if reserved.len() == limit {
            break;
        }
        let count = category_counts.entry(row.option.tag.category).or_default();
        if selected || *count < quota {
            reserved.push(index);
            *count += 1;
        } else if remaining.len() < limit {
            remaining.push(index);
        }
    }
    reserved.extend(remaining.into_iter().take(limit - reserved.len()));
    reserved.sort_unstable();
    let mut tags: Vec<_> = reserved
        .into_iter()
        .map(|index| {
            let (_, _, row) = editorial[index];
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

#[derive(Deserialize, Serialize)]
struct EditorialTagRow {
    #[serde(flatten)]
    option: TagOption,
    suggested: Option<bool>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Taxonomy {
    tags: Vec<EditorialTagRow>,
    subjects: Vec<SubjectRow>,
}

pub(super) type CatalogTaxonomyBoard = PeriodicSnapshot<TaxonomySource>;

pub(super) struct TaxonomySource(
    pub(super) Arc<store::Store>,
    pub(super) Arc<PublicProblems>,
    pub(super) bool,
);

impl SnapshotSource for TaxonomySource {
    type Snapshot = Arc<Taxonomy>;
    type Changes = ();
    const UNAVAILABLE: ApiError = INVALID_RECORD;
    const TIMING_OPERATION: &'static str = "snapshot_taxonomy";

    // verus-boundary 16a2ee8424b8aaabf5205acb895e03dbaef0bedae7b5d55aa314ae263d6461e5 Expose the configured snapshot scheduler mode to the Kameo startup adapter.
    fn shared(&self) -> bool {
        self.2
    }

    // verus-boundary 417b072aabcac75fc101530d9f812dc7aa27bc04f6028948c9f15e72eb1f95b0 Read both taxonomy projections from MongoDB for the periodic snapshot actor.
    async fn load(&self, _: DateTime) -> Result<Self::Snapshot> {
        let collection = self.1.tagged_collection(&self.0).await?;
        let (tags, subjects) =
            tokio::try_join!(editorial_tag_rows(collection), subject_rows(collection))?;
        Ok(Arc::new(Taxonomy { tags, subjects }))
    }
}

struct RefreshTaxonomy(Arc<Taxonomy>);

impl kameo::message::Message<RefreshTaxonomy> for CatalogTaxonomyBoard {
    type Reply = Result<()>;

    // verus-boundary aef3680e3db425629bf0817aacbeb2bb19ff41b4d31790fabb7baa3c46f29ff4 Replace the actor snapshot with a completed MongoDB taxonomy read.
    async fn handle(
        &mut self,
        RefreshTaxonomy(fresh): RefreshTaxonomy,
        _: &mut kameo::message::Context<Self, Self::Reply>,
    ) -> Self::Reply {
        self.replace(fresh);
        Ok(())
    }
}

// verus-boundary e65bb43053292ab967e4514436d3e2604801bc8c5bbb9de86f08736f418a4ea7 Serialize one elected taxonomy read for installation on every replica.
pub(super) async fn build_taxonomy(app: &App) -> Result<Vec<u8>> {
    let source = TaxonomySource(app.store.clone(), app.public_problems.clone(), true);
    let fresh = source.load(DateTime::now()).await?;
    serde_json::to_vec(fresh.as_ref()).map_err(|_| INVALID_RECORD)
}

// verus-boundary c0195097ef8dd1abd6a60e5b31a6d9df3e97301ddd7fec86ce2cfab09e4d94d9 Deliver the elected taxonomy snapshot to the local actor without another database read.
pub(super) async fn apply_taxonomy(app: &App, bytes: &[u8]) -> Result<()> {
    let fresh: Taxonomy = serde_json::from_slice(bytes).map_err(|_| INVALID_RECORD)?;
    app.catalog_taxonomy
        .ask(RefreshTaxonomy(Arc::new(fresh)))
        .await
        .map_err(|_| INVALID_RECORD)
}

#[cfg(test)]
pub(super) async fn refresh_taxonomy(app: &App) -> Result<()> {
    let bytes = build_taxonomy(app).await?;
    apply_taxonomy(app, &bytes).await
}

use TagCategory::Form;

const EDITORIAL_TAG_SEEDS: &[(TagCategory, &str, &str, &str)] = &[
    (
        Form,
        crate::tags::PROVED_IN_SOURCE,
        "Proved in the original source",
        "原文已证",
    ),
    (Form, crate::tags::CONJECTURE, "Conjecture", "猜想"),
    (
        Form,
        crate::tags::OPEN_QUESTION,
        "Open question",
        "开放问题",
    ),
];

// verus-boundary f4a7e96db07a032cd16239303fdcf26c67572953a7d97f6ac0ec56b443b20e90 Count distinct ready problems per editorial tag and merge their labels and aliases with the cold-start forms.
async fn editorial_tag_rows(collection: &Collection<Document>) -> Result<Vec<EditorialTagRow>> {
    let seeds: Vec<_> = EDITORIAL_TAG_SEEDS
        .iter()
        .map(|&(category, key, en, zh)| {
            doc! {"tags":{"category":category.as_str(),"key":key,"en":en,"zh":zh},"suggested":true,
            "problemWeight":0_i64}
        })
        .collect();
    let mut pipeline = vec![
        doc! {"$match": ready()},
        doc! {"$match":{"tagMigrationError":{"$exists":false}}},
        doc! {"$project": {"tags": 1, "tagKeyAliases": 1}},
        doc! {"$unwind": "$tags"},
        doc! {"$match":{"tags.category":{"$in":editorial_category_names()}}},
        doc! {"$group": {
            "_id": {"problem":"$_id", "category":"$tags.category", "key":"$tags.key"},
            "en": {"$max":"$tags.en"}, "zh": {"$max":"$tags.zh"},
            "tagKeyAliases": {"$first":"$tagKeyAliases"}
        }},
        doc! {"$project": {
            "_id": 0, "tagKeyAliases": 1, "problemWeight": {"$literal":1_i64},
            "tags": {"category":"$_id.category", "key":"$_id.key", "en":"$en", "zh":"$zh"}
        }},
        doc! {"$unionWith": {"pipeline": [{"$documents": seeds}]}},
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
            "suggested": {"$max": "$suggested"},
            "problemCount": {"$sum": "$problemWeight"}
        }},
        doc! {"$set": {"aliases": {"$reduce": {"input": "$aliasSets", "initialValue": [],
        "in": {"$setUnion": ["$$value", "$$this"]}}}}},
        doc! {"$project": {"_id": 0, "category": "$_id.category", "key": "$_id.key",
        "en": 1, "zh": 1, "aliases": 1, "suggested": 1, "problemCount": 1}},
    ]);
    let mut rows: Vec<EditorialTagRow> = collection
        .aggregate(pipeline)
        .with_type()
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await?
        .try_collect()
        .await?;
    rows.retain_mut(|row| public_tag(&mut row.option.tag));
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
    /// Proof or disproof file at the verified first-solution merge.
    #[serde(skip_serializing_if = "Option::is_none")]
    proof_url: Option<String>,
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
    title: Vec<Option<String>>,
    published_at: Option<String>,
    statement: String,
    source: Vec<Option<String>>,
    assumptions: String,
    lean_statement: String,
    #[serde(flatten)]
    subjects: Subjects,
    tags: Vec<Tag>,
    #[serde(flatten)]
    literature: LiteratureRow,
    #[serde(default)]
    work_sources: Vec<Document>,
    repository: RepositoryRow,
    target: Target,
    title_erratum: Option<TitleErratum>,
    accepted_solution: Option<AcceptedSolutionReceipt>,
    status: ProofStatus,
    accepted_proof: Option<AcceptedProofRow>,
}

/// Public coordinates of the protected title correction and its original review.
#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct TitleErratum {
    source_revision: String,
    target_digest: String,
    base_sha: String,
    head_sha: String,
    merge_sha: String,
    pull_request: i64,
    manuscript_digest: String,
    original_reviewer: String,
    signed_by_original_reviewer: bool,
    operation: String,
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
    // verus-boundary a88de1fc2db9697974cdc415d6474d61bc9862da118fb02d2be58800cb1787ff Serialize the receipt's pull request and merge commit as validated GitHub URLs.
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
    /// Library declarations the checked proof used, when its verified receipt reports them.
    #[serde(skip_serializing_if = "Option::is_none")]
    library_use: Option<LibraryUse>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    title_erratum: Option<TitleErratum>,
    statement: String,
    source: String,
    assumptions: String,
    lean_statement: String,
    #[serde(flatten)]
    subjects: Subjects,
    tags: Vec<Tag>,
    references: Vec<Reference>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    charted_works: Vec<ChartedWorkRef>,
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

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct ChartedWorkRef {
    work_id: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    locator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_url: Option<String>,
    confirmed: bool,
}

// verus-boundary 9edb74140b353c8879ef4ee63faaacac20b2150e4516e636ff710af14f945951 Joins stored source positions to the public references already localized by Reference::localized and retains the first charted_work_id.
fn charted_works(
    problem_id: &str,
    sources: &[Document],
    references: &[Reference],
) -> Vec<ChartedWorkRef> {
    let mut seen = HashSet::new();
    sources
        .iter()
        .filter_map(|source| {
            let position = usize::try_from(source.get_i32("ref").ok()?).ok()?;
            let reference = references.get(position)?;
            let id = source.get_str("id").ok()?;
            let confirmed = source.get_bool("confirmed").ok()?;
            let work_id =
                policy::charted_work_id(confirmed, id.to_owned(), format!("{id}.{problem_id}"));
            if !seen.insert(work_id.clone()) {
                return None;
            }
            Some(ChartedWorkRef {
                work_id,
                title: reference.citation.clone(),
                locator: reference.locator.clone(),
                source_url: source
                    .get_str("url")
                    .ok()
                    .filter(|url| external_url(url).is_some())
                    .map(str::to_owned),
                confirmed,
            })
        })
        .collect()
}

// verus-boundary ea206c16fb6490cf0c2f029223181ce03728f196db44338c387b1824dc2079ba Decode URL components and apply external_url policy before exposing the parsed link.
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
// verus-boundary 1e85003c2ae556ab3beb454fb3eedc215ba06a54eb5d5314c1862980ccdbd87e Encode the accepted GitHub origin and path grammar in a MongoDB regular-expression predicate.
pub(crate) fn valid_repository_url(field: &str) -> Document {
    doc! {"$regexMatch": {
        "input": {"$cond": [{"$eq": [{"$type": field}, "string"]}, field, ""]},
        "regex": r"\A(?i:https://github[.]com)(?::443)?/(?!\.{1,2}/)[A-Za-z0-9._-]+/(?!\.{1,2}(?:/|\z))[A-Za-z0-9._-]+/*\z"
    }}
}

// verus-boundary 3094027e7e7fe9e022d1d1bbaedf271b01d85839d6b262695b7cb27fd1abc694 Normalize parsed URL components after the verified GitHub origin and repository_path checks.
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
    let components = parts.by_ref().take(2).all(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    });
    if !policy::portal::repository_path(
        path.matches('/').count(),
        components,
        parts.next().is_some(),
    ) {
        return None;
    }
    let path = path.to_owned();
    base.set_path(&path);
    Some(base)
}

// verus-boundary 2fc570bc829b7c1a9230c1260e021cc4a09dffbce96739ff083b4a97b54ef4a7 Append validated path segments with the URL library and serialize the resulting link.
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

// verus-boundary 37424dbf5ca21c78cce0987b22f9e1a2136d56ba1e7076a20e3a948f006900b1 Decode language and evidence cursors from the HTTP detail query.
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

// verus-boundary 1984b48c1d8f8fdda2ccd26544b3a303405f92ebb5dc1af03043079c69946e25 Obtain and decode the next ordered MongoDB receipt page.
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
            "_id": 0, "verdict": 1, "proofSha": 1, "trureturingRevision": 1, "runId": 1, "runAttempt": 1, "runUrl": 1, "pullRequestNumber": 1, "pullRequestCreatedAt": 1, "author": 1, "libraryUse": 1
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
                library_use: proof.library_use,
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
// verus-boundary 15ade5441c849c4d83939682be144f91be14ef69f4c39fe810500530c8fa8e51 Read a single ready problem, its evidence and reconciled work sources, then construct the localized HTTP response.
async fn detail(
    State(app): State<App>,
    Path(value): Path<String>,
    RawQuery(raw): RawQuery,
) -> Result<Json<ProblemDetail>> {
    let mut filter = published_evidence();
    filter.extend(problem_identifier_filter(&value).ok_or(MISSING)?);
    let query = detail_query(raw.as_deref())?;
    let locale = query.locale.unwrap_or(&LOCALES.default_locale);
    let collection = app.public_problems.evidence_collection(&app.store).await?;
    crate::papers::work_sources::prepare(&app).await?;
    let mut projection = summary_projection(locale);
    projection.extend(doc! {
        "statement": translated(locale, "statement", doc! {"$ifNull": ["$frozen.statement", "$statement"]}),
        "source": plain_candidates(locale, "source", vec![Bson::from("$frozen.source"), Bson::from("$source")]),
        "assumptions": translated(locale, "assumptions", doc! {"$ifNull": ["$frozen.assumptions", "$assumptions"]}),
        "leanStatement": {"$ifNull": ["$frozen.leanStatement", "$leanStatement"]},
        "repository.id": 1, "repository.installationId": 1, "target": 1, "titleErratum": 1,
        "workSources.id":1, "workSources.ref":1, "workSources.confirmed":1, "workSources.url":1,
        "acceptedSolution": {"$cond": [
            {"$eq":[{"$type":"$publicEvidence.acceptedProof"},"object"]},
            {"githubId": "$publicEvidence.acceptedProof.author.githubId",
             "login": "$publicEvidence.acceptedProof.author.login",
             "pullRequestNumber": "$publicEvidence.acceptedProof.pullRequestNumber",
             "pullRequestCreatedAt": "$publicEvidence.acceptedProof.pullRequestCreatedAt",
             "mergeSha": "$publicEvidence.acceptedProof.mergeSha"},
            "$$REMOVE"
        ]}
    });
    let mut row: DetailRow = collection
        .clone_with_type()
        .find_one(filter)
        .projection(projection)
        .collation(catalog_collation())
        .max_time(MAX_TIME)
        .await?
        .ok_or(MISSING)?;
    let base = repository_url(&row.repository.url).ok_or(INVALID_RECORD)?;
    if !sha(&row.target.baseline_sha) {
        return Err(INVALID_RECORD);
    }
    let pinned = |revision: &str, path: &str| {
        github_link(&base, ["blob", revision].into_iter().chain(path.split('/')))
    };
    let repository = Repository {
        id: row.repository.id.clone(),
        url: base.to_string(),
        source_url: pinned(&row.target.baseline_sha, &row.target.source_path)?,
        proof_url: row
            .accepted_solution
            .as_ref()
            .map(|receipt| pinned(&receipt.merge_sha, &row.target.proof_path))
            .transpose()?,
        contribution_url: row.target.contribution_url.as_ref().and_then(|stored| {
            let mut expected = base.join(&format!("{}/new/main", base.path())).ok()?;
            expected
                .query_pairs_mut()
                .append_pair("filename", &row.target.proof_path);
            (expected.as_str() == stored).then(|| stored.clone())
        }),
    };
    let (proofs, disproofs) = if !matches!(row.status, ProofStatus::Unproved) {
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
    let status = row.status;
    let literature = row.literature.public(locale);
    literature.append_tags(&mut row.tags, status);
    let references: Vec<_> = row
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
    let charted_works = charted_works(&row.problem_id, &row.work_sources, &references);
    let problem_id = public_problem_id(row.problem_id)?;
    Ok(Json(ProblemDetail {
        title: plain_label(&row.title, &problem_id),
        problem_id,
        published_at: row.published_at,
        status,
        title_erratum: row.title_erratum,
        accepted_solution: row
            .accepted_solution
            .map(|receipt| receipt.public(&base))
            .transpose()?,
        statement: row.statement,
        source: plain_label(&row.source, ""),
        assumptions: row.assumptions,
        lean_statement: row.lean_statement,
        subjects: row.subjects.public(),
        tags: row.tags,
        references,
        charted_works,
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
    paths(list, detail, solution_paper::metadata, solution_paper::refresh),
    components(schemas(
        CatalogOverview,
        CatalogGrowthDay,
        ProofStatus,
        ProofVerdict,
        ProofInscription,
        ProblemPage,
        ProblemSummary,
        SolutionPaperSummary,
        ProblemDetail,
        solution_paper::PaperMetadata,
        solution_paper::Bibliography,
        solution_paper::PaperAuthor,
        solution_paper::AuthorKind,
        ChartedWorkRef,
        AcceptedSolution,
        AcceptedSolutionReceipt,
        TitleErratum,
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
        Subjects,
        SubjectOptions
    ))
)]
pub struct ProblemCatalog;

// verus-boundary 5f0837d707fd00273a8744d64e3dd348ba0adc7ca388d166ee7e72181936e6bd Register the public problem catalog, taxonomy, overview and detail routes with Axum.
pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/problems", get(list))
        .route("/api/v1/problems/overview", get(overview))
        .route(
            "/api/v1/problems/receipts/live",
            get(crate::live::receipts::subscribe),
        )
        .route("/api/v1/problems/subjects", get(subjects))
        .route("/api/v1/problems/tags", get(tags))
        .route("/api/v1/problems/{problemId}", get(detail))
        .route(
            "/api/v1/problems/{problemId}/solution-paper",
            get(solution_paper::metadata),
        )
}
