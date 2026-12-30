//! One journaled operation per release. The compare-and-set before each request
//! serializes writers even if multiple API replicas recover the same batch.
use super::*;
use crate::repository_policy as paper_policy;
use mongodb::{options::IndexOptions, IndexModel};
use summer::tracing::Instrument as _;
use tokio::runtime::Handle;

const JOBS: &str = "zenodoDeposits";
// verus-boundary 50b48c9d1a62a72a857a105aeabc9a62a5ce50430643d96af5eac7e27505e136 Use only the latest locally verified publication of this repository for the RDM versions endpoint.
pub(super) async fn lineage(app: &App, work: &Value) -> Result<Value> {
    let service = &app.zenodo.as_ref().ok_or(UNAVAILABLE)?.origin;
    let mut filter = doc! {"origin":site(app)?,"repository":work["repository"].as_str().ok_or(INVALID)?,
    "repoId":work["repository_id"].as_str().ok_or(INVALID)?};
    let jobs = app.store.durable_collection(JOBS);
    filter.insert("commit", work["commit"].as_str().ok_or(INVALID)?);
    if let Some(row) = jobs.find_one(filter.clone()).await? {
        if row.get_str("service").ok() != Some(service.as_str()) {
            return Err(CONFLICT);
        }
        return bson::deserialize_from_document(
            row.get_document("series").map_err(|_| CONFLICT)?.clone(),
        )
        .map_err(|_| CONFLICT);
    }
    filter.remove("commit");
    filter.insert("version", doc! {"$exists":true});
    let Some(last) = jobs
        .find_one(filter.clone())
        .sort(doc! {"version":-1})
        .await?
    else {
        return Ok(json!({"version":1}));
    };
    if last.get_str("service").ok() != Some(service.as_str()) {
        return Err(CONFLICT);
    }
    let last = if !last.contains_key("verified") && retire_draft(app, &last).await? {
        let Some(verified) = jobs.find_one(filter).sort(doc! {"version":-1}).await? else {
            return Ok(json!({"version":1}));
        };
        if verified.get_str("service").ok() != Some(service.as_str()) {
            return Err(CONFLICT);
        }
        verified
    } else {
        last
    };
    let (_, previous) = rdm::record(
        last.get_str("verified")
            .map_err(|_| ApiError(StatusCode::CONFLICT, "zenodo_previous_unresolved"))?,
    )
    .ok_or(CONFLICT)?;
    let parent = last.get_str("parent").map_err(|_| CONFLICT)?;
    let version = last
        .get_i64("version")
        .map_err(|_| CONFLICT)?
        .checked_add(1)
        .ok_or(CONFLICT)?;
    Ok(json!({"version":version,"previous":previous.to_string(),"parent":parent}))
}

// verus-boundary 320cc06631ae495500d0b5d02e9d2af577c3d488416609a2e04e44eaeb5e5161 Establish indexes for private account and queue reads before admitting work.
pub(super) async fn prepare(app: &App) -> Result<()> {
    app.zenodo_indexes
        .get_or_try_init(|| async {
            let started = std::time::Instant::now();
            tracing::info!(event = "zenodo_review_indexes", state = "started");
            review::indexes(app).await?;
            let mut unique = IndexOptions::builder().unique(true).build();
            unique.partial_filter_expression = Some(doc! {"version":{"$exists":true}});
            app.store
                .durable_collection(JOBS)
                .create_index(
                    IndexModel::builder()
                        .keys(doc! {"origin":1,"repoId":1,"version":1})
                        .options(unique)
                        .build(),
                )
                .max_time(std::time::Duration::from_secs(30))
                .await?;
            let scoped = IndexOptions::builder()
                .unique(true)
                .partial_filter_expression(doc! {"platform":REVIEWED})
                .build();
            app.store
                .durable_collection(BATCHES)
                .create_indexes([
                    IndexModel::builder()
                        .keys(doc! {"origin":1,"editions":1})
                        .options(scoped)
                        .build(),
                    IndexModel::builder()
                        .keys(doc! {"account":1,"origin":1,"createdAt":-1})
                        .build(),
                    IndexModel::builder()
                        .keys(doc! {"queued":1,"platform":1})
                        .build(),
                ])
                .max_time(std::time::Duration::from_secs(30))
                .await?;
            tracing::info!(
                event = "zenodo_review_indexes",
                state = "ready",
                duration_ms = started.elapsed().as_secs_f64() * 1000.0
            );
            Ok::<_, ApiError>(())
        })
        .await?;
    Ok(())
}

// verus-boundary 872f7632b57e496ded5917e900b330e13a2843fff387bd999d3721d6ebba6060 Request the non-unique inbox index once per worker and report only MongoDB's command code and latency.
pub(super) async fn prepare_retry_index(app: &App) {
    if app.zenodo.is_none() || site(app).is_err() {
        return;
    }
    let start = std::time::Instant::now();
    tracing::info!(event = "zenodo_retry_index", state = "started");
    let result = app
        .store
        .durable_collection(release::RELEASES)
        .create_index(
            IndexModel::builder()
                .keys(doc! {"origin":1,"retryService":1,"retryAt":1})
                .options(
                    IndexOptions::builder()
                        .partial_filter_expression(doc! {"retryAt":{"$exists":true}})
                        .build(),
                )
                .build(),
        )
        .max_time(std::time::Duration::from_secs(30))
        .await;
    let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
    match result {
        Ok(_) => tracing::info!(event = "zenodo_retry_index", state = "ready", duration_ms),
        Err(error) => {
            let code = match error.kind.as_ref() {
                mongodb::error::ErrorKind::Command(e) => Some(e.code),
                _ => None,
            };
            tracing::warn!(
                event = "zenodo_retry_index",
                state = "unavailable",
                code,
                duration_ms
            );
        }
    }
}

