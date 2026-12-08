use summer::tracing;
pub(crate) mod github;
mod target;
pub(crate) use target::{complete_review_packets, publication_manuscript};

use crate::{problem_ids, publishing::Frozen};
use futures_util::TryStreamExt;
use github::{
    Failure, FailureCode, GitHub, HookAddress, HookCheck, HookRejectionReason, ReadSession,
    Repository, Session, TemplatePin, WorkflowHook,
};
use kameo::{
    actor::{ActorRef, Spawn},
    error::Infallible,
    message::{Context, Message},
    Actor,
};
use mongodb::{
    bson::{doc, oid::ObjectId, serialize_to_document, DateTime, Document},
    options::{CollectionOptions, IndexOptions, ReturnDocument, WriteConcern},
    Collection, Database, IndexModel,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::{cell::Cell, time::Duration};
use tokio::sync::{Notify, OnceCell};
use tokio::time::Instant;
use url::Url;

pub use github::ConfigError;
#[cfg(test)]
pub(crate) use github::PROOF_GATE_CONTEXT;
pub(crate) use github::{ProofAccess, ORGANIZATION};
const CREATION_PREFIX: &str = "Lean4Human publication ";
const PUBLISHER_WORKER: &str = "publication-completion";
const PUBLISHER_LEASE_MS: i64 = 120_000;
const PUBLISHER_RENEW_INTERVAL: Duration = Duration::from_secs(30);
const PUBLISHER_LEASE_GUARD: Duration = Duration::from_secs(90);
const PUBLISHER_RECOVERY_INTERVAL: Duration = Duration::from_secs(60);
const PUBLISHER_DEFERRAL_RETRY: Duration = Duration::from_secs(5);

pub struct ProblemProvisioner {
    problems: Collection<Publication>,
    github: Option<GitHub>,
    publisher_wakeup: Notify,
    pending_publisher_index: OnceCell<()>,
    publisher_workers: Collection<Document>,
}

pub(crate) struct PublisherWorker {
    app: crate::App,
    owner: ObjectId,
    pending_reset: Option<DateTime>,
}

pub(crate) struct VerifyPublisherInbox;

impl Actor for PublisherWorker {
    type Args = crate::App;
    type Error = Infallible;

    async fn on_start(app: Self::Args, _: ActorRef<Self>) -> Result<Self, Infallible> {
        Ok(Self {
            app,
            owner: ObjectId::new(),
            pending_reset: None,
        })
    }
}

impl Message<VerifyPublisherInbox> for PublisherWorker {
    type Reply = Result<Option<Duration>, ResumeError>;

    async fn handle(
        &mut self,
        _: VerifyPublisherInbox,
        _: &mut Context<Self, Self::Reply>,
    ) -> Self::Reply {
        let start = Instant::now();
        let app = self.app.clone();
        let provisioner = &app.problem_provisioner;
        let claim = tokio::time::timeout_at(
            start + PUBLISHER_LEASE_GUARD,
            provisioner.claim_publisher_worker(self.owner),
        )
        .await
        .map_err(|_| ResumeError::Database)
        .flatten();
        // A failed write must not let this actor submit another provider request.
        // Claiming first keeps the lease alive between retries on a healthy MongoDB.
        if self.pending_reset.is_some() {
            return Ok(Some(self.persist_reset().await));
        }
        let (acquired, row) = claim?;
        if !acquired {
            let delay = row
                .get_datetime("deferredUntil")
                .ok()
                .map_or(PUBLISHER_RECOVERY_INTERVAL, |until| until_reset(*until));
            return Ok(Some(delay));
        }
        PUBLISHER_RETRY_AT
            .scope(Cell::new(None), async {
                let execution = async {
                    provisioner.process_pending_publishers().await?;
                    if publisher_retry_at().is_none() {
                        crate::papers::execution::deliver_pending(&app)
                            .await
                            .map_err(|error| {
                                tracing::error!(
                                    event = "paper_plan_delivery_failed",
                                    code = error.1
                                );
                                ResumeError::Database
                            })?;
                    }
                    Ok(())
                };
                let renew = provisioner.maintain_publisher_lease(self.owner, start);
                let result = tokio::select! {
                    biased;
                    error = renew => Err(error),
                    result = execution => result,
                };
                if let Some(reset) = publisher_retry_at() {
                    let until = DateTime::from_millis(reset.saturating_mul(1000));
                    // The provider's deadline belongs to the installation. A response can be
                    // recorded by its observer even if that observer no longer holds the lease.
                    self.pending_reset = Some(until);
                    return Ok(Some(self.persist_reset().await));
                }
                result?;
                Ok(None)
            })
            .await
    }
}

impl PublisherWorker {
    async fn persist_reset(&mut self) -> Duration {
        let until = self.pending_reset.expect("observed provider reset");
        for _ in 0..2 {
            let saved = tokio::time::timeout(
                PUBLISHER_DEFERRAL_RETRY,
                self.app.problem_provisioner.defer_publisher_work(until),
            )
            .await;
            if matches!(saved, Ok(Ok(()))) {
                self.pending_reset = None;
                return until_reset(until);
            }
            tracing::warn!(event = "publisher_completion_deferral_pending",
                rate_limit_reset = until.timestamp_millis() / 1000, outcome = ?saved);
        }
        PUBLISHER_DEFERRAL_RETRY
    }
}

tokio::task_local! {
    static PUBLISHER_RETRY_AT: Cell<Option<i64>>;
}

pub(crate) fn publisher_retry_at() -> Option<i64> {
    PUBLISHER_RETRY_AT.try_with(Cell::get).ok().flatten()
}

fn note_publisher_rate_limit(until: i64) {
    let _ = PUBLISHER_RETRY_AT.try_with(|deadline| {
        deadline.set(Some(
            deadline.get().map_or(until, |current| current.max(until)),
        ));
    });
}

fn until_reset(until: DateTime) -> Duration {
    let millis = until
        .timestamp_millis()
        .saturating_sub(DateTime::now().timestamp_millis());
    Duration::from_millis(millis.clamp(1000, 3_600_000) as u64)
}

#[derive(Debug)]
pub enum ResumeError {
    Database,
    NotPublished,
    Changed,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Publication {
    #[serde(rename = "_id")]
    id: ObjectId,
    problem_id: String,
    provisioning: Option<Status>,
    repository: Option<VerifiedRepository>,
    frozen: Option<Frozen>,
    source_review: Option<crate::publishing::SourceReview>,
}

impl Publication {
    fn repository_name(&self, filter: &mut Document) -> Option<String> {
        if !problem_ids::valid(&self.problem_id) {
            return None;
        }
        filter.insert("problemId", &self.problem_id);
        Some(self.problem_id.clone())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Status {
    revision: i64,
    #[serde(flatten)]
    checkpoint: Checkpoint,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Failure>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(
    tag = "step",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum Checkpoint {
    Preparing,
    CreatingRepository {
        intent: Intent,
    },
    VerifyingInitialTree {
        intent: Intent,
        repository_id: String,
    },
    ConfiguringWorkflowHook {
        intent: Intent,
        verified: Box<VerifiedRepository>,
        url: Url,
    },
    AwaitingTarget {
        intent: Intent,
        workflow_hook_id: Option<String>,
    },
    Ready {
        intent: Intent,
        workflow_hook_id: String,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Intent {
    owner_id: String,
    template: TemplatePin,
    description: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct VerifiedRepository {
    id: String,
    installation_id: String,
    url: String,
    default_branch: String,
    initial_commit_sha: String,
    initial_tree_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publication_commit_sha: Option<String>,
}

pub(crate) use target::{
    lean_file, paper_policy, publication_url, review_material_urls, PaperPolicy, PublisherRun,
    CHECKER, FORK_CHECKER, MODULE_CACHE_CHECKER, ORIGINAL_EVENT_CHECKER, PAPER_POLICIES,
    PROOF_WORKFLOW, PUBLISH_WORKFLOW, RUN_UPSTREAM_CHECKER, SITE_REVIEW_CHECKER, UPDATE_CHECKER,
    VERIFIED_FORK_CHECKER,
};

impl ProblemProvisioner {
    pub(crate) async fn proof_access(
        &self,
        installation: &str,
        repository: u64,
    ) -> Result<ProofAccess<'_>, Failure> {
        self.github
            .as_ref()
            .ok_or(FailureCode::GithubAppNotConfigured)?
            .proof_access(installation, repository)
            .await
    }

    pub(crate) fn configured(&self) -> bool {
        self.github.is_some()
    }

    pub fn new(db: &Database, settings: &crate::Settings) -> Result<Self, ConfigError> {
        let options = CollectionOptions::builder()
            .write_concern(
                WriteConcern::builder()
                    .w(mongodb::options::Acknowledgment::Majority)
                    .journal(true)
                    .build(),
            )
            .build();
        Ok(Self {
            problems: db.collection_with_options("proofProblems", options.clone()),
            github: GitHub::new(settings)?,
            publisher_wakeup: Notify::new(),
            pending_publisher_index: OnceCell::new(),
            publisher_workers: db.collection_with_options("problemPublicationWorkers", options),
        })
    }

    /// Resume old topic subscriptions once on startup. Save completion only after
    /// the hook is live and open PRs from before the subscription were reconciled.
    pub(crate) async fn migrate_proof_hooks(&self, app: &crate::App) {
        let Some(github) = self.github.as_ref() else {
            return;
        };
        let documents = self.problems.clone_with_type::<Document>();
        let mut pending = crate::problems::ready();
        pending.insert("provisioning.step", "ready");
        pending.insert("provisioning.pullRequestsReconciled", doc! {"$ne": true});
        let result: mongodb::error::Result<()> = async {
            let mut topics = documents.find(pending.clone()).projection(doc!{
                "problemId":1, "repository":1, "target":1, "provisioning":1
            }).await?;
            while let Some(topic) = topics.try_next().await? {
                let name = topic.get_str("problemId").unwrap_or("unknown");
                let prepare = async {
                    let invalid_checkpoint = || Failure::hook_rejected(
                        FailureCode::WorkflowHookConflict, HookCheck::Checkpoint,
                        HookRejectionReason::InvalidCheckpoint, None, None, None, None,
                    );
                    let registration: Publication = mongodb::bson::deserialize_from_document(topic.clone())
                        .map_err(|_| invalid_checkpoint())?;
                    let Some(Status { revision, checkpoint: Checkpoint::Ready { intent, workflow_hook_id }, .. }) = registration.provisioning
                        else { return Err(invalid_checkpoint()); };
                    let verified = registration.repository.ok_or(FailureCode::RepositoryConflict)?;
                    github.ensure_proof_hook_events(&verified, &workflow_hook_id, &intent).await?;
                    let mut snapshot = pending.clone();
                    snapshot.extend(doc! {"_id": registration.id, "problemId": name,
                        "provisioning.revision": revision, "provisioning.workflowHookId": workflow_hook_id,
                        "repository.id": verified.id, "repository.installationId": verified.installation_id});
                    Ok::<_, Failure>(snapshot)
                }.await;
                let snapshot = match prepare {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        let hook = error.hook_rejection;
                        tracing::warn!(
                            event = "proof_webhook_migration_pending",
                            code = ?error.code,
                            hook_check = hook.map(|hook| tracing::field::debug(hook.check)),
                            hook_rejection = hook.map(|hook| tracing::field::debug(hook.reason)),
                            hook_address = hook.and_then(|hook| hook.address).map(tracing::field::debug),
                            repository_id = hook.and_then(|hook| hook.repository_id),
                            installation_id = hook.and_then(|hook| hook.installation_id),
                            hook_id = hook.and_then(|hook| hook.hook_id),
                        );
                        continue;
                    }
                };
                if let Err(error) = crate::proofs::reconcile_open_proof_pulls(app, &topic).await {
                    tracing::warn!(event = "proof_pull_reconciliation_pending", code = error.1);
                    continue;
                }
                documents.update_one(snapshot, doc!{"$set":{"provisioning.pullRequestsReconciled":true}}).await?;
            }
            Ok(())
        }.await;
        if result.is_err() {
            tracing::error!(
                event = "proof_webhook_migration_failed",
                code = "database_unavailable"
            );
        }
    }

    /// Start only while no provider checkpoint has been recorded. A retry of an intake
    /// interrupted before its first step may race the original caller.
    pub(crate) async fn start(&self, id: ObjectId) -> Result<Status, ResumeError> {
        self.run_publication(id, true).await
    }

    /// An explicit retry resumes the persisted step for that same MongoDB object.
    pub async fn resume(&self, id: ObjectId) -> Result<Status, ResumeError> {
        self.run_publication(id, false).await
    }

    async fn run_publication(
        &self,
        id: ObjectId,
        only_unstarted: bool,
    ) -> Result<Status, ResumeError> {
        let mut filter = problem_ids::assigned_filter();
        filter.extend(doc! {
            "_id": id,
            "stage": {"$in": ["queued", "provisioning", "failed"]},
        });
        filter.extend(crate::publishing::source_correction_idle());
        let publication = self
            .problems
            .find_one(filter.clone())
            .projection(doc! {"problemId": 1, "provisioning": 1, "repository": 1, "frozen": 1, "sourceReview": 1})
            .await
            .map_err(|_| ResumeError::Database)?
            .ok_or(ResumeError::NotPublished)?;
        let name = publication
            .repository_name(&mut filter)
            .ok_or(ResumeError::NotPublished)?;
        let status = match publication.provisioning {
            Some(_) if only_unstarted => return Err(ResumeError::Changed),
            Some(status) => {
                filter.insert("provisioning.revision", status.revision);
                status
            }
            None => {
                filter.insert("provisioning", doc! {"$exists": false});
                Status {
                    revision: 0,
                    checkpoint: Checkpoint::Preparing,
                    error: None,
                }
            }
        };
        let mut attempt = Attempt {
            service: self,
            name,
            filter,
            status,
            frozen: publication.frozen,
            source_review: publication.source_review,
        };
        match attempt.run(publication.repository).await {
            Ok(status) => Ok(status),
            Err(AttemptError::State(error)) => Err(error),
            Err(AttemptError::GitHub(error)) => attempt.record_failure(error).await,
        }
    }

    /// Persist the authenticated event against the exact publication checkpoint before acknowledging.
    pub(crate) async fn publisher_completed(
        &self,
        repository_id: u64,
        installation_id: Option<u64>,
        run: PublisherRun<'_>,
        review_branch: Option<&str>,
    ) -> Result<bool, ResumeError> {
        if !self.configured() {
            return Ok(false);
        }
        let mut filter = publisher_filter();
        filter.insert("repository.id", repository_id.to_string());
        if let Some(installation_id) = installation_id {
            filter.insert("repository.installationId", installation_id.to_string());
        }
        let Some(publisher) = self.publisher_attempt(filter).await? else {
            return Ok(false);
        };
        if let Some(branch) = review_branch {
            let Some(review) = publisher.attempt.source_review.as_ref() else {
                return Ok(false);
            };
            if target::source_review_branch(review).map_err(|_| ResumeError::Database)? != branch {
                return Ok(false);
            }
        }
        let pending = serialize_to_document(&PendingPublisher {
            name: publisher.attempt.name,
            revision: publisher.attempt.status.revision,
            repository_id: repository_id.to_string(),
            installation_id: publisher.verified.installation_id,
            publication_commit_sha: publisher
                .verified
                .publication_commit_sha
                .ok_or(ResumeError::Database)?,
            workflow_hook_id: publisher.hook_id,
            run_id: run.id.to_string(),
            run_attempt: run.attempt,
            workflow_id: run.workflow.to_string(),
            head: run.head.to_owned(),
            event: run.event.to_owned(),
        })
        .map_err(|_| ResumeError::Database)?;
        let result = self
            .problems
            .update_one(
                publisher.attempt.filter,
                doc! {"$addToSet": {"pendingPublisherRuns": pending}},
            )
            .await
            .map_err(|_| ResumeError::Database)?;
        if result.matched_count == 1 {
            self.publisher_wakeup.notify_one();
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn claim_publisher_worker(
        &self,
        owner: ObjectId,
    ) -> Result<(bool, Document), ResumeError> {
        let claim = ObjectId::new();
        let eligible = doc! {"$and": [
            {"$lte": [{"$ifNull": ["$deferredUntil", null]}, "$$NOW"]},
            {"$or": [
                {"$eq": ["$owner", owner]},
                {"$lte": [{"$ifNull": ["$leaseUntil", null]}, "$$NOW"]}
            ]}
        ]};
        let lease = doc! {"owner": owner, "claim": claim, "deferredUntil": null,
        "leaseUntil": {"$add": ["$$NOW", PUBLISHER_LEASE_MS]}};
        let row = self
            .publisher_workers
            .find_one_and_update(
                doc! {"_id": PUBLISHER_WORKER},
                vec![doc! {"$replaceWith": {"$cond": [eligible,
                    {"$mergeObjects": ["$$ROOT", lease]},
                    "$$ROOT"
                ]}}],
            )
            .upsert(true)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|_| ResumeError::Database)?
            .ok_or(ResumeError::Database)?;
        Ok((row.get_object_id("claim").ok() == Some(claim), row))
    }

    async fn maintain_publisher_lease(&self, owner: ObjectId, mut renewed: Instant) -> ResumeError {
        loop {
            tokio::time::sleep_until(renewed + PUBLISHER_RENEW_INTERVAL).await;
            let deadline = renewed + PUBLISHER_LEASE_GUARD;
            renewed = Instant::now();
            let renewal = self.publisher_workers.update_one(
                doc! {"_id": PUBLISHER_WORKER, "owner": owner,
                "$expr": {"$gt": ["$leaseUntil", "$$NOW"]}},
                vec![doc! {"$set": {"leaseUntil": {"$add": ["$$NOW", PUBLISHER_LEASE_MS]}}}],
            );
            match tokio::time::timeout_at(deadline, renewal).await {
                Ok(Ok(reply)) if reply.matched_count == 1 => {}
                Ok(Ok(_)) => return ResumeError::Changed,
                _ => return ResumeError::Database,
            }
        }
    }

    async fn defer_publisher_work(&self, until: DateTime) -> Result<(), ResumeError> {
        let result = self
            .publisher_workers
            .update_one(
                doc! {"_id": PUBLISHER_WORKER},
                doc! {"$max": {"deferredUntil": until}},
            )
            .await
            .map_err(|_| ResumeError::Database)?;
        if result.matched_count != 1 {
            return Err(ResumeError::Changed);
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn publisher_actor_cycle(app: &crate::App) -> Option<Duration> {
        let actor = PublisherWorker::spawn(app.clone());
        let result = actor.ask(VerifyPublisherInbox).await.unwrap();
        actor.stop_gracefully().await.unwrap();
        actor.wait_for_shutdown().await;
        result
    }

    /// Run one elected publisher actor across API replicas.
    pub(crate) async fn run_pending_publishers(app: &crate::App) {
        let provisioner = &app.problem_provisioner;
        if !provisioner.configured() {
            std::future::pending::<()>().await;
        }
        let actor = PublisherWorker::prepare();
        let worker = actor.actor_ref().clone();
        let drive = async {
            loop {
                match worker.ask(VerifyPublisherInbox).await {
                    Ok(Some(delay)) => {
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    Ok(None) => {}
                    Err(error) => {
                        tracing::error!(event = "publisher_completion_recovery_failed", code = ?error);
                    }
                }
                tokio::select! {
                    _ = provisioner.publisher_wakeup.notified() => {},
                    _ = tokio::time::sleep(PUBLISHER_RECOVERY_INTERVAL) => {},
                }
            }
        };
        tokio::select! {
            result = actor.run(app.clone()) => {
                tracing::error!(event = "publisher_completion_actor_stopped", success = result.is_ok());
            }
            _ = drive => unreachable!(),
        }
        std::future::pending::<()>().await;
    }

    #[cfg(test)]
    pub(crate) async fn verify_pending_publishers(&self) -> Result<Option<i64>, ResumeError> {
        PUBLISHER_RETRY_AT
            .scope(Cell::new(None), async {
                self.process_pending_publishers().await?;
                Ok(publisher_retry_at())
            })
            .await
    }

    async fn process_pending_publishers(&self) -> Result<(), ResumeError> {
        let Some(github) = &self.github else {
            return Ok(());
        };
        // Most publications have no pending event. Recover only indexed inbox entries.
        self.pending_publisher_index
            .get_or_try_init(|| async {
                self.problems
                    .create_index(
                        IndexModel::builder()
                            .keys(doc! {"pendingPublisherRuns.runId": 1})
                            .options(IndexOptions::builder().sparse(true).build())
                            .build(),
                    )
                    .await
                    .map(|_| ())
                    .map_err(|_| ResumeError::Database)
            })
            .await?;
        let mut pending = self
            .problems
            .clone_with_type::<PendingPublication>()
            .find(doc! {"pendingPublisherRuns.runId": {"$exists": true}})
            .projection(doc! {"pendingPublisherRuns": 1})
            .await
            .map_err(|_| ResumeError::Database)?;
        while let Some(publication) = pending
            .try_next()
            .await
            .map_err(|_| ResumeError::Database)?
        {
            for saved in publication.runs {
                let snapshot: PendingPublisher =
                    mongodb::bson::deserialize_from_document(saved.clone())
                        .map_err(|_| ResumeError::Database)?;
                let mut filter = publisher_filter();
                filter.extend(doc! {
                    "_id": publication.id,
                    "provisioning.revision": snapshot.revision,
                    "provisioning.workflowHookId": &snapshot.workflow_hook_id,
                    "repository.id": &snapshot.repository_id,
                    "repository.installationId": &snapshot.installation_id,
                    "repository.publicationCommitSha": &snapshot.publication_commit_sha,
                    "pendingPublisherRuns": &saved,
                });
                if let Some(publisher) = self
                    .publisher_attempt(filter)
                    .await?
                    .filter(|publisher| publisher.attempt.name == snapshot.name)
                {
                    publisher.verify(github, &snapshot).await?;
                    if publisher_retry_at().is_some() {
                        // Keep the original signed event for verification after the reset.
                        return Ok(());
                    }
                }
                // Keep the snapshot until the read finishes. Cancellation or a database
                // failure before this write leaves it available for recovery.
                self.problems
                    .update_one(
                        doc! {"_id": publication.id},
                        doc! {"$pull": {"pendingPublisherRuns": saved}},
                    )
                    .await
                    .map_err(|_| ResumeError::Database)?;
            }
        }
        Ok(())
    }

    pub(crate) async fn validate_review(
        &self,
        id: ObjectId,
        review: &mut crate::publishing::SourceReview,
    ) -> Result<(), crate::JsonError> {
        let mut filter = publisher_filter();
        filter.insert("_id", id);
        let pending = self
            .publisher_attempt(filter)
            .await
            .map_err(|_| crate::publishing::BAD_DATA)?
            .ok_or(crate::ApiError(
                reqwest::StatusCode::CONFLICT,
                "problem_not_awaiting_review",
            ))?;
        let github = self.github.as_ref().ok_or(crate::ApiError(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            "github_app_not_configured",
        ))?;
        let repo_id = pending
            .verified
            .id
            .parse()
            .map_err(|_| crate::publishing::BAD_DATA)?;
        let unavailable = crate::ApiError(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            "review_repository_unavailable",
        );
        let reader = github
            .target_access(&pending.verified.installation_id, repo_id)
            .await
            .map_err(|_| unavailable)?;
        let repository = pending
            .attempt
            .read_repository(&reader, &pending.intent, &pending.verified)
            .await
            .map_err(|_| unavailable)?;
        target::validate_review(
            &reader,
            &repository,
            &pending.verified,
            &pending.frozen,
            review,
        )
        .await
    }

    pub(crate) async fn check_source_correction(
        &self,
        filter: Document,
        corrected: &Frozen,
    ) -> crate::Result<()> {
        let pending = self
            .publisher_attempt(filter)
            .await
            .map_err(|_| crate::publishing::BAD_DATA)?
            .ok_or(crate::publishing::SOURCE_CORRECTION_CONFLICT)?;
        let github = self.github.as_ref().ok_or(crate::ApiError(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            "github_app_not_configured",
        ))?;
        let unavailable = crate::ApiError(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            "review_repository_unavailable",
        );
        let repo_id = pending
            .verified
            .id
            .parse()
            .map_err(|_| crate::publishing::BAD_DATA)?;
        let reader = github
            .target_access(&pending.verified.installation_id, repo_id)
            .await
            .map_err(|_| unavailable)?;
        let repository = pending
            .attempt
            .read_repository(&reader, &pending.intent, &pending.verified)
            .await
            .map_err(|_| unavailable)?;
        target::check_source_correction(
            &reader,
            &repository,
            &pending.verified,
            &pending.frozen,
            corrected,
        )
        .await
        .map_err(|failure| match failure.code {
            FailureCode::TargetReadUnavailable => unavailable,
            _ => crate::publishing::SOURCE_CORRECTION_CONFLICT,
        })
    }

    pub(crate) async fn apply_source_correction(
        &self,
        filter: Document,
        corrected: &Frozen,
        digest: &str,
    ) -> Result<String, Failure> {
        let pending = self
            .publisher_attempt(filter)
            .await
            .map_err(|_| FailureCode::TargetReadUnavailable)?
            .ok_or(FailureCode::TargetWorkspaceConflict)?;
        let github = self
            .github
            .as_ref()
            .ok_or(FailureCode::GithubAppNotConfigured)?;
        let session = github.installation().await?;
        if session.owner_id != pending.intent.owner_id
            || session.installation_id != pending.verified.installation_id
        {
            return Err(FailureCode::InstallationScope.into());
        }
        let repository = pending
            .attempt
            .read_repository(&session.reader, &pending.intent, &pending.verified)
            .await?;
        target::apply_source_correction(
            &session,
            &repository,
            &pending.verified,
            &pending.frozen,
            corrected,
            digest,
        )
        .await
    }

    async fn publisher_attempt(
        &self,
        mut filter: Document,
    ) -> Result<Option<PublisherAttempt<'_>>, ResumeError> {
        let mut matches = self
            .problems
            .find(filter.clone())
            .limit(2)
            .projection(doc! {"problemId": 1, "provisioning": 1, "repository": 1, "frozen": 1, "sourceReview": 1})
            .await
            .map_err(|_| ResumeError::Database)?;
        let Some(publication) = matches
            .try_next()
            .await
            .map_err(|_| ResumeError::Database)?
        else {
            return Ok(None);
        };
        if matches
            .try_next()
            .await
            .map_err(|_| ResumeError::Database)?
            .is_some()
        {
            return Err(ResumeError::Database);
        }
        let Some(name) = publication.repository_name(&mut filter) else {
            return Ok(None);
        };
        let Publication {
            id,
            provisioning: Some(status),
            repository: Some(verified),
            frozen: Some(frozen),
            ..
        } = publication
        else {
            return Ok(None);
        };
        let Checkpoint::AwaitingTarget {
            intent,
            workflow_hook_id: Some(hook_id),
        } = status.checkpoint.clone()
        else {
            return Ok(None);
        };
        if hook_id.parse::<u64>().ok().filter(|id| *id > 0).is_none()
            || frozen.lean_statement.trim().is_empty()
        {
            return Ok(None);
        }
        filter.insert("_id", id);
        filter.insert("provisioning.revision", status.revision);
        filter.insert(
            "repository.installationId",
            verified.installation_id.clone(),
        );
        filter.insert(
            "repository.publicationCommitSha",
            verified.publication_commit_sha.as_deref(),
        );
        filter.insert("provisioning.workflowHookId", hook_id.clone());
        let attempt = Attempt {
            service: self,
            name,
            filter,
            status,
            frozen: None,
            source_review: publication.source_review,
        };
        Ok(Some(PublisherAttempt {
            attempt,
            verified,
            frozen,
            intent,
            hook_id,
        }))
    }
}

fn awaiting_target_filter() -> Document {
    let mut filter = problem_ids::assigned_filter();
    filter.extend(doc! {
        "stage": {"$in": ["provisioning", "failed"]},
        "provisioning.step": "awaiting_target",
        "provisioning.workflowHookId": {"$type": "string"},
        "repository.publicationCommitSha": {"$type": "string"},
    });
    filter
}

fn publisher_filter() -> Document {
    let mut filter = awaiting_target_filter();
    filter.extend(crate::publishing::source_correction_idle());
    filter
}

pub(crate) fn source_correction_filter() -> Document {
    let mut filter = awaiting_target_filter();
    filter.extend(doc! {
        "sourceReview": {"$exists": false},
        "target": {"$exists": false},
    });
    filter
}

#[derive(Deserialize)]
struct PendingPublication {
    #[serde(rename = "_id")]
    id: ObjectId,
    #[serde(rename = "pendingPublisherRuns")]
    runs: Vec<Document>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingPublisher {
    name: String,
    revision: i64,
    repository_id: String,
    installation_id: String,
    publication_commit_sha: String,
    workflow_hook_id: String,
    run_id: String,
    run_attempt: i64,
    workflow_id: String,
    head: String,
    event: String,
}

struct PublisherAttempt<'a> {
    attempt: Attempt<'a>,
    verified: VerifiedRepository,
    frozen: Frozen,
    intent: Intent,
    hook_id: String,
}

impl PublisherAttempt<'_> {
    fn log_failure(&self, saved: &PendingPublisher, error: &Failure) {
        let reset = publisher_retry_at();
        let hook = error.hook_rejection;
        tracing::warn!(
            event = "publisher_completion_verification_failed",
            problem_id = self.attempt.name,
            run_id = saved.run_id,
            run_attempt = saved.run_attempt,
            error_code = ?error.code,
            http_status = error.http_status().map(|status| status.as_u16()),
            github_request_id = error.request_id(),
            hook_check = hook.map(|hook| tracing::field::debug(hook.check)),
            hook_rejection = hook.map(|hook| tracing::field::debug(hook.reason)),
            hook_address = hook.and_then(|hook| hook.address).map(tracing::field::debug),
            repository_id = hook.and_then(|hook| hook.repository_id),
            installation_id = hook.and_then(|hook| hook.installation_id),
            hook_id = hook.and_then(|hook| hook.hook_id),
            rate_limit_reset = reset,
        );
    }

    async fn verify(self, github: &GitHub, saved: &PendingPublisher) -> Result<(), ResumeError> {
        // A signed review-branch completion only wakes a previously authorized operation.
        // Delivery independently checks the exact PR, head and successful jobs from GitHub.
        if matches!(saved.event.as_str(), "pull_request" | "pull_request_target") {
            if self.attempt.source_review.is_some() {
                let id = self
                    .attempt
                    .filter
                    .get_object_id("_id")
                    .map_err(|_| ResumeError::Database)?;
                let status = self.attempt.service.resume(id).await?;
                if let Some(error) = status.error.as_ref() {
                    self.log_failure(saved, error);
                }
            }
            return Ok(());
        }
        let repository_id = saved
            .repository_id
            .parse::<u64>()
            .map_err(|_| ResumeError::Database)?;
        let run = PublisherRun {
            id: saved.run_id.parse().map_err(|_| ResumeError::Database)?,
            attempt: saved.run_attempt,
            workflow: saved
                .workflow_id
                .parse()
                .map_err(|_| ResumeError::Database)?,
            head: &saved.head,
            event: &saved.event,
        };
        // An incoming run can only read an already initialized publication.
        let read = async {
            let reader = github
                .evidence_access(&self.verified.installation_id, repository_id)
                .await?;
            let repository = self
                .attempt
                .read_repository(&reader, &self.intent, &self.verified)
                .await?;
            let lean = target::lean_file(&self.frozen);
            let target = target::read_after_publisher(
                &reader,
                &repository,
                &self.verified,
                &run,
                &self.frozen,
                &lean,
                self.attempt.source_review.as_ref(),
            )
            .await?;
            Ok::<_, Failure>((repository, target))
        };
        let (repository, mut target) = match read.await {
            Ok((repository, Some(target))) => (repository, target),
            Ok((_, None)) => return Ok(()),
            Err(error) => {
                self.log_failure(saved, &error);
                return Ok(());
            }
        };
        let ruleset = async {
            github
                .ensure_proof_hook_events(&self.verified, &self.hook_id, &self.intent)
                .await?;
            github
                .ensure_proof_ruleset(
                    &self.verified.installation_id,
                    &repository,
                    &target.baseline_sha,
                )
                .await
        }
        .await;
        match ruleset {
            Ok(id) => target.proof_ruleset_id = Some(id.to_string()),
            Err(error) => {
                self.log_failure(saved, &error);
                return match self.attempt.record_failure(error).await {
                    Ok(_) | Err(ResumeError::Changed) => Ok(()),
                    Err(error) => Err(error),
                };
            }
        }
        match self
            .attempt
            .mark_ready(self.intent, self.hook_id, target)
            .await
        {
            Ok(_) | Err(ResumeError::Changed) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

struct Attempt<'a> {
    service: &'a ProblemProvisioner,
    name: String,
    filter: mongodb::bson::Document,
    status: Status,
    frozen: Option<Frozen>,
    source_review: Option<crate::publishing::SourceReview>,
}

enum AttemptError {
    State(ResumeError),
    GitHub(Failure),
}

impl From<ResumeError> for AttemptError {
    fn from(error: ResumeError) -> Self {
        Self::State(error)
    }
}

impl From<Failure> for AttemptError {
    fn from(error: Failure) -> Self {
        Self::GitHub(error)
    }
}

impl From<FailureCode> for AttemptError {
    fn from(error: FailureCode) -> Self {
        Self::GitHub(error.into())
    }
}

impl Attempt<'_> {
    async fn run(
        &mut self,
        saved_repository: Option<VerifiedRepository>,
    ) -> Result<Status, AttemptError> {
        let github = self
            .service
            .github
            .as_ref()
            .ok_or(FailureCode::GithubAppNotConfigured)?;
        let hook = github
            .workflow_hook
            .as_ref()
            .ok_or(FailureCode::WorkflowHookNotConfigured)?;
        let session = github.installation().await?;
        let (intent, repository, expected_id, just_created) = match self.status.checkpoint.clone() {
            Checkpoint::Preparing => {
                if session.reader.repository(&self.name).await?.is_some() {
                    return Err(FailureCode::RepositoryConflict.into());
                }
                let template = session.reader.template_pin().await?;
                let mut random = [0_u8; 16];
                SystemRandom::new()
                    .fill(&mut random)
                    .map_err(|_| FailureCode::CreationIdentityUnavailable)?;
                let description = format!(
                    "{CREATION_PREFIX}{}",
                    base64::Engine::encode(
                        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                        random
                    )
                );
                let intent = Intent {
                    owner_id: session.owner_id.clone(),
                    template,
                    description,
                };
                // Only the writer of the durable intent may submit this creation request.
                self.advance(Checkpoint::CreatingRepository {
                    intent: intent.clone(),
                })
                .await?;
                let repository = match session.generate(&self.name, &intent.description).await {
                    Ok(repository) => repository,
                    Err(error) if error.definitely_rejected() => {
                        return self
                            .persist(
                                self.transition(Checkpoint::Preparing, Some(error)),
                                None,
                                None,
                            )
                            .await
                            .map_err(Into::into);
                    }
                    Err(error) => return Err(error.into()),
                };
                (intent, repository, None, true)
            }
            Checkpoint::CreatingRepository { intent } => {
                if session.owner_id != intent.owner_id {
                    return Err(FailureCode::InstallationScope.into());
                }
                let repository = session
                    .reader
                    .existing_repository(&self.name, FailureCode::CreationUnconfirmed)
                    .await?;
                (intent, repository, None, false)
            }
            Checkpoint::VerifyingInitialTree {
                intent,
                repository_id,
            } => {
                if session.owner_id != intent.owner_id {
                    return Err(FailureCode::InstallationScope.into());
                }
                let repository = session
                    .reader
                    .existing_repository(&self.name, FailureCode::RepositoryUnavailable)
                    .await?;
                (intent, repository, Some(repository_id), false)
            }
            Checkpoint::ConfiguringWorkflowHook {
                intent,
                verified,
                url,
            } => {
                let address = hook.urls(&intent)?.classify(Some(url.as_str()));
                if address == HookAddress::Unrecognized {
                    return Err(Failure::hook_rejected(
                        FailureCode::WorkflowHookConflict,
                        HookCheck::Checkpoint,
                        HookRejectionReason::CallbackMismatch,
                        verified.id.parse().ok(),
                        verified.installation_id.parse().ok(),
                        None,
                        Some(address),
                    )
                    .into());
                }
                let repository = self
                    .verified_repository(&session, &intent, &verified)
                    .await?;
                return self
                    .finish_workflow_hook(&session, &repository, *verified, intent, &url, hook)
                    .await;
            }
            Checkpoint::AwaitingTarget {
                intent,
                workflow_hook_id,
            } => {
                // A publication created before hook provisioning already has initial-tree evidence.
                let verified = saved_repository.ok_or(FailureCode::RepositoryUnavailable)?;
                let repository = self
                    .verified_repository(&session, &intent, &verified)
                    .await?;
                if let Some(hook_id) = workflow_hook_id {
                    return Box::pin(self.finish_target(
                        &session,
                        &repository,
                        &verified,
                        intent,
                        hook_id,
                    ))
                    .await;
                }
                return self
                    .start_workflow_hook(&session, &repository, verified, intent, hook)
                    .await;
            }
            Checkpoint::Ready { .. } => return Err(ResumeError::NotPublished.into()),
        };

        self.check_identity(&repository, &intent, expected_id.as_deref())?;
        let repository_id = repository.id.to_string();
        if expected_id.is_none() {
            self.advance(Checkpoint::VerifyingInitialTree {
                intent: intent.clone(),
                repository_id: repository_id.clone(),
            })
            .await?;
        }
        let commit = if just_created {
            session
                .reader
                .initial_commit_after_creation(&repository)
                .await?
        } else {
            session.reader.initial_commit(&repository).await?
        };
        if !crate::publication_policy::initial_commit(
            commit.parents.len(),
            commit.commit.tree.sha == intent.template.tree_sha,
        ) {
            return Err(FailureCode::InitialTreeMismatch.into());
        }
        let verified = VerifiedRepository {
            id: repository_id,
            installation_id: session.installation_id.clone(),
            url: format!("https://github.com/{ORGANIZATION}/{}", self.name),
            default_branch: repository.default_branch.clone(),
            initial_commit_sha: commit.sha,
            initial_tree_sha: intent.template.tree_sha.clone(),
            publication_commit_sha: None,
        };
        self.start_workflow_hook(&session, &repository, verified, intent, hook)
            .await
    }

    async fn verified_repository(
        &self,
        session: &Session<'_>,
        intent: &Intent,
        verified: &VerifiedRepository,
    ) -> Result<Repository, AttemptError> {
        if session.owner_id != intent.owner_id
            || session.installation_id != verified.installation_id
        {
            return Err(FailureCode::InstallationScope.into());
        }
        Ok(self
            .read_repository(&session.reader, intent, verified)
            .await?)
    }

    async fn read_repository(
        &self,
        reader: &ReadSession<'_>,
        intent: &Intent,
        verified: &VerifiedRepository,
    ) -> Result<Repository, Failure> {
        let repository = reader
            .existing_repository(&self.name, FailureCode::RepositoryUnavailable)
            .await?;
        self.check_identity(&repository, intent, Some(&verified.id))?;
        Ok(repository)
    }

    async fn start_workflow_hook(
        &mut self,
        session: &Session<'_>,
        repository: &Repository,
        verified: VerifiedRepository,
        intent: Intent,
        hook: &WorkflowHook,
    ) -> Result<Status, AttemptError> {
        let url = hook.urls(&intent)?.current;
        self.advance(Checkpoint::ConfiguringWorkflowHook {
            intent: intent.clone(),
            verified: Box::new(verified.clone()),
            url: url.clone(),
        })
        .await?;
        self.finish_workflow_hook(session, repository, verified, intent, &url, hook)
            .await
    }

    async fn finish_workflow_hook(
        &mut self,
        session: &Session<'_>,
        repository: &Repository,
        verified: VerifiedRepository,
        intent: Intent,
        url: &Url,
        hook: &WorkflowHook,
    ) -> Result<Status, AttemptError> {
        let urls = hook.urls(&intent)?;
        let hook_id = session
            .ensure_workflow_hook(repository, url, hook, &urls)
            .await?
            .to_string();
        self.status = self
            .persist(
                self.transition(
                    Checkpoint::AwaitingTarget {
                        intent: intent.clone(),
                        workflow_hook_id: Some(hook_id.clone()),
                    },
                    None,
                ),
                Some(&verified),
                None,
            )
            .await?;
        self.filter
            .insert("provisioning.revision", self.status.revision);
        Box::pin(self.finish_target(session, repository, &verified, intent, hook_id)).await
    }

    async fn finish_target(
        &mut self,
        session: &Session<'_>,
        repository: &Repository,
        verified: &VerifiedRepository,
        intent: Intent,
        workflow_hook_id: String,
    ) -> Result<Status, AttemptError> {
        let frozen = self
            .frozen
            .as_ref()
            .filter(|frozen| !frozen.lean_statement.trim().is_empty())
            .ok_or(FailureCode::TargetFrozenInputUnavailable)?;
        let lean = target::lean_file(frozen);
        if verified.publication_commit_sha.is_none() {
            // The initialization push can start the template's Pages deployment.
            session.ensure_workflow_pages(repository).await?;
        }
        let workspace = target::initialize(session, repository, verified, frozen, &lean).await?;
        let awaiting = Checkpoint::AwaitingTarget {
            intent: intent.clone(),
            workflow_hook_id: Some(workflow_hook_id.clone()),
        };
        if verified.publication_commit_sha.is_none() {
            let mut verified = verified.clone();
            verified.publication_commit_sha = Some(workspace.publication_commit.clone());
            self.status = self
                .persist(
                    self.transition(awaiting.clone(), None),
                    Some(&verified),
                    None,
                )
                .await?;
            self.filter
                .insert("provisioning.revision", self.status.revision);
        }

        let workspace =
            target::register(session, repository, verified, workspace, frozen, &lean).await?;
        let github = self
            .service
            .github
            .as_ref()
            .ok_or(FailureCode::GithubAppNotConfigured)?;
        let reader = github
            .evidence_access(&verified.installation_id, repository.id)
            .await?;
        if let Some(review) = self.source_review.as_ref() {
            target::deliver_source_review(session, &reader, repository, &workspace, review).await?;
        }
        let Some(mut target) = target::read_ready(
            &reader,
            repository,
            verified,
            workspace,
            &lean,
            self.source_review.as_ref(),
        )
        .await?
        else {
            if self.status.error.is_none() {
                return Ok(self.status.clone());
            }
            return self
                .persist(
                    Status {
                        error: None,
                        ..self.status.clone()
                    },
                    None,
                    None,
                )
                .await
                .map_err(Into::into);
        };
        github
            .ensure_proof_hook_events(verified, &workflow_hook_id, &intent)
            .await?;
        target.proof_ruleset_id = Some(
            github
                .ensure_proof_ruleset(&verified.installation_id, repository, &target.baseline_sha)
                .await?
                .to_string(),
        );
        self.mark_ready(intent, workflow_hook_id, target)
            .await
            .map_err(Into::into)
    }

    async fn mark_ready(
        &self,
        intent: Intent,
        workflow_hook_id: String,
        target: target::Target,
    ) -> Result<Status, ResumeError> {
        self.persist(
            self.transition(
                Checkpoint::Ready {
                    intent,
                    workflow_hook_id,
                },
                None,
            ),
            None,
            Some(target),
        )
        .await
    }

    fn check_identity(
        &self,
        repository: &Repository,
        intent: &Intent,
        expected_id: Option<&str>,
    ) -> Result<(), Failure> {
        let observed = crate::publication_policy::Repository {
            id: repository.id,
            owner: repository.owner.id.to_string() == intent.owner_id
                && repository.owner.login == ORGANIZATION,
            name: repository.full_name == format!("{ORGANIZATION}/{}", self.name),
            public: !repository.private
                && repository
                    .visibility
                    .as_deref()
                    .is_none_or(|value| value == "public"),
            template: repository
                .template_repository
                .as_ref()
                .is_none_or(|template| template.id.to_string() == intent.template.id),
            saved_id_matches: expected_id.map(|id| repository.id.to_string() == id),
            marker_matches: repository.description.as_deref() == Some(intent.description.as_str()),
        };
        if crate::publication_policy::own_repository(observed) {
            Ok(())
        } else {
            Err(FailureCode::RepositoryConflict.into())
        }
    }

    async fn advance(&mut self, checkpoint: Checkpoint) -> Result<(), ResumeError> {
        self.status = self
            .persist(self.transition(checkpoint, None), None, None)
            .await?;
        self.filter.remove("provisioning");
        self.filter
            .insert("provisioning.revision", self.status.revision);
        Ok(())
    }

    fn transition(&self, checkpoint: Checkpoint, error: Option<Failure>) -> Status {
        Status {
            revision: self.status.revision + 1,
            checkpoint,
            error,
        }
    }

    async fn record_failure(&self, error: Failure) -> Result<Status, ResumeError> {
        // A failed read on another replica must leave a concurrent successful transition valid.
        self.persist(
            Status {
                revision: self.status.revision,
                checkpoint: self.status.checkpoint.clone(),
                error: Some(error),
            },
            None,
            None,
        )
        .await
    }

    async fn persist(
        &self,
        status: Status,
        repository: Option<&VerifiedRepository>,
        target: Option<target::Target>,
    ) -> Result<Status, ResumeError> {
        use crate::publication_policy::{persist, Persist};
        let stage = match persist(target.is_some(), status.error.is_some()) {
            Persist::Ready => "ready",
            Persist::Failed => "failed",
            Persist::Provisioning => "provisioning",
        };
        let mut fields = doc! {
            "stage": stage,
            "provisioning": serialize_to_document(&status).map_err(|_| ResumeError::Database)?,
        };
        let checkpoint = fields
            .get_document("provisioning")
            .and_then(|value| value.get_str("step"))
            .ok()
            .map(str::to_owned);
        if let Some(repository) = repository {
            fields.insert(
                "repository",
                serialize_to_document(repository).map_err(|_| ResumeError::Database)?,
            );
        }
        if let Some(target) = target {
            fields
                .get_document_mut("provisioning")
                .map_err(|_| ResumeError::Database)?
                .insert("pullRequestsReconciled", true);
            fields.insert(
                "target",
                serialize_to_document(&target).map_err(|_| ResumeError::Database)?,
            );
        }
        let mut update = doc! {"$set": fields};
        if stage == "ready" {
            update.insert("$unset", doc! {"pendingPublisherRuns": ""});
        }
        let result = self
            .service
            .problems
            .update_one(self.filter.clone(), update)
            .await
            .map_err(|_| ResumeError::Database)?;
        if result.matched_count == 1 {
            if let Some(error) = &status.error {
                let hook = error.hook_rejection;
                tracing::warn!(
                    event = "problem_provisioning_failed",
                    problem_id = self.name,
                    checkpoint = checkpoint.as_deref(),
                    revision = status.revision,
                    error_code = ?error.code,
                    http_status = error.http_status().map(|value| value.as_u16()),
                    github_request_id = error.request_id(),
                    hook_check = hook.map(|hook| tracing::field::debug(hook.check)),
                    hook_rejection = hook.map(|hook| tracing::field::debug(hook.reason)),
                    hook_address = hook.and_then(|hook| hook.address).map(tracing::field::debug),
                    repository_id = hook.and_then(|hook| hook.repository_id),
                    installation_id = hook.and_then(|hook| hook.installation_id),
                    hook_id = hook.and_then(|hook| hook.hook_id),
                );
            }
            Ok(status)
        } else {
            Err(ResumeError::Changed)
        }
    }
}

#[cfg(test)]
#[path = "../tests/provisioning.rs"]
pub(crate) mod tests;
