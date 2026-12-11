//! Bibliographic identities derived from the source writers' own documents.
use super::*;
use crate::publication_policy::paper_workflow::{
    arxiv_identifier, doi_identifier, work_identity, work_reference,
};
use bson::Bson;

// Boundary: parse a bibliographic URL before deriving any grouping key. Preserve
// ordinary article URLs exactly apart from fragment locators and URL serialization.
// verus-boundary 1adad1a03e5fb4b2875e98528be335acbf63805b1335e1c2f21e2ae2dd8325f6 Parses a source URL, strips edition and locator components for known publication resolvers, and uses doi_identifier and arxiv_identifier to validate the parsed components.
fn identity(raw: &str, declared_work: bool) -> Option<String> {
    let mut url = url::Url::parse(raw.trim()).ok()?;
    safe_url(Some(raw.trim()))?;
    let host = url.host_str()?;
    let path = url.path().trim_start_matches('/');
    if matches!(host, "doi.org" | "dx.doi.org") {
        let (registry, suffix) = path.split_once('/')?;
        let digits = registry.strip_prefix("10.")?;
        if doi_identifier(
            digits.len(),
            digits.bytes().all(|b| b.is_ascii_digit()),
            !suffix.is_empty(),
        ) {
            return Some(format!("doi:{}", path.to_ascii_lowercase()));
        }
        return None;
    }
    if matches!(host, "arxiv.org" | "www.arxiv.org" | "export.arxiv.org") {
        let (format, raw_id) = path.split_once('/')?;
        if !matches!(format, "abs" | "pdf" | "html") {
            return None;
        }
        let id = raw_id.strip_suffix(".pdf").unwrap_or(raw_id);
        let base = id
            .rsplit_once('v')
            .filter(|(_, v)| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            .map_or(id, |(base, _)| base);
        let valid = if let Some((archive, number)) = base.split_once('/') {
            arxiv_identifier(
                true,
                archive.len(),
                number.len(),
                archive
                    .bytes()
                    .all(|b| b.is_ascii_alphabetic() || matches!(b, b'.' | b'-'))
                    && number.bytes().all(|b| b.is_ascii_digit()),
            )
        } else {
            base.split_once('.').is_some_and(|(date, n)| {
                arxiv_identifier(
                    false,
                    date.len(),
                    n.len(),
                    date.bytes().chain(n.bytes()).all(|b| b.is_ascii_digit()),
                )
            })
        };
        return valid.then(|| format!("arxiv:{}", base.to_ascii_lowercase()));
    }
    if !declared_work || path.is_empty() {
        return None;
    }
    url.set_fragment(None);
    Some(url.to_string())
}

/// Parse a pasted paper identifier using the same grammar as publication writes.
// verus-boundary 005cea2f5f8b326c9cfc6a1cc7ebb969529c4baadc70c10b1d71ce381fa372ee Encodes a pasted DOI or arXiv citation as a URL and calls the same identity parser and SHA-256 encoder used by source writers.
pub(super) fn search_key(query: &str) -> Option<String> {
    let folded = query.to_ascii_lowercase();
    let url = if let Some(doi) = folded.strip_prefix("doi:") {
        format!("https://doi.org/{}", doi.trim())
    } else if folded.starts_with("10.") && folded.contains('/') {
        format!("https://doi.org/{folded}")
    } else if let Some(arxiv) = folded.strip_prefix("arxiv:") {
        format!("https://arxiv.org/abs/{}", arxiv.trim())
    } else if query.starts_with("https://") || query.starts_with("http://") {
        query.to_owned()
    } else {
        format!("https://arxiv.org/abs/{folded}")
    };
    identity(&url, false).map(|key| auth::sha256(&key))
}

// verus-boundary d6e4f9bd5d4ad704a3fa71ffcb3672810863426f3436a7288970b3a109203c0e Parses an optional hyperlink and applies external_url to the URL parser’s scheme, host and credential fields.
fn safe_url(value: Option<&str>) -> Option<&str> {
    value.filter(|raw| {
        url::Url::parse(raw).is_ok_and(|url| {
            crate::catalog_policy::external_url(
                matches!(url.scheme(), "http" | "https"),
                url.host_str().is_some(),
                !url.username().is_empty(),
                url.password().is_some(),
            )
        })
    })
}

// A reference with an uncertain identity stays local to its public problem. The
// BSON projection adds the problem ID to these provisional keys when querying.
// verus-boundary d9bf1ea3f7d6741c93833ca053c2793f7f2579e1bab6cce4226ed2a296f7de1e Encodes the result of work_identity as a SHA-256 public lookup key and serializes the evidence URL.
fn key(raw: Option<&str>, declared: bool, fallback: &str) -> Document {
    let url = safe_url(raw);
    let stable = url.and_then(|s| identity(s, declared));
    let id = auth::sha256(work_identity(stable.as_deref(), fallback));
    doc! {"id":id, "confirmed":stable.is_some(), "citationKey":stable, "url":url}
}

// verus-boundary 0db70bf21863e1811fe596ec15279458be9f8c9110d2636a0f3aaa9625ae1c0d Extracts a stored round identity and formats a public title with the existing publication display policy.
pub(crate) fn round(row: &Document) -> Document {
    let identity = row
        .get_str("paperIdentity")
        .ok()
        .or_else(|| row.get_str("sourceUrl").ok());
    let id = row
        .get_object_id("_id")
        .ok()
        .map(|v| v.to_hex())
        .unwrap_or_default();
    let mut source = key(identity, true, &id);
    let title = row
        .get_str("title")
        .ok()
        .and_then(publishing::readable_plain)
        .or(identity.and_then(|raw| safe_url(Some(raw))))
        .unwrap_or(&id);
    source.insert("title", title);
    source
}

// verus-boundary 1d66cacf0dbf79ea19d939298f58ce97b2497ea50530a7edf9d9ac7081fe15d3 Decodes source tags, origin and role fields from MongoDB and serializes only references eligible under work_reference.
pub(crate) fn references(row: &Document) -> Vec<Document> {
    let paper_tag = row
        .get_array("tags")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .any(|tag| {
            tag.get_str("category").ok() == Some("source")
                && tag.get_str("key").ok() == Some("research-paper")
        });
    row.get_array("references")
        .into_iter()
        .flatten()
        .filter_map(Bson::as_document)
        .enumerate()
        .filter_map(|(index, reference)| {
            let role = reference.get_str("role").unwrap_or("");
            let raw = reference.get_str("url").ok();
            let known_paper = raw
                .and_then(|v| identity(v, false))
                .is_some_and(|s| s.starts_with("arxiv:"));
            if !work_reference(
                paper_tag || known_paper,
                reference.get_document("origin").is_ok(),
                matches!(role, "original-conjecture" | "open-as-of"),
                matches!(role, "prior-solution" | "written-proof"),
            ) {
                return None;
            }
            let citation = reference.get_str("citation").unwrap_or("");
            let mut source = key(raw, false, &json!([citation, raw]).to_string());
            source.insert("ref", index as i32);
            Some(source)
        })
        .collect()
}

// Raw update batches also work on MongoDB 7 (client bulk_write requires 8).
// A successful command may contain writeErrors or a writeConcernError.
// verus-boundary a434087d90a502636c482b329aeff8d3a67525193f72ee7b7781512f16f8baee Executes a journaled majority MongoDB bulk update and checks every write and acknowledgement diagnostic.
async fn commit_batch(
    db: &mongodb::Database,
    collection: &str,
    writes: Vec<Document>,
) -> Result<bool> {
    let expected = writes.len();
    let reply = db
        .run_command(doc! {"update":collection,"updates":writes,"ordered":false,
        "writeConcern":{"w":"majority","j":true}})
        .await?;
    if reply
        .get_array("writeErrors")
        .is_ok_and(|errors| !errors.is_empty())
        || reply.contains_key("writeConcernError")
    {
        return Err(DATA);
    }
    Ok(reply.get_i32("n").map_err(|_| DATA)? as usize == expected)
}

/// Used by first reads to fill missing keys and by the existing repair CLI to
/// re-evaluate every source after older writers leave during a rolling release.
// verus-boundary b42a9d0d3936a991a24db5810cbaba90408216db3255fad51c78fef4c5774ad8 Scans the two MongoDB source collections and rewrites derived identities in bounded BSON batches under observed input guards.
pub(crate) async fn reconcile(
    store: &store::Store,
    all: bool,
    problem_id: Option<&str>,
) -> Result<()> {
    for (name, field, inputs) in [
        (
            "papers",
            "workSource",
            &["paperIdentity", "sourceUrl", "title"][..],
        ),
        ("proofProblems", "workSources", &["references", "tags"][..]),
    ] {
        if problem_id.is_some() && name == "papers" {
            continue;
        }
        let rows = store.durable_collection(name);
        let mut projection = doc! {"_id":1,"revision":1,field:1};
        for input in inputs {
            projection.insert(*input, 1);
        }
        let mut selection = if all {
            doc! {}
        } else {
            doc! {field:{"$exists":false}}
        };
        if let Some(id) = problem_id {
            selection.insert("problemId", id);
        }
        for attempt in 0..2 {
            let mut clean = true;
            let mut writes = Vec::new();
            let mut batch_bytes = 0;
            let mut cursor = rows
                .find(selection.clone())
                .projection(projection.clone())
                .sort(doc! {"_id":1})
                .await?;
            while let Some(row) = cursor.try_next().await? {
                let derived = if name == "papers" {
                    Bson::Document(round(&row))
                } else {
                    Bson::from(references(&row))
                };
                if row.get(field) == Some(&derived) {
                    continue;
                }
                let mut guard = doc! {"_id":row.get("_id").ok_or(DATA)?};
                // New publication writers advance revision for bibliographic edits.
                // Older imported rows without a revision bind the actual inputs.
                if let Some(revision) = row.get("revision") {
                    guard.insert("revision", revision);
                } else {
                    for key in inputs {
                        guard.insert(
                            *key,
                            row.get(*key)
                                .map_or_else(|| doc! {"$exists":false}, |v| doc! {"$eq":v}),
                        );
                    }
                }
                let update = doc! {"q":guard,"u":{"$set":{field:derived}}};
                let bytes = bson::serialize_to_vec(&update).map_err(|_| DATA)?.len();
                if !writes.is_empty()
                    && (writes.len() >= 128 || batch_bytes + bytes > 8 * 1024 * 1024)
                {
                    clean &= commit_batch(&store.db, name, std::mem::take(&mut writes)).await?;
                    batch_bytes = 0;
                }
                batch_bytes += bytes;
                writes.push(update);
            }
            if !writes.is_empty() {
                clean &= commit_batch(&store.db, name, writes).await?;
            }
            if clean {
                break;
            }
            if attempt == 1 {
                return Err(DATA);
            }
        }
    }
    Ok(())
}

// verus-boundary 8489b36fedd5eb912718e8b1ce5e9a6f5a570f1b666a0a0e66aebc36ec96b5ed Creates MongoDB query indexes, reconciles missing sources and selects a read concern supported by the server topology.
pub(super) async fn prepare(app: &App) -> Result<mongodb::options::ReadConcern> {
    let concern = app
        .store
        .work_sources_prepared
        .get_or_try_init(|| async {
            let problems = app.public_problems.evidence_collection(&app.store).await?;
            let papers = collection(app).await?;
            for (rows, field) in [(problems, "workSources.id"), (papers, "workSource.id")] {
                rows.create_index(IndexModel::builder().keys(doc! {field:1}).build())
                    .await?;
            }
            reconcile(&app.store, false, None).await?;
            let hello = app.store.db.run_command(doc! {"hello":1}).await?;
            let snapshot =
                hello.contains_key("setName") || hello.get_str("msg").ok() == Some("isdbgrid");
            Ok::<_, ApiError>(if snapshot {
                mongodb::options::ReadConcern::snapshot()
            } else {
                mongodb::options::ReadConcern::majority()
            })
        })
        .await?;
    Ok(concern.clone())
}