struct Journal {
    app: App,
    handle: Handle,
    selector: Document,
    revision: i64,
    previous: Option<Value>,
}

impl Journal {
    // verus-boundary 7bc45cfecaa35fa7a1ca737256b2eedfc2d0d4a9953fef73f313a5c2fbbd094d Bind the journal and its compare-and-set filter to the exact approved submission and byte descriptors.
    async fn load(app: &App, b: &Submission, id: &str, w: &Value) -> Result<Self> {
        let work = w["work"].as_str().ok_or(INVALID)?;
        let commit = w["commit"].as_str().ok_or(INVALID)?;
        let service = &app.zenodo.as_ref().ok_or(UNAVAILABLE)?.origin;
        let mut selector = doc! {"_id":{"$in":[format!("{work}:{commit}"),work]},"edition":id,"batch":&b.id,
        "origin":&b.origin,"account":&b.account,"uploader":&b.uploader,
        "problem":w["problem"].as_str().ok_or(INVALID)?,"commit":w["commit"].as_str().ok_or(INVALID)?,
        "repository":w["repository"].as_str().ok_or(INVALID)?,"repoId":w["repository_id"].as_str().ok_or(INVALID)?,
        "target":w["target_sha256"].as_str().ok_or(INVALID)?,"first":w["first_merge"].as_str().ok_or(INVALID)?,
        "proof":w["proof_sha"].as_str().ok_or(INVALID)?,"tex":w["tex_sha256"].as_str().ok_or(INVALID)?,
        "pdf":w["pdf"]["sha256"].as_str().ok_or(INVALID)?,"source":w["source"]["sha256"].as_str().ok_or(INVALID)?};
        let series = doc! {"version":w["current_version"].as_i64().ok_or(INVALID)?, "previous":w["previous_record"].as_str(),"parent":w["parent_record"].as_str()};
        let job = app
            .store
            .durable_collection(JOBS)
            .find_one(selector.clone())
            .await?;
        selector.insert("service", service);
        let (revision, previous) = match job {
            None => {
                selector.insert("_id", format!("{work}:{commit}"));
                selector.insert("version", w["current_version"].as_i64().ok_or(INVALID)?);
                selector.insert("series", series);
                (0, None)
            }
            Some(row) => {
                if row.get_str("service").ok() != Some(service.as_str()) {
                    return Err(CONFLICT);
                }
                selector.insert("_id", row.get_str("_id").map_err(|_| CONFLICT)?);
                let job: Value = serde_json::from_str(row.get_str("job").map_err(|_| CONFLICT)?)
                    .map_err(|_| CONFLICT)?;
                (row.get_i64("revision").map_err(|_| CONFLICT)?, Some(job))
            }
        };
        Ok(Self {
            app: app.clone(),
            handle: Handle::current(),
            selector,
            revision,
            previous,
        })
    }

    // verus-boundary 020e4058ec1e955f035f775cd87cdd8b1bb5f0dfcc34923c29da0a8d2a0e0a5a Serialize the engine checkpoint as JSON and commit the exact revision using majority journaled MongoDB writes.
    fn persist(&mut self, job: &Value, create: bool) -> rdm::Result<()> {
        let collection = self.app.store.durable_collection(JOBS);
        let next = self
            .revision
            .checked_add(1)
            .ok_or(rdm::Error::Conflict("journal revision"))?;
        let data = doc! {"job":job.to_string(),"revision":next};
        let mut selector = self.selector.clone();
        let saved = self.handle.block_on(async {
            if create {
                selector.extend(data);
                collection.insert_one(selector).await.map(|_| true)
            } else {
                selector.insert("revision", self.revision);
                collection
                    .update_one(selector, doc! {"$set":data})
                    .await
                    .map(|r| r.matched_count == 1)
            }
        });
        match saved {
            Ok(true) => {
                self.revision = next;
                self.previous = Some(job.clone());
                Ok(())
            }
            Ok(false) => Err(rdm::Error::Conflict("journal moved")),
            Err(e) if store::duplicate_key(&e) => Err(rdm::Error::Conflict("existing release")),
            Err(_) => Err(rdm::Error::Dependency("journal unavailable")),
        }
    }
}

impl rdm::Checkpoints for Journal {
    // verus-boundary af8c695f4dfc78e4fbe8605c4bd5c0a7cb77fd27404679d7208741d7c75d1ee0 Pass only the matching durable operation to the RDM recovery engine.
    fn get(&mut self, key: &str) -> rdm::Result<Option<Value>> {
        if self.previous.as_ref().is_some_and(|job| job["key"] != key) {
            return Err(rdm::Error::Conflict("journal key"));
        }
        Ok(self.previous.clone())
    }
    // verus-boundary 8399d3f1e7c8bcc3893b1b9dfb82f6d3379f675d646ebe61a585b3c4000f5983 Insert the first immutable identity, relying on the release key for exclusion.
    fn create(&mut self, job: &Value) -> rdm::Result<()> {
        self.persist(job, true)
    }
    // verus-boundary 2eb8e2d70e479ea1df5d26fe246e93820d861a589b859f8d3c65c954e128e255 Save an existing operation by the last acknowledged revision only.
    fn save(&mut self, job: &Value) -> rdm::Result<()> {
        self.persist(job, false)
    }
}

