//! One journaled operation per work. The compare-and-set before each request
//! serializes writers even if multiple API replicas recover the same batch.
use super::*;
use mongodb::{options::IndexOptions, IndexModel};
use tokio::runtime::Handle;

const JOBS: &str = "zenodoDeposits";

// verus-boundary 0d8f513d5cfbec0efd947941930fb70fef9538c03b919faa88bab086b491c144 Establish unique release and original-file identities and indexes for private account and queue reads before admitting work.
pub(super) async fn prepare(app: &App) -> Result<()> {
    app.zenodo_indexes
        .get_or_try_init(|| async {
            let unique = IndexOptions::builder().unique(true).build();
            app.store
                .durable_collection(JOBS)
                .create_indexes(["pdf", "source", "tex"].map(|field| {
                    IndexModel::builder()
                        .keys(doc! {(field):1})
                        .options(unique.clone())
                        .build()
                }))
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

struct Journal {
    app: App,
    handle: Handle,
    selector: Document,
    revision: i64,
    previous: Option<Value>,
}

impl Journal {
    // verus-boundary 77a720722b015fa765f27cc5a50ac13f62d9ffe52a953f64eec979b567e98be8 Bind the journal and its compare-and-set filter to the exact approved submission and byte descriptors.
    async fn load(app: &App, b: &Submission, id: &str, w: &Value) -> Result<Self> {
        let selector = doc! {"_id":w["work"].as_str().ok_or(INVALID)?,"edition":id,"batch":&b.id,
        "origin":&b.origin,"account":&b.account,"uploader":&b.uploader,
        "problem":w["problem"].as_str().ok_or(INVALID)?,"commit":w["commit"].as_str().ok_or(INVALID)?,
        "repository":w["repository"].as_str().ok_or(INVALID)?,"repoId":w["repository_id"].as_str().ok_or(INVALID)?,
        "target":w["target_sha256"].as_str().ok_or(INVALID)?,"first":w["first_merge"].as_str().ok_or(INVALID)?,
        "proof":w["proof_sha"].as_str().ok_or(INVALID)?,"tex":w["tex_sha256"].as_str().ok_or(INVALID)?,
        "pdf":w["pdf"]["sha256"].as_str().ok_or(INVALID)?,"source":w["source"]["sha256"].as_str().ok_or(INVALID)?};
        let job = app
            .store
            .durable_collection(JOBS)
            .find_one(selector.clone())
            .await?;
        let (revision, previous) = match job {
            None => (0, None),
            Some(row) => {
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

    // verus-boundary 4e704091e6561e43dc853efccb9190d2270cd63b2d660d80d44d3d80b074bf1c Serialize the engine checkpoint as JSON and commit the exact revision using majority journaled MongoDB writes.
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
            Err(e) if store::duplicate_key(&e) => {
                Err(rdm::Error::Conflict("existing work or file"))
            }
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
    // verus-boundary 8399d3f1e7c8bcc3893b1b9dfb82f6d3379f675d646ebe61a585b3c4000f5983 Insert the first immutable identity, relying on the unique work and file indexes for exclusion.
    fn create(&mut self, job: &Value) -> rdm::Result<()> {
        self.persist(job, true)
    }
    // verus-boundary 2eb8e2d70e479ea1df5d26fe246e93820d861a589b859f8d3c65c954e128e255 Save an existing operation by the last acknowledged revision only.
    fn save(&mut self, job: &Value) -> rdm::Result<()> {
        self.persist(job, false)
    }
}

// verus-boundary e16a6406866ea028d0da07dea15e2ca5a9c03492cf23a33102ee6cdd110cd0f4 Read only a verified direct DOI whose provider ID and original release still match the public page.
pub(crate) async fn readback(
    app: &App,
    origin: &proofs::PaperOrigin<'_>,
    first: &str,
    pdf: &str,
    source: &str,
) -> Result<Option<String>> {
    let Some(work) = origin.work() else {
        return Ok(None);
    };
    let Ok(site) = site(app) else { return Ok(None) };
    let Some(row)=app.store.durable_collection(JOBS).find_one(doc!{
        "_id":work,"origin":site,"problem":origin.problem,"repository":origin.repository,"repoId":origin.id.to_string(),
        "target":origin.target,"first":first,"proof":origin.proof,"commit":origin.commit,
        "tex":origin.tex,"pdf":pdf,"source":source,"verified":{"$exists":true}
    }).await? else{return Ok(None)};
    let job: Value =
        serde_json::from_str(row.get_str("job").map_err(|_| CONFLICT)?).map_err(|_| CONFLICT)?;
    let doi = row.get_str("verified").map_err(|_| CONFLICT)?;
    let id = job["deposit_id"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or(CONFLICT)?;
    if job["phase"] != "published" || job["doi"] != doi || doi != format!("10.5281/zenodo.{id}") {
        return Err(CONFLICT);
    }
    Ok(Some(doi.to_owned()))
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
    Pause,
    Verified(String),
}

// verus-boundary 2c3f95ce9c06b84678dc7377d472424bf12d9e650d6b9a64d58dcd6277e9cb07 Resolve approved originals, reconcile the one durable operation, then persist a public citation only after complete verification.
pub(super) async fn publish(app: &App, b: &Submission, id: &str) -> Result<Outcome> {
    let (r, enabled) = receipt(app, id, &b.account).await?;
    if !enabled || r.approval.uploader != b.uploader {
        return Err(DENIED);
    }
    r.validate(app)?;
    let w = &r.approval.work;
    let (pdf, source) = solution_paper::originals(app, w, &b.account).await?;
    let mut journal = Journal::load(app, b, id, w).await?;
    let selector = journal.selector.clone();
    let previous = journal.previous.as_ref();
    if previous.is_none_or(|j| j["cursor"] == 0 && j["phase"] != "uncertain")
        && !publication::unique(w).await
    {
        return Ok(Outcome::Stop("blocked"));
    }
    let (doi, revision) = if let Some(done) = previous.filter(|j| j["phase"] == "published") {
        let doi = done["doi"].as_str().ok_or(CONFLICT)?;
        let record = done["deposit_id"]
            .as_u64()
            .filter(|v| *v > 0)
            .ok_or(CONFLICT)?;
        if doi != format!("10.5281/zenodo.{record}")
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
        let (result, revision, token) = tokio::task::spawn_blocking(move || {
            let check = |publishing| {
                handle
                    .block_on(active(&a, &copy, &edition, &token, publishing))
                    .map_err(|_| rdm::Error::Dependency("authorization changed"))
            };
            let result = rdm::deposit(
                &token,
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
        let doi = match result {
            Ok(doi) => doi,
            Err(rdm::Error::Rejected(401 | 403)) => {
                grant::invalidate(app, &token).await;
                return Ok(Outcome::Pause);
            }
            Err(rdm::Error::Uncertain(_)) => return Ok(Outcome::Stop("uncertain")),
            Err(rdm::Error::Conflict(_)) => return Ok(Outcome::Stop("duplicate")),
            Err(_) => return Ok(Outcome::Stop("blocked")),
        };
        (doi, revision)
    };
    if !publication::verified(w, &doi).await {
        return Ok(Outcome::Stop("checking"));
    }
    solution_paper::originals(app, w, &b.account).await?;
    let mut filter = selector;
    filter.extend(
        doc! {"revision":revision,"$or":[{"verified":{"$exists":false}},{"verified":&doi}]},
    );
    let saved = app
        .store
        .durable_collection(JOBS)
        .update_one(filter, doc! {"$set":{"verified":&doi}})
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

// verus-boundary 8f2b66f81a4fe5587776d653b20a352cf818955cbe6770d4cd54d38ac6c530cd Consume a durable submission once, preserving untouched items on platform failure and the original handle on restart.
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
            publish(app, &b, id)
                .await
                .unwrap_or(Outcome::Stop("blocked"))
        };
        let (label, doi) = match outcome {
            Outcome::Verified(doi) => ("verified", Some(doi)),
            Outcome::Pause => {
                paused = true;
                ("blocked", None)
            }
            Outcome::Stop(reason) => (reason, None),
        };
        complete &= doi.is_some();
        state(app, &b, id, label, doi.as_deref()).await?;
    }
    if complete {
        app.store
            .durable_collection(BATCHES)
            .update_one(b.filter(), doc! {"$set":{"done":true,"queued":false}})
            .await?;
    }
    Ok(())
}

// verus-boundary b1450cee4a4679076569f97ec6eeb441d92542c3c56e2023174241b01fe440e5 Drain only explicitly queued submissions for this site on process start or an event, then block on the host notification.
pub(crate) async fn run_pending(app: &App) {
    loop {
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
                if process(app, batch).await.is_err() {
                    tracing::warn!(event = "zenodo_submission_unavailable");
                }
            }
        }
        app.zenodo_wakeup.notified().await;
    }
}

#[cfg(test)]
#[path = "../../tests/zenodo_ledger.rs"]
mod tests;
