//! One journaled operation per release. The compare-and-set before each request
//! serializes writers even if multiple API replicas recover the same batch.
use super::*;
use mongodb::{options::IndexOptions, IndexModel};
use summer::tracing::Instrument as _;
use tokio::runtime::Handle;

const JOBS: &str = "zenodoDeposits";
// verus-boundary a4f6b287cebf8208337c8e8833e1226c4b6c081881607991d7c393a459d63b72 Use only the latest locally verified publication of this repository for the RDM versions endpoint.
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
    let Some(last) = jobs.find_one(filter).sort(doc! {"version":-1}).await? else {
        return Ok(json!({"version":1}));
    };
    if last.get_str("service").ok() != Some(service.as_str()) {
        return Err(CONFLICT);
    }
    let (_, previous) =
        rdm::record(last.get_str("verified").map_err(|_| CONFLICT)?).ok_or(CONFLICT)?;
    let parent = last.get_str("parent").map_err(|_| CONFLICT)?;
    let version = last
        .get_i64("version")
        .map_err(|_| CONFLICT)?
        .checked_add(1)
        .ok_or(CONFLICT)?;
    Ok(json!({"version":version,"previous":previous.to_string(),"parent":parent}))
}

// verus-boundary 874990bf4f81709e976f929a7971a886896b9797422194ad135ce54d16c5a8fb Establish indexes for private account and queue reads before admitting work.
pub(super) async fn prepare(app: &App) -> Result<()> {
    app.zenodo_indexes
        .get_or_try_init(|| async {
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
                .await?;
            let scoped = IndexOptions::builder()
                .unique(true)
                .partial_filter_expression(doc! {"platform":true})
                .build();
            app.store
                .durable_collection(BATCHES)
                .create_indexes([
                    IndexModel::builder()
                        .keys(doc! {"editions":1})
                        .options(scoped)
                        .build(),
                    IndexModel::builder()
                        .keys(doc! {"account":1,"origin":1,"createdAt":-1})
                        .build(),
                    IndexModel::builder()
                        .keys(doc! {"queued":1,"platform":1})
                        .build(),
                ])
                .await?;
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

// verus-boundary 05d2887fe5251cacbf268e8b06866ca1b92ddf7290a7d05d139d7db4f331ecdb Read only a verified direct DOI whose provider ID and original release still match the public page.
pub(crate) async fn readback(
    app: &App,
    origin: &proofs::PaperOrigin<'_>,
    first: &str,
    pdf: &str,
    source: &str,
) -> Result<Option<(String, Option<String>, Option<String>)>> {
    let Some(work) = origin.work() else {
        return Ok(None);
    };
    let Ok(site) = site(app) else { return Ok(None) };
    let Some(row)=app.store.durable_collection(JOBS).find_one(doc!{
        "_id":{"$in":[format!("{work}:{}",origin.commit),work]},"origin":site,"problem":origin.problem,"repository":origin.repository,"repoId":origin.id.to_string(),
        "target":origin.target,"first":first,"proof":origin.proof,"commit":origin.commit,
        "pdf":pdf,"source":source,"verified":{"$exists":true}
    }).await? else{return Ok(None)};
    let tex = row.get_str("tex").map_err(|_| CONFLICT)?;
    if solution_paper::manifest_digest(origin, tex, pdf, source).as_deref() != Some(origin.manifest)
    {
        return Err(CONFLICT);
    }
    let job: Value =
        serde_json::from_str(row.get_str("job").map_err(|_| CONFLICT)?).map_err(|_| CONFLICT)?;
    let doi = row.get_str("verified").map_err(|_| CONFLICT)?;
    let id = job["deposit_id"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or(CONFLICT)?;
    let (prefix, version) = rdm::record(doi).ok_or(CONFLICT)?;
    if job["phase"] != "published" || job["doi"] != doi || version != id {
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
    Ok(Some((
        doi.to_owned(),
        concept,
        row.get_str("service").ok().map(str::to_owned),
    )))
}

// verus-boundary 7341d90c055ef41a3e4313c3c7eb611e0e6ea483129de1bac95c741535771d62 Re-read the original receipt, submission scope, accepted proof and live client grant before each remote mutation.
async fn active(app: &App, b: &Submission, id: &str, token: &str, publishing: bool) -> Result<()> {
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
    if publishing {
        solution_paper::originals(app, &r.approval.work, &b.account).await?;
    } else {
        solution_paper::current(app, &r.approval.work, &b.account).await?;
    }
    if !grant::current(app, &b.uploader, token).await {
        return Err(DENIED);
    }
    Ok(())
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

// verus-boundary 8727f8ca87386669fad333f3d36c3c023cd0383f2db440b920fed2209ef33428 Resolve approved originals, reconcile the one durable operation, then persist a public citation only after complete verification.
async fn publish_once(app: &App, b: &Submission, id: &str) -> Result<Outcome> {
    let (r, enabled) = receipt(app, id, &b.account).await?;
    if !enabled || r.approval.uploader != b.uploader {
        return Err(DENIED);
    }
    r.validate(app)?;
    let w = &r.approval.work;
    let (pdf, source) = solution_paper::originals(app, w, &b.account).await?;
    let mut journal = Journal::load(app, b, id, w).await?;
    let service = &app.zenodo.as_ref().ok_or(UNAVAILABLE)?.origin;
    let selector = journal.selector.clone();
    let previous = journal.previous.as_ref();
    let (doi, revision) = if let Some(done) = previous.filter(|j| j["phase"] == "published") {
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
        (doi.to_owned(), journal.revision)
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
        let (result, revision, token) = tokio::task::spawn_blocking(move || {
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
                &source,
                &mut journal,
                &check,
            );
            (result, journal.revision, token)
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
        (doi, revision)
    };
    let Some(parent) = publication::verified(service, w, &doi).await else {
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

// verus-boundary 9fbebeac12eea4ecf2c57ca8836a1b19099135605a6e2f88e1655fe719330367 Consume a durable submission once, preserving untouched items on platform failure and the original handle on restart.
async fn process(app: &App, b: Submission) -> Result<()> {
    if !b.valid() || b.origin != site(app)? {
        return Err(CONFLICT);
    }
    let mut complete = true;
    let mut paused = false;
    for id in &b.editions {
        if !state(app, &b, id, "publishing", None).await? {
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

// verus-boundary 36bcd4cc88855692baedb31a096ef5ce236a56bcbf49bee37fe0c2528bd72c51 Recover accepted batches, drain signed notices and serialize publications on notification.
async fn run_queue(app: &App) {
    // After a restart only recover batches previously accepted by this site's
    // signed release inbox. The journal still fences every external write.
    if let (Some(_), Ok(origin)) = (&app.zenodo, site(app)) {
        if app.store.durable_collection(BATCHES).update_many(
            doc!{"origin":origin,"platform":true,"githubRelease":true,"done":{"$ne":true},"queued":false},
            doc!{"$set":{"queued":true}}).await.is_err(){
            tracing::warn!(event="zenodo_release_recovery_unavailable");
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
                    doc! {"queued":true,"platform":true,"origin":origin,"done":{"$ne":true}},
                    doc! {"$set":{"queued":false}},
                )
                .await
            {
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