pub(crate) struct PaperLookup<'a> {
    pub origin: proofs::PaperOrigin<'a>,
    pub first: &'a str,
    pub pdf: &'a str,
    pub source: &'a str,
}

// verus-boundary 237a216f8c37f5483ab8e60ab03f690a924489bde0b79fa750e63b705073b2e5 Encode the exact accepted proof and release coordinates as the journal's BSON fields.
fn binding(origin: &proofs::PaperOrigin<'_>, first: &str, pdf: &str, source: &str) -> Document {
    doc! {
        "problem":origin.problem,"repository":origin.repository,"repoId":origin.id.to_string(),
        "target":origin.target,"first":first,"proof":origin.proof,"commit":origin.commit,
        "pdf":pdf,"source":source
    }
}

// verus-boundary bcb19f38644377bba59688c5905e96067966cf6838c961b922bc0d6dcdf3b681 Use the same scoped, registry-checked journal projection as the public problem listing.
pub(crate) async fn readback(
    app: &App,
    origin: &proofs::PaperOrigin<'_>,
    first: &str,
    pdf: &str,
    source: &str,
) -> Result<Option<(String, Option<String>, Option<String>)>> {
    let lookup = PaperLookup {
        origin: proofs::PaperOrigin { ..*origin },
        first,
        pdf,
        source,
    };
    Ok(publications(app, [lookup])
        .await?
        .remove(origin.problem)
        .map(|record| (record.doi, record.concept, Some(record.service))))
}

// verus-boundary f48b8b3eb9019223d17c3d85d0ffeaccf8ddcd1a531c40535fb0ad0aefc15eba Parse the stored job and numeric Zenodo record, apply paper_deposit to the publication and manifest, then format the optional distinct series DOI.
fn verified(
    row: &Document,
    origin: &proofs::PaperOrigin<'_>,
    pdf: &str,
    source: &str,
) -> Result<(String, Option<String>, Option<String>)> {
    let tex = row.get_str("tex").map_err(|_| CONFLICT)?;
    let job: Value =
        serde_json::from_str(row.get_str("job").map_err(|_| CONFLICT)?).map_err(|_| CONFLICT)?;
    let doi = row.get_str("verified").map_err(|_| CONFLICT)?;
    let id = job["deposit_id"].as_u64().ok_or(CONFLICT)?;
    let (prefix, version) = rdm::record(doi).ok_or(CONFLICT)?;
    if !paper_policy::paper_deposit(
        solution_paper::manifest_digest(origin, tex, pdf, source).as_deref()
            == Some(origin.manifest),
        job["phase"] == "published",
        job["doi"] == doi,
        id,
        version,
    ) {
        return Err(CONFLICT);
    }
    let concept = row
        .get_str("parent")
        .ok()
        .and_then(|p| {
            p.parse::<u64>()
                .ok()
                .filter(|n| *n > 0 && *n != id && n.to_string() == p)
        })
        .map(|parent| format!("{prefix}/zenodo.{parent}"));
    Ok((
        doi.to_owned(),
        concept,
        row.get_str("service").ok().map(str::to_owned),
    ))
}

pub(crate) struct Publication {
    pub doi: String,
    pub concept: Option<String>,
    pub service: String,
    row: Document,
}

/// One indexed query per page. A stale or malformed checkpoint cannot obscure
/// another paper's DOI. Both the original and the versioned keys are supported.
// verus-boundary 7b7d1f915ae9994b77c7d09850a3ccd85a350ee7b2acc8d36137791a6b992551 Batch MongoDB journal keys and reduce matching rows to one public_paper_doi result per problem, omitting collisions.
pub(crate) async fn publications<'a>(
    app: &App,
    lookups: impl IntoIterator<Item = PaperLookup<'a>>,
) -> Result<HashMap<String, Publication>> {
    let mut records = HashMap::new();
    let Ok(site) = site(app) else {
        return Ok(records);
    };
    let mut expected = HashMap::new();
    let mut ids = Vec::new();
    for lookup in lookups {
        if let Some(work) = lookup.origin.work() {
            ids.push(format!("{work}:{}", lookup.origin.commit));
            ids.push(work.clone());
            expected.insert(work, lookup);
        }
    }
    if expected.is_empty() {
        return Ok(records);
    }
    let mut cursor = app.store.durable_collection(JOBS)
        .find(doc!{"_id":{"$in":ids},"origin":site,"verified":{"$exists":true}})
        .projection(doc!{
            "origin":1,"problem":1,"repository":1,"repoId":1,"target":1,"first":1,"proof":1,"commit":1,
            "tex":1,"pdf":1,"source":1,"verified":1,"job":1,"parent":1,"service":1,
            "edition":1,"account":1,"version":1
        })
        .max_time(crate::problems::MAX_TIME)
        .await?;
    while let Some(row) = cursor.try_next().await? {
        let Ok(id) = row.get_str("_id") else { continue };
        let Some(paper) = expected.get(id.split(':').next().unwrap_or_default()) else {
            continue;
        };
        let origin = &paper.origin;
        let Ok((doi, concept, Some(service))) = verified(&row, origin, paper.pdf, paper.source)
        else {
            continue;
        };
        let same = row.get_str("origin").ok() == Some(site)
            && binding(origin, paper.first, paper.pdf, paper.source)
                .iter()
                .all(|(key, value)| row.get(key) == Some(value));
        // The verified journal remains readable if publishing credentials are disabled.
        let registry = app
            .zenodo
            .as_ref()
            .is_none_or(|config| config.origin == service);
        let issuer = matches!(
            (
                service.as_str(),
                doi.split_once('/').map(|(prefix, _)| prefix)
            ),
            ("https://zenodo.org", Some("10.5281"))
                | ("https://sandbox.zenodo.org", Some("10.5072"))
        );
        if !paper_policy::public_paper_doi(same, registry, issuer) {
            continue;
        }
        // A work has at most two matching journal keys. Never choose between conflicting records.
        if records
            .insert(
                origin.problem.to_owned(),
                Publication {
                    doi,
                    concept,
                    service,
                    row,
                },
            )
            .is_some()
        {
            records.remove(origin.problem);
        }
    }
    Ok(records)
}

impl Publication {
    /// Only the detail page reads the immutable receipt. Withdrawal stops future
    /// writes and does not change an already verified public byline.
    // verus-boundary 175e9452e0c3b2c61ffbbb6562ad400b366981b231bd8b6d00d4cb57408249d1 Load the digest-checked receipt and apply paper_bibliography and RDM metadata validation to its release and byline fields.
    pub(crate) async fn bibliography(&self, app: &App) -> Option<solution_paper::Bibliography> {
        let field = |name: &str| self.row.get_str(name).ok();
        let (edition, _) = receipt(app, field("edition")?, field("account")?)
            .await
            .ok()?;
        let w = &edition.approval.work;
        if !paper_policy::paper_bibliography(
            w["problem"] == field("problem")?
                && w["repository"] == field("repository")?
                && w["repository_id"] == field("repoId")?,
            w["first_merge"] == field("first")?
                && w["proof_sha"] == field("proof")?
                && w["target_sha256"] == field("target")?,
            w["work"] == field("_id")?.split(':').next()?
                && w["commit"] == field("commit")?
                && w["tex_sha256"] == field("tex")?,
            w["pdf"]["sha256"] == field("pdf")? && w["source"]["sha256"] == field("source")?,
            self.row.get_i64("version").ok()?,
            w["current_version"].as_i64()?,
        ) {
            return None;
        }
        // This is the same pure metadata validation used at publication. It
        // checks both ordered author lists, affiliations, ORCIDs and date.
        let key = rdm::operation_key(w).ok()?;
        rdm::metadata::preview(w, &key).ok()?;
        solution_paper::Bibliography::from_work(w)
    }
}

// verus-boundary fd93f88ad90e3565fe19bf6e42177396771d1b4508021d749ffa54b4c975a8e9 Re-read the original receipt, submission scope, accepted proof and live client grant before each remote mutation.
async fn active(app: &App, b: &Submission, id: &str, token: &str, _publishing: bool) -> Result<()> {
    let (r, enabled) = receipt(app, id, &b.account).await?;
    r.validate(app)?;
    if !enabled
        || r.approval.uploader != b.uploader
        || !b.editions.iter().any(|d| d == id)
        || app
            .store
            .durable_collection(BATCHES)
            .find_one(b.filter())
            .await?
            .is_none()
    {
        return Err(DENIED);
    }
    solution_paper::originals(app, &r.approval.work, &b.account).await?;

    if !grant::current(app, &b.uploader, token).await {
        return Err(DENIED);
    }
    resume_upload(app, b, id).await?;
    review::authorize(app, b, &r).await
}

pub(super) enum Outcome {
    Stop(&'static str),
    Unauthorized,
    Pause,
    Verified(String),
}

// verus-boundary 4de2c37f1397a5fed3771e5364452a3fe4b939173c9e84741ca83c4eb8a52ca1 Reopen the same durable journal at most once after a definite bearer rejection, revalidating the grant, receipt and originals.
pub(super) async fn publish(app: &App, b: &Submission, id: &str) -> Result<Outcome> {
    match publish_once(app, b, id).await? {
        Outcome::Unauthorized => publish_once(app, b, id).await,
        outcome => Ok(outcome),
    }
}

// verus-boundary 14be5e339c84798071009a18d008ddd92f1fcc4fdb7007fb6e02cd9da13ec3cd Resolve approved originals, reconcile the one durable operation, then persist a public citation only after complete verification.
async fn publish_once(app: &App, b: &Submission, id: &str) -> Result<Outcome> {
    let (r, enabled) = receipt(app, id, &b.account).await?;
    if !enabled || r.approval.uploader != b.uploader {
        return Err(DENIED);
    }
    r.validate(app)?;
    review::authorize(app, b, &r).await?;
    let mut authorized = r.approval.work.clone();
    authorized["authorship"]["authors_approved"] = json!(true);
    let w = &authorized;
    let (pdf, _) = solution_paper::originals(app, w, &b.account).await?;
    let mut journal = Journal::load(app, b, id, w).await?;
    let service = &app.zenodo.as_ref().ok_or(UNAVAILABLE)?.origin;
    let selector = journal.selector.clone();
    let previous = journal.previous.as_ref();
    let (doi, revision, format) = if let Some(done) = previous.filter(|j| j["phase"] == "published")
    {
        let doi = done["doi"].as_str().ok_or(CONFLICT)?;
        let record = done["deposit_id"]
            .as_u64()
            .filter(|v| *v > 0)
            .ok_or(CONFLICT)?;
        if rdm::record(doi).is_none_or(|(_, n)| n != record)
            || done["key"] != rdm::operation_key(w).map_err(|_| CONFLICT)?
        {
            return Err(CONFLICT);
        }
        (doi.to_owned(), journal.revision, rdm::Files::for_job(done))
    } else {
        let Some(token) = grant::access(app, &b.uploader).await else {
            return Ok(Outcome::Pause);
        };
        let a = app.clone();
        let copy = b.clone();
        let handle = journal.handle.clone();
        let edition = id.to_owned();
        let work = w.clone();
        let endpoint = service.clone();
        let span = tracing::Span::current();
        let (result, revision, token, format) = tokio::task::spawn_blocking(move || {
            let _entered = span.enter();
            let check = |publishing| {
                handle
                    .block_on(active(&a, &copy, &edition, &token, publishing))
                    .map_err(|_| rdm::Error::Dependency("authorization changed"))
            };
            let result = rdm::deposit(
                rdm::Access {
                    origin: &endpoint,
                    token: &token,
                },
                &copy.uploader,
                &work,
                &pdf,
                &mut journal,
                &check,
            );
            let format = journal.previous.as_ref().map_or(
                Err(rdm::Error::Conflict("missing deposit journal")),
                rdm::Files::for_job,
            );
            (result, journal.revision, token, format)
        })
        .await
        .map_err(|_| UNAVAILABLE)?;
        if let Err(ref e) = result {
            tracing::warn!(event="zenodo_deposit_stopped",commit=?w["commit"],error=%e,revision);
        }
        let doi = match result {
            Ok(doi) => doi,
            Err(rdm::Error::Rejected(status @ (401 | 403))) => {
                let invalidated = grant::invalidate(app, &token, status).await;
                return Ok(if invalidated && policy::zenodo_bearer_rejected(status) {
                    Outcome::Unauthorized
                } else {
                    Outcome::Pause
                });
            }
            Err(rdm::Error::Uncertain(_)) => return Ok(Outcome::Stop("uncertain")),
            Err(rdm::Error::Conflict(_)) => return Ok(Outcome::Stop("duplicate")),
            Err(_) => return Ok(Outcome::Stop("blocked")),
        };
        (doi, revision, format)
    };
    let Some(parent) = publication::verified(service, w, &doi, format.map_err(|_| CONFLICT)?).await
    else {
        return Ok(Outcome::Stop("checking"));
    };
    solution_paper::originals(app, w, &b.account).await?;
    let mut filter = selector;
    filter.extend(
        doc! {"revision":revision,"$or":[{"verified":{"$exists":false}},{"verified":&doi}]},
    );
    let saved = app
        .store
        .durable_collection(JOBS)
        .update_one(filter, doc! {"$set":{"verified":&doi,"parent":parent}})
        .await?;
    if saved.matched_count != 1 {
        return Err(CONFLICT);
    }
    Ok(Outcome::Verified(doi))
}

// verus-boundary 599d8560f8f387fa086b50e8fb7b20018880372b435703cc4e472613da383731 Persist progress under the exact batch and receipt key without ever overwriting a verified item.
async fn state(
    app: &App,
    b: &Submission,
    id: &str,
    label: &str,
    doi: Option<&str>,
) -> Result<bool> {
    let mut selector = b.filter();
    let field = format!("items.{id}.state");
    selector.insert(&field, doc! {"$ne":"verified"});
    let mut changes = doc! {(field):label};
    if let Some(doi) = doi {
        changes.insert(format!("items.{id}.doi"), doi);
    }
    let updated = app
        .store
        .durable_collection(BATCHES)
        .update_one(selector, doc! {"$set":changes})
        .await?;
    Ok(updated.matched_count == 1)
}

// verus-boundary 54b0220aef4af68b9fbab23a8bad361d879418aec3b0083a194712b218543bd0 Consume a durable submission once, preserving untouched items on platform failure and the original handle on restart.
async fn process(app: &App, b: Submission) -> Result<()> {
    if !b.valid() || b.origin != site(app)? {
        return Err(CONFLICT);
    }
    let statuses = review::statuses(app, &b).await?;
    let mut complete = true;
    let mut paused = false;
    for id in &b.editions {
        let status = statuses.get(id).and_then(|s| s.get_str("status").ok());
        if status == Some("verified") {
            let doi = statuses
                .get(id)
                .and_then(|s| s.get_str("doi").ok())
                .ok_or(CONFLICT)?;
            state(app, &b, id, "verified", Some(doi)).await?;
            continue;
        }
        if matches!(
            status,
            Some("pending" | "claimed" | "returned" | "needs_evidence" | "rejected")
        ) {
            complete = false;
            continue;
        }
        if status == Some("uncertain") {
            resume_upload(app, &b, id).await?;
        }
        let status = if status == Some("uncertain") {
            review::statuses(app, &b)
                .await?
                .get(id)
                .and_then(|s| s.get_str("status").ok())
                .map(str::to_owned)
        } else {
            status.map(str::to_owned)
        };
        if !matches!(status.as_deref(), Some("approved" | "publishing")) {
            if let Ok(Some(doi)) = reconcile(app, &b, id).await {
                state(app, &b, id, "verified", Some(&doi)).await?;
                review::finish(app, id, "verified", Some(&doi)).await?;
                continue;
            }
            if status.as_deref() == Some("uncertain") {
                // A missing public record is not proof of failure. Only release the
                // exact recovery attempt, never undo a concurrent upload recovery.
                if let Some(snapshot) = statuses.get(id) {
                    app.store.durable_collection(review::REVIEWS).update_one(
                        doc!{"_id":snapshot.get_str("_id").map_err(|_| CONFLICT)?, "batch":&b.id, "edition":id, "origin":&b.origin,
                            "status":"uncertain","executionStatus":"reconciling","revision":snapshot.get_i64("revision").map_err(|_| CONFLICT)?},
                        doc!{"$set":{"executionStatus":"uncertain","updatedAt":DateTime::now().timestamp_millis()},"$inc":{"revision":1i64}}
                    ).await?;
                }
            }
            complete = false;
            continue;
        }
        if !state(app, &b, id, "publishing", None).await? {
            project_verified(app, &b, id).await?;
            continue;
        }
        let outcome = if paused {
            Outcome::Pause
        } else {
            publish(app, &b, id).await.unwrap_or_else(|e| {
                tracing::warn!(event = "zenodo_publish_failed", code = e.1);
                Outcome::Stop("blocked")
            })
        };
        let (label, doi) = match outcome {
            Outcome::Verified(doi) => ("verified", Some(doi)),
            Outcome::Pause | Outcome::Unauthorized => {
                paused = true;
                ("blocked", None)
            }
            Outcome::Stop(reason) => (reason, None),
        };
        complete &= doi.is_some();
        if state(app, &b, id, label, doi.as_deref()).await? {
            review::finish(app, id, label, doi.as_deref()).await?;
            tracing::info!(
                event = "zenodo_publication_result",
                state = label,
                batch = b.id.as_str(),
                edition = id.as_str(),
                doi = doi.as_deref()
            );
        }
    }
    if complete {
        app.store
            .durable_collection(BATCHES)
            .update_one(b.filter(), doc! {"$set":{"done":true,"queued":false}})
            .await?;
    }
    Ok(())
}

// verus-boundary 6dca6aa8566d9ff9c8e58c0603d243148b5072b25ef699f2cf740670acdfe5c6 Poll the site-scoped timer and the ordinary queue independently under the worker's lifetime.
pub(crate) async fn run_pending(app: &App) {
    let enabled = app.zenodo.is_some() && site(app).is_ok();
    tracing::info!(event = "zenodo_retry_worker_started", enabled);
    let retries = async {
        if !enabled {
            return;
        }
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(60));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut initialized = false;
        loop {
            // Tokio's first tick is immediate. Never wait for a different
            // release's GitHub request or publication to finish before it.
            timer.tick().await;
            if !initialized {
                if let Err(e) = release::seed_legacy(app).await {
                    tracing::warn!(
                        event = "zenodo_retry_setup_failed",
                        stage = "legacy",
                        code = e.1
                    );
                    continue;
                }
                initialized = true;
                tracing::info!(event = "zenodo_retry_ready");
            }
            if let Err(e) = release::retry_due(app).await {
                tracing::warn!(event = "zenodo_retry_failed", code = e.1);
            }
        }
    };
    // This lookup optimization cannot gate the timer or accept(). The latter
    // still requires the unique batch and journal indexes before any new batch.
    tokio::join!(retries, run_queue(app), prepare_retry_index(app));
}

// verus-boundary cfea8be5e017c8a8fa87e28a8c112dff612d25aa891dad09ad02bd0da613c846 Recover accepted batches, drain signed notices and serialize publications on notification.
async fn run_queue(app: &App) {
    // One startup pass recovers interrupted intake and approved work. Unreviewed batches never enter RDM.
    if let (Some(_), Ok(origin)) = (&app.zenodo, site(app)) {
        if let Err(e) = freeze_legacy(app, origin).await {
            tracing::warn!(event = "legacy_publication_recovery_paused", code = e.1);
        }
        if app
            .store
            .durable_collection(BATCHES)
            .update_many(
                doc! {"origin":origin,"platform":REVIEWED,"done":{"$ne":true},"queued":false},
                doc! {"$set":{"queued":true}},
            )
            .await
            .is_err()
        {
            tracing::warn!(event = "zenodo_release_recovery_unavailable");
        }
    }
    loop {
        if site(app).is_ok() {
            if let Err(e) = release::drain(app).await {
                tracing::warn!(event = "zenodo_release_inbox_unavailable", code = e.1);
            }
        }
        if let (Some(_), Ok(origin)) = (&app.zenodo, site(app)) {
            let queue = app
                .store
                .durable_collection(BATCHES)
                .clone_with_type::<Submission>();
            while let Ok(Some(batch)) = queue
                .find_one_and_update(
                    doc! {"queued":true,"platform":REVIEWED,"origin":origin,"done":{"$ne":true}},
                    doc! {"$set":{"queued":false}},
                )
                .await
            {
                if let Err(e) = recover_intake(app, &batch).await {
                    tracing::warn!(event = "publication_intake_paused", code = e.1);
                }
                let span = tracing::info_span!("zenodo_publish", batch = batch.id.as_str());
                if let Err(e) = process(app, batch).instrument(span.clone()).await {
                    tracing::warn!(parent: &span, event = "zenodo_submission_unavailable",code=e.1);
                }
            }
        }
        app.zenodo_wakeup.notified().await;
    }
}

#[cfg(test)]
#[path = "../../tests/zenodo_ledger.rs"]
mod tests;

/// Reconstruct an interrupted handoff only from this service's immutable, still-current editions.
/// A pre-upgrade receipt without a registry binding can only be reconciled.
// verus-boundary 273092f438ceb4e8886cae3429b6c3601922d59d10f4f26f89ca33c6b944b9dc Recover interrupted MongoDB handoff after checking the pinned service and current GitHub files.
async fn recover_intake(app: &App, b: &Submission) -> Result<()> {
    let mut filter = b.filter();
    filter.insert("reviewIntake", true);
    let batches = app.store.durable_collection(BATCHES);
    if batches.find_one(filter.clone()).await?.is_none() {
        return Ok(());
    }
    let mut failure = None;
    let existing = review::statuses(app, b).await?;
    for id in &b.editions {
        if existing.contains_key(id) {
            continue;
        }
        let result = async {
            let (r, enabled) = receipt(app, id, &b.account).await?;
            r.validate(app)?;
            review::current_submission(app, &r).await?;
            if r.approval.work.get("github_pull").is_some() {
                solution_paper::originals(app, &r.approval.work, &b.account).await?;
            }
            review::admit(app, b, id, &r, enabled).await
        }
        .await;
        if let Err(e) = result {
            failure = Some(e)
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    batches
        .update_one(filter, doc! {"$unset":{"reviewIntake":""}})
        .await?;
    Ok(())
}

/// Only look up an existing publication. Never obtain a token, allocate or replay on this path.
// verus-boundary baf9147865246487137bc9fa5d4340a8c59179cd58622410d67654a2448e7a49 Compare the original journal and anonymous Zenodo readback, then persist a verified citation by revision.
async fn reconcile(app: &App, b: &Submission, id: &str) -> Result<Option<String>> {
    let service = &app.zenodo.as_ref().ok_or(UNAVAILABLE)?.origin;
    let Some(row) = app
        .store
        .durable_collection(JOBS)
        .find_one(doc! {"edition":id,"batch":&b.id,"origin":site(app)?,"service":service})
        .await?
    else {
        return Ok(None);
    };
    let job: Value =
        serde_json::from_str(row.get_str("job").map_err(|_| CONFLICT)?).map_err(|_| CONFLICT)?;
    if job["phase"] != "published" && job["steps"]["publish"]["status"] != "uncertain" {
        return Ok(None);
    }
    let Some(deposit) = job["deposit_id"].as_u64().filter(|id| *id > 0) else {
        return Ok(None);
    };
    let prefix = match service.as_str() {
        "https://zenodo.org" => "10.5281",
        "https://sandbox.zenodo.org" => "10.5072",
        _ => return Err(CONFLICT),
    };
    let doi = format!("{prefix}/zenodo.{deposit}");
    let (r, _) = receipt(app, id, &b.account).await?;
    let mut w = r.approval.work;
    if job["key"] != rdm::operation_key(&w).map_err(|_| CONFLICT)?
        || (job["phase"] == "published" && job["doi"] != doi)
    {
        return Err(CONFLICT);
    }
    w["authorship"]["authors_approved"] = json!(true);
    let format = rdm::Files::for_job(&job).map_err(|_| CONFLICT)?;
    let Some(parent) = publication::verified(service, &w, &doi, format).await else {
        return Ok(None);
    };
    let mut done = job;
    done["phase"] = json!("published");
    done["doi"] = json!(doi);
    done["steps"]["publish"]["status"] = json!("confirmed");
    done["cursor"] = json!(done["steps"].as_object().ok_or(CONFLICT)?.len());
    let updated=app.store.durable_collection(JOBS).update_one(doc!{"_id":row.get_str("_id").map_err(|_|CONFLICT)?,
        "revision":row.get_i64("revision").map_err(|_|CONFLICT)?,"edition":id,"service":service},
        doc!{"$set":{"verified":&doi,"parent":parent,"job":done.to_string()},"$inc":{"revision":1i64}}).await?;
    if updated.matched_count != 1 {
        return Err(CONFLICT);
    }
    Ok(Some(doi))
}

/// Old jobs have no edition-specific approval. Retain the account's original handle, close
/// the old worker queue and reconcile only a publication that had already been sent.
// verus-boundary fa9f30147e659a5b3e3711d3be00e60c329bd3c18a252a20f986d64572838ac9 Stop pre-review MongoDB queues, retain immutable account history and reconcile only earlier public records.
async fn freeze_legacy(app: &App, origin: &str) -> Result<()> {
    let collection = app.store.durable_collection(HISTORY);
    let filter = doc! {"origin":origin,"platform":true,"done":{"$ne":true}};
    collection
        .update_many(filter.clone(), doc! {"$set":{"queued":false}})
        .await?;
    let mut cursor = collection
        .clone_with_type::<Submission>()
        .find(filter)
        .await?;
    while let Some(batch) = cursor.try_next().await? {
        if !batch.valid() {
            continue;
        }
        for id in &batch.editions {
            let state = format!("items.{id}.state");
            let mut change = doc! {(&state):"needs_evidence"};
            match reconcile(app, &batch, id).await {
                Ok(Some(doi)) => {
                    change.insert(&state, "verified");
                    change.insert(format!("items.{id}.doi"), doi);
                }
                _ if app
                    .store
                    .durable_collection(JOBS)
                    .find_one(doc! {"batch":&batch.id,"edition":id})
                    .await?
                    .is_some() =>
                {
                    change.insert(&state, "uncertain");
                }
                _ => {}
            }
            collection.update_one(doc!{"_id":&batch.id,"origin":origin,"platform":true,(&state):{"$ne":"verified"}},doc!{"$set":change}).await?;
        }
    }
    Ok(())
}

/// A terminal, unpublished draft is not a published version. Fence the old
/// worker by its revision before letting the next paper take the vacant slot.
// verus-boundary a48359d11b27ca9fbd685bc67d3d00add1db2380caa012b16c2deb5e5f11d2f2 Apply vacant_version to terminal review and journal fields, then fence the old worker with a versioned MongoDB write.
async fn retire_draft(app: &App, row: &Document) -> Result<bool> {
    let job: Value =
        serde_json::from_str(row.get_str("job").map_err(|_| CONFLICT)?).map_err(|_| CONFLICT)?;
    let Some(edition) = row.get_str("edition").ok() else {
        return Ok(false);
    };
    let terminal=app.store.durable_collection(review::REVIEWS).find_one(doc!{"edition":edition,"origin":site(app)?,"status":{"$in":["superseded","revoked","rejected","returned"]}}).await?.is_some();
    if !paper_policy::vacant_version(
        terminal,
        job["phase"] == "published",
        !job["steps"]["publish"].is_null(),
        row.contains_key("verified"),
    ) {
        return Ok(false);
    }
    let changed = app
        .store
        .durable_collection(JOBS)
        .update_one(
            doc! {"_id":row.get_str("_id").map_err(|_|CONFLICT)?,"edition":edition,
            "revision":row.get_i64("revision").map_err(|_|CONFLICT)?,"verified":{"$exists":false}},
            doc! {"$unset":{"version":""},"$set":{"retired":true},"$inc":{"revision":1i64}},
        )
        .await?;
    Ok(changed.matched_count == 1)
}

// verus-boundary cd733fe6dfa5b70f2fe23f1d054e6390d80c71b925df5685e6a8766ec5052f29 Restore a missing review projection from the exact verified MongoDB publication checkpoint.
async fn project_verified(app: &App, b: &Submission, id: &str) -> Result<()> {
    let job = app
        .store
        .durable_collection(JOBS)
        .find_one(doc! {"origin":&b.origin,"batch":&b.id,"edition":id,
        "service":&app.zenodo.as_ref().ok_or(UNAVAILABLE)?.origin,"verified":{"$exists":true}})
        .await?
        .ok_or(CONFLICT)?;
    let doi = job.get_str("verified").map_err(|_| CONFLICT)?;
    let data: Value =
        serde_json::from_str(job.get_str("job").map_err(|_| CONFLICT)?).map_err(|_| CONFLICT)?;
    if data["phase"] != "published"
        || data["doi"] != doi
        || rdm::record(doi).is_none_or(|(_, n)| data["deposit_id"] != n)
    {
        return Err(CONFLICT);
    }
    review::finish(app, id, "verified", Some(doi)).await
}

// verus-boundary ecab920de93d5c2a973e76b2b195dab986ede39aa2d878f096294e1d1c0673f2 Reopen only a matching RDM PUT acknowledgement for the existing engine’s read-only byte comparison.
async fn resume_upload(app: &App, b: &Submission, id: &str) -> Result<()> {
    let service = &app.zenodo.as_ref().ok_or(UNAVAILABLE)?.origin;
    let Some(row) = app
        .store
        .durable_collection(JOBS)
        .find_one(doc! {"origin":&b.origin,"edition":id,"batch":&b.id,"service":service})
        .await?
    else {
        return Ok(());
    };
    let job: Value =
        serde_json::from_str(row.get_str("job").map_err(|_| CONFLICT)?).map_err(|_| CONFLICT)?;
    let put = &job["steps"]["put_pdf"];
    if matches!(job["phase"].as_str(), Some("prepared" | "retry_required"))
        || rdm::Files::for_job(&job).ok() == Some(rdm::Files::Pdf)
            && job["phase"] == "uncertain"
            && put["status"] == "uncertain"
            && put["response_sha256"].is_string()
    {
        app.store.durable_collection(review::REVIEWS).update_one(doc!{"edition":id,"origin":&b.origin,"batch":&b.id,"service":service,"status":"uncertain","approval":{"$exists":true}},
            doc!{"$set":{"status":"approved"},"$inc":{"revision":1i64}}).await?;
    }
    Ok(())
}
