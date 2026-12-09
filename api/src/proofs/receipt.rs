#[path = "book_template.rs"]
mod book_template;

use super::policy;
use super::*;
use crate::provisioning::github::{self, FailureCode, ResponseDiagnostics};
use crate::provisioning::{
    paper_policy, ProofAccess, FORK_CHECKER, INDEX_COVERAGE_CHECKER, MODULE_CACHE_CHECKER,
    ORIGINAL_EVENT_CHECKER, PROOF_WORKFLOW, PUBLICATION_CHECKER, PUBLISH_WORKFLOW,
    RELEASE_CACHE_CHECKER, RUN_UPSTREAM_CHECKER, SITE_REVIEW_CHECKER, UPDATE_CHECKER,
    VERIFIED_FORK_CHECKER,
};
use reqwest::{Method, RequestBuilder};
use ring::digest::{digest, SHA256};
use serde::de::DeserializeOwned;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

pub(super) const TOPIC_SOURCE: &str = "protected_default_branch";
const TRURETURING_URL: &str = "https://github.com/the-omega-institute/trureturing";
const MAIN_REF: &str = "refs/heads/main";
const SOURCE: &str = "the-omega-institute/lean4human-prover-template";
const ORGANIZATION_SOURCE: &str = "lean4human/lean4human-proof-policy";
const PATH: &str = ".github/workflows/paper-proof-decision.yml";
const REVISION: &str = "6df31967dfebf20d8e49712febbe92b029928e78";
pub(super) const ACCEPTED_REVISIONS: [&str; 2] =
    [REVISION, "f5b1fd587d89d5092e2698ada59e0aab38637fac"];
pub(super) use crate::provisioning::CHECKER;
const SCHEMA: &str = "mathesis.paper-contribution.v1";
const MAX_ARCHIVE: usize = 8 * 1024 * 1024;
const MAX_JSON: usize = 4 * 1024 * 1024;
const MAX_LOG: usize = 8 * 1024 * 1024;
const SOURCE_PENDING: &str = "workflow_source_pending";
const SOURCE_MISMATCH: &str = "workflow_source_mismatch";
const UPLOAD_PENDING: &str = "artifact_upload_pending";
const UPLOAD_UNAVAILABLE: &str = "artifact_upload_unavailable";
const OWNER_UNVERIFIED: &str = "repository_owner_unverified";
const INVALID_UPGRADE: &str = "invalid_topic_policy_upgrade";
pub(super) const POLICY_UPGRADE: &str = "topic_policy_upgrade_verified";
const TARGET_REGISTRY: &str = "lean/targets.json";
const UPLOAD_STEP: &str = "Run actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02";
const SOURCE_QUERY: &str = r#"
query($suite:ID!) {
  node(id:$suite) {
    ... on CheckSuite {
      id app { databaseId }
      commit { oid repository { databaseId nameWithOwner } }
      workflowRun {
        id databaseId runAttempt event
        workflow { databaseId resourcePath }
        file { path repositoryName repositoryFileUrl }
      }
    }
  }
}
"#;

pub(super) type Verification<T> = std::result::Result<T, &'static str>;

pub(super) fn retryable(reason: &str) -> bool {
    matches!(
        reason,
        "installation_read_temporarily_unavailable"
            | "github_temporarily_unavailable"
            | SOURCE_PENDING
            | UPLOAD_PENDING
            | "artifact_unavailable"
            | "main_activity_pending"
            | "merge_candidate_pending"
            | "proof_merge_in_progress"
            | "proof_merge_outcome_unknown"
            | "proof_merge_checks_pending"
    )
}

pub(super) fn temporary_status(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::REQUEST_TIMEOUT
            | StatusCode::TOO_MANY_REQUESTS
            | StatusCode::INTERNAL_SERVER_ERROR
            | StatusCode::BAD_GATEWAY
            | StatusCode::SERVICE_UNAVAILABLE
            | StatusCode::GATEWAY_TIMEOUT
    )
}

pub(super) fn can_capture_source(path: Option<&str>, event: Option<&str>) -> bool {
    path == Some(PATH) && event == Some("pull_request")
}

pub(super) fn can_be_proof_workflow(path: Option<&str>, event: Option<&str>) -> bool {
    let path = path.map(|path| match path {
        PATH => policy::Workflow::Independent,
        PROOF_WORKFLOW => policy::Workflow::Topic,
        _ => policy::Workflow::Other,
    });
    let event = event.map(|event| match event {
        "pull_request" => policy::Event::Pull,
        "pull_request_target" => policy::Event::PullTarget,
        _ => policy::Event::Other,
    });
    policy::possible_workflow(path, event)
}

#[derive(Deserialize)]
pub(super) struct Run {
    pub workflow_id: u64,
    id: u64,
    run_attempt: i64,
    node_id: String,
    check_suite_node_id: String,
    created_at: Option<String>,
    repository: RunRepo,
    head_repository: GithubId,
    head_branch: Option<String>,
    head_sha: String,
    path: String,
    event: String,
    status: String,
    conclusion: Option<String>,
    pull_requests: Vec<RunPull>,
}

#[derive(Deserialize)]
struct RunRepo {
    id: u64,
    full_name: String,
}

impl Run {
    fn topic_workflow(&self) -> bool {
        self.path == PROOF_WORKFLOW && self.event == "pull_request_target"
    }
}

#[derive(Deserialize)]
struct RunPull {
    id: u64,
    #[serde(default, deserialize_with = "optional_pr_time")]
    created_at: Option<String>,
    number: u64,
    base: PullRef,
    head: PullRef,
}

#[derive(Deserialize)]
struct PullRef {
    repo: GithubId,
    sha: String,
    #[serde(rename = "ref")]
    branch: String,
}

#[derive(Deserialize)]
struct PullAuthor {
    id: u64,
    login: Option<String>,
}

impl PullAuthor {
    async fn can_update(
        &self,
        access: &ProofAccess<'_>,
        slug: &str,
        owner: &str,
    ) -> Verification<bool> {
        let first_author = self.id.to_string() == owner;
        if matches!(
            policy::update_access(first_author, None),
            policy::UpdateAccess::Allowed
        ) {
            return Ok(true);
        }
        let login = self
            .login
            .as_deref()
            .filter(|s| {
                !s.is_empty()
                    && s.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'[' | b']')
                    })
            })
            .ok_or("repository_permission_unverified")?;
        let permission: Value = json(access.request(
            Method::GET,
            &format!("repos/{slug}/collaborators/{login}/permission"),
        ))
        .await
        .map_err(|reason| {
            if retryable(reason) {
                reason
            } else {
                "repository_permission_unverified"
            }
        })?;
        let level = permission["permission"].as_str();
        let collaborator = policy::Collaborator {
            same_user: permission["user"]["id"] == self.id,
            write_access: matches!(level, Some("write" | "maintain" | "admin")),
            read_access: matches!(level, Some("none" | "read" | "triage")),
        };
        match policy::update_access(first_author, Some(collaborator)) {
            policy::UpdateAccess::Allowed => Ok(true),
            policy::UpdateAccess::Denied => Ok(false),
            _ => Err("repository_permission_unverified"),
        }
    }
}

#[derive(Deserialize)]
struct CanonicalPull {
    #[serde(flatten)]
    pull: RunPull,
    user: PullAuthor,
    state: Option<String>,
    merged: Option<bool>,
    merge_commit_sha: Option<String>,
    mergeable: Option<bool>,
}

pub(super) struct Attempt<'a> {
    pub registration: &'a Registration,
    pub slug: &'a str,
    pub repository: u64,
    pub run: u64,
    pub attempt: i64,
}

impl Attempt<'_> {
    pub fn key(&self) -> String {
        format!(
            "{}:{}:{}:{}",
            self.registration.installation_id, self.repository, self.run, self.attempt
        )
    }

    pub fn inbox_binding(&self) -> Document {
        let mut binding = self.registration.proof_filter();
        binding.insert("problemId", &self.registration.problem_id);
        binding.extend(doc! {
            "runId": self.run.to_string(),
            "runAttempt": self.attempt,
        });
        binding
    }

    pub async fn fetch_run(&self, access: &ProofAccess<'_>) -> Verification<Run> {
        let run = self
            .fetch(access, &format!("/attempts/{}", self.attempt))
            .await?;
        if run.status != "completed" || run.conclusion.as_deref() != Some("success") {
            return Err("run_not_successful");
        }
        Ok(run)
    }

    async fn fetch(&self, access: &ProofAccess<'_>, suffix: &str) -> Verification<Run> {
        let run: Run = json(access.request(
            Method::GET,
            &format!("repos/{}/actions/runs/{}{suffix}", self.slug, self.run),
        ))
        .await?;
        if !policy::exact_attempt(
            policy::RunIdentity {
                repository: self.repository,
                run: self.run,
                attempt: self.attempt,
            },
            policy::RunIdentity {
                repository: run.repository.id,
                run: run.id,
                attempt: run.run_attempt,
            },
            run.workflow_id,
            run.repository.full_name == self.slug,
        ) {
            return Err("run_identity_mismatch");
        }
        Ok(run)
    }

    pub async fn capture_source(&self, app: &App, signed_workflow: u64) -> Result<StatusCode> {
        let Ok(access) = app
            .problem_provisioner
            .proof_access(&self.registration.installation_id, self.repository)
            .await
        else {
            return Ok(StatusCode::NO_CONTENT);
        };
        // The unsuffixed REST endpoint and GraphQL must both see the signed
        // attempt as current. A stale in-progress delivery cannot seed replay.
        let Ok(run) = self.fetch(&access, "").await else {
            return Ok(StatusCode::NO_CONTENT);
        };
        if run.workflow_id != signed_workflow
            || !can_capture_source(Some(&run.path), Some(&run.event))
            || !matches!(run.status.as_str(), "in_progress" | "completed")
            || !sha(&run.head_sha)
        {
            return Ok(StatusCode::NO_CONTENT);
        }
        let Ok(suite) = fetch_source(&access, &run).await else {
            return Ok(StatusCode::NO_CONTENT);
        };
        if self.check_source(&run, &suite).is_err() {
            return Ok(StatusCode::NO_CONTENT);
        }
        store_attempt(app, self, signed_workflow, false).await?;
        Ok(if self.persist_source(app, &run, &suite).await? {
            StatusCode::ACCEPTED
        } else {
            StatusCode::NO_CONTENT
        })
    }

    async fn persist_source(&self, app: &App, run: &Run, suite: &Suite) -> Result<bool> {
        let source = serialize_to_document(suite).map_err(|_| BAD_REGISTRY)?;
        let mut filter = self.inbox_binding();
        filter.extend(doc! {
            "_id": self.key(),
            "workflowId": run.workflow_id.to_string(),
            "expiresAt": {"$gt": DateTime::now()},
            "$or": [
                {"workflowSource": {"$exists": false}},
                {"workflowSource": &source},
            ],
        });
        let saved = app
            .store
            .proof_attempts()
            .await?
            .update_one(filter, doc! { "$set": {"workflowSource": source} })
            .await?;
        Ok(saved.matched_count == 1)
    }

    pub async fn verify(
        &self,
        app: &App,
        access: &ProofAccess<'_>,
        run: &Run,
        saved: &Document,
    ) -> Result<Verification<(Document, Vec<u8>)>> {
        if !can_be_proof_workflow(Some(&run.path), Some(&run.event)) {
            return Ok(Err("independent_workflow_unavailable"));
        }
        let suite = match fetch_source(access, run).await {
            Ok(suite) => suite,
            Err(reason) => return Ok(Err(reason)),
        };
        let needs_capture = match self.verify_source(run, &suite, saved) {
            Ok(needs_capture) => needs_capture,
            Err(reason) => return Ok(Err(reason)),
        };
        if needs_capture && !self.persist_source(app, run, &suite).await? {
            return Ok(Err(SOURCE_MISMATCH));
        }
        Ok(self.verify_receipt(app, access, run).await)
    }

    async fn verify_receipt(
        &self,
        app: &App,
        access: &ProofAccess<'_>,
        run: &Run,
    ) -> Verification<(Document, Vec<u8>)> {
        let pull = self.check_pull(run)?;
        let (upload, artifacts, registry) = tokio::try_join!(
            self.upload_step(access, run),
            self.artifacts(access),
            json::<Registry>(
                access
                    .raw(&format!("repos/{}/contents/{TARGET_REGISTRY}", self.slug))
                    .query(&[("ref", self.registration.baseline_sha.as_str())])
            )
        )?;
        let artifact = artifacts.original(self, run, &upload)?;
        let bytes = download(access, &app.http, self.slug, artifact).await?;
        if upload.policy_upgrade {
            let identity = check_upgrade_archive(self, run, pull, &registry, &bytes)?;
            artifacts.check_name(artifact, identity.pull_request, self.attempt, true)?;
            let (topic, _) = self
                .check_topic(access, run, pull, &identity, &upload)
                .await?;
            let (next_checker, book_release) = self.check_policy_change(access, &identity).await?;
            let mut citation = doc! {
                "verdict": POLICY_UPGRADE,
                "proofSha": &identity.head,
                "runId": self.run.to_string(),
                "runAttempt": self.attempt,
                "pullRequestNumber": identity.pull_request.to_string(),
                "author": {"githubId": identity.contributor_id.to_string()},
                "receiptEvidence": {
                    "workflowKind": TOPIC_SOURCE,
                    "workflowRevision": &identity.base,
                    "checkerRevision": &identity.harness_revision,
                    "nextCheckerRevision": next_checker,
                    "artifactId": artifact.id.to_string(),
                    "artifactDigest": artifact.digest.as_deref(),
                },
                "topicProof": serialize_to_document(&topic).map_err(|_| INVALID_UPGRADE)?,
            };
            if let Some(revision) = book_release {
                citation
                    .get_document_mut("receiptEvidence")
                    .map_err(|_| INVALID_UPGRADE)?
                    .insert("bookTemplateRevision", revision);
            }
            return Ok((citation, bytes));
        }
        let (evidence, verdict) = check_archive(self, run, pull, registry, &bytes)?;
        let number = evidence.identity.pull_request;
        artifacts.check_name(artifact, number, self.attempt, run.topic_workflow())?;
        let (topic, created_at) = if run.topic_workflow() {
            let (topic, time) = self
                .check_topic(access, run, pull, &evidence.identity, &upload)
                .await?;
            (Some(topic), time)
        } else if let Some(original) = pull {
            (None, original.created_at.clone())
        } else {
            let canonical = self.fetch_pull(access, number).await?;
            self.check_canonical_pull(run, &evidence.identity, &canonical)?;
            (None, canonical.pull.created_at)
        };
        let mut citation = doc! {
                "verdict": verdict.as_str(),
                "proofSha": &run.head_sha,
                "runId": self.run.to_string(),
                "runAttempt": self.attempt,
                "pullRequestNumber": number.to_string(),
                "author": {"githubId": evidence.identity.contributor_id.to_string(), "login": evidence.identity.contributor},
                "receiptEvidence": {
                    "workflowRevision": if topic.is_some() { &evidence.identity.base } else { REVISION },
                    "checkerRevision": &evidence.identity.harness_revision,
                    "checkSuiteNodeId": &run.check_suite_node_id,
                    "artifactId": artifact.id.to_string(),
                    "artifactDigest": artifact.digest.as_deref(),
                    "inputDigest": evidence.input_digest,
                    "kernelLogSha256": evidence.comparison.report_digest,
                }
        };
        if let Some(created_at) = created_at {
            citation.insert("pullRequestCreatedAt", created_at);
        }
        if let Some(revision) = &evidence.upstream_revision {
            citation.insert("trureturingRevision", revision);
        }
        if let Some(topic) = topic {
            citation
                .get_document_mut("receiptEvidence")
                .map_err(|_| "invalid_topic_binding")?
                .insert("workflowKind", TOPIC_SOURCE);
            citation.insert(
                "topicProof",
                serialize_to_document(&topic).map_err(|_| "invalid_topic_binding")?,
            );
        }
        Ok((citation, bytes))
    }

    async fn check_topic(
        &self,
        access: &ProofAccess<'_>,
        run: &Run,
        pull: Option<&RunPull>,
        identity: &Identity,
        upload: &UploadWindow,
    ) -> Verification<(TopicProof, Option<String>)> {
        let canonical = self.fetch_pull(access, identity.pull_request).await?;
        self.check_canonical_pull(run, identity, &canonical)?;
        if pull.is_some_and(|original| original.id != canonical.pull.id) {
            return Err("canonical_pull_request_mismatch");
        }
        self.check_topic_source(access, run, identity, upload)
            .await?;
        Ok((
            TopicProof {
                pull_id: canonical.pull.id.to_string(),
                head_repository: run.head_repository.id.to_string(),
                head_branch: canonical.pull.head.branch,
                author_id: canonical.user.id.to_string(),
                base_sha: Some(identity.base.clone()),
            },
            canonical.pull.created_at,
        ))
    }

    async fn check_proof_author(
        &self,
        app: &App,
        access: &ProofAccess<'_>,
        base: &str,
        policy_upgrade: bool,
        author: &PullAuthor,
    ) -> Verification<()> {
        if base == self.registration.baseline_sha {
            return Ok(());
        }
        let inbox = app
            .store
            .proof_attempts()
            .await
            .map_err(|_| OWNER_UNVERIFIED)?;
        if let Some(owner) = self
            .registration
            .repository_owner(access, self.slug, inbox, base, policy_upgrade)
            .await?
        {
            if !author.can_update(access, self.slug, &owner).await? {
                return Err("proof_author_or_write_access_required");
            }
        }
        Ok(())
    }

    async fn check_policy_change(
        &self,
        access: &ProofAccess<'_>,
        identity: &Identity,
    ) -> Verification<(&'static str, Option<String>)> {
        let prefix = format!("repos/{}", self.slug);
        let base = &identity.base;
        let head = &identity.head;
        let (comparison, tree, original, candidate) = tokio::try_join!(
            json::<Value>(access.request(
                Method::GET,
                &format!("{prefix}/compare/{base}...{head}?per_page=1"),
            )),
            json::<Value>(access.request(
                Method::GET,
                &format!("{prefix}/git/trees/{head}?recursive=1"),
            )),
            raw_file(access, &prefix, TARGET_REGISTRY, base),
            raw_file(access, &prefix, TARGET_REGISTRY, head),
        )?;
        if original == candidate && identity.harness_revision == ORIGINAL_EVENT_CHECKER {
            if comparison["base_commit"]["sha"] != *base
                || comparison["merge_base_commit"]["sha"] != *base
            {
                return Err(INVALID_UPGRADE);
            }
            let tree_at = |source: &str, revision: &str| {
                json::<Value>(access.request(
                    Method::GET,
                    &format!("repos/{source}/git/trees/{revision}?recursive=1"),
                ))
            };
            let (topic_base, old_manifest, new_manifest) = tokio::try_join!(
                tree_at(self.slug, base),
                raw_file(access, &prefix, "template-manifest.json", base),
                raw_file(access, &prefix, "template-manifest.json", head),
            )?;
            let (old_version, new_version) =
                book_template::manifest_delta(&old_manifest, &new_manifest)?;
            let (old_config, new_config) = tokio::try_join!(
                raw_file(access, &prefix, "template.toml", base),
                raw_file(access, &prefix, "template.toml", head),
            )?;
            book_template::version_edit(&old_config, &new_config, &old_version, &new_version)?;
            let (before, release) = book_template::revisions(access, &topic_base, &tree).await?;
            let (template_base, template_release) =
                tokio::try_join!(tree_at(SOURCE, &before), tree_at(SOURCE, &release),)?;
            book_template::verify(
                &identity.harness_revision,
                &topic_base,
                &tree,
                &template_base,
                &template_release,
            )?;
            return Ok((ORIGINAL_EVENT_CHECKER, Some(release)));
        }
        let next = check_upgrade_registry(&original, &candidate, &identity.harness_revision)?;
        let paths: &[_] = if identity.harness_revision == next {
            &[TARGET_REGISTRY]
        } else {
            &[TARGET_REGISTRY, PROOF_WORKFLOW, PUBLISH_WORKFLOW]
        };
        check_upgrade_paths(&comparison, &tree, base, paths)?;
        let policy = paper_policy(next).ok_or(INVALID_UPGRADE)?;
        let (proof_workflow, publish_workflow) = tokio::try_join!(
            raw_file(access, &prefix, PROOF_WORKFLOW, head),
            raw_file(access, &prefix, PUBLISH_WORKFLOW, head),
        )?;
        if hash(&proof_workflow) != policy.proof_digest
            || hash(&publish_workflow) != policy.publish_digest
        {
            return Err(INVALID_UPGRADE);
        }
        Ok((next, None))
    }

    async fn fetch_pull(
        &self,
        access: &ProofAccess<'_>,
        number: u64,
    ) -> Verification<CanonicalPull> {
        json(access.request(Method::GET, &format!("repos/{}/pulls/{number}", self.slug))).await
    }

    async fn check_topic_source(
        &self,
        access: &ProofAccess<'_>,
        run: &Run,
        identity: &Identity,
        upload: &UploadWindow,
    ) -> Verification<()> {
        let base = &identity.base;
        let policy =
            paper_policy(&identity.harness_revision).ok_or("topic_workflow_pin_mismatch")?;
        upload.check_topic_step(policy)?;
        let created = stamp(run.created_at.as_deref()).ok_or("run_creation_time_unavailable")?;
        let prefix = format!("repos/{}", self.slug);
        let (activity, workflow, _) = tokio::try_join!(
            json::<Vec<MainActivity>>(
                access
                    .request(Method::GET, &format!("{prefix}/activity"))
                    .query(&[
                        ("ref", MAIN_REF),
                        ("direction", "desc"),
                        ("per_page", "100")
                    ])
            ),
            raw_file(access, &prefix, PROOF_WORKFLOW, base),
            protected_main(access, self.slug, self.repository),
        )?;
        check_main_activity(&activity, base, created)?;
        if hash(&workflow) != policy.proof_digest {
            return Err("topic_workflow_pin_mismatch");
        }
        Ok(())
    }

    pub async fn publish_merge_status(
        &self,
        app: &App,
        access: &ProofAccess<'_>,
        citation: &Document,
        previously_approved: Option<&str>,
    ) -> Verification<String> {
        let evidence = self.merge_evidence(citation)?;
        let merge = self
            .current_merge_candidate(
                app,
                access,
                &evidence,
                citation.get_str("verdict").ok() == Some(POLICY_UPGRADE),
            )
            .await?;
        if previously_approved == Some(merge.as_str()) {
            return Ok(merge);
        }
        let prefix = format!("repos/{}", self.slug);
        let url = format!(
            "https://github.com/{}/actions/runs/{}/attempts/{}",
            self.slug, self.run, self.attempt
        );
        access
            .proof_status(
                &self.registration.installation_id,
                self.repository,
                &format!("{prefix}/statuses/{merge}"),
                &url,
            )
            .await
            .map_err(|error| {
                if error.is_transport_unavailable()
                    || error.http_status().is_some_and(temporary_status)
                {
                    "github_temporarily_unavailable"
                } else {
                    "merge_status_unavailable"
                }
            })?;
        Ok(merge.to_owned())
    }

    pub(super) fn merge_evidence(&self, citation: &Document) -> Verification<MergeEvidence> {
        let topic: TopicProof = mongodb::bson::deserialize_from_document(
            citation
                .get_document("topicProof")
                .map_err(|_| "invalid_topic_binding")?
                .clone(),
        )
        .map_err(|_| "invalid_topic_binding")?;
        let number = citation
            .get_str("pullRequestNumber")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
            .ok_or("invalid_topic_binding")?;
        let head = citation
            .get_str("proofSha")
            .ok()
            .filter(|value| sha(value))
            .ok_or("invalid_topic_binding")?;
        // Earlier archived receipts could only be verified at the admission base.
        let base = topic
            .base_sha
            .clone()
            .unwrap_or_else(|| self.registration.baseline_sha.clone());
        if !sha(&base) {
            return Err("invalid_topic_binding");
        }
        Ok(MergeEvidence {
            topic,
            number,
            head: head.to_owned(),
            base,
        })
    }

    pub(super) async fn current_merge_candidate(
        &self,
        app: &App,
        access: &ProofAccess<'_>,
        evidence: &MergeEvidence,
        policy_upgrade: bool,
    ) -> Verification<String> {
        let MergeEvidence {
            topic,
            number,
            head,
            base,
        } = evidence;
        let (number, head, base) = (*number, head.as_str(), base.as_str());
        let pull = self.fetch_pull(access, number).await?;
        topic.check(&pull, self, number, base, head)?;
        let merge = pull.test_merge_sha()?;
        if merge == head || merge == base {
            return Err("merge_candidate_mismatch");
        }
        let prefix = format!("repos/{}", self.slug);
        let (candidate, head_commit, comparison) = tokio::try_join!(
            json::<Value>(access.request(Method::GET, &format!("{prefix}/git/commits/{merge}"))),
            json::<Value>(access.request(Method::GET, &format!("{prefix}/git/commits/{head}"))),
            json::<Value>(access.request(
                Method::GET,
                &format!("{prefix}/compare/{base}...{head}?per_page=1")
            )),
        )?;
        check_candidate(&candidate, &head_commit, base, head, merge)?;
        // Mathesis checks the merge-base-to-head tree delta. Confirm that the
        // current protected base is that merge base and that the checked tree would land.
        if comparison["base_commit"]["sha"] != base
            || comparison["merge_base_commit"]["sha"] != base
        {
            return Err("merge_head_behind_base");
        }
        let (main, current) = tokio::try_join!(
            protected_main(access, self.slug, self.repository),
            self.fetch_pull(access, number)
        )?;
        if main != base {
            return Err("topic_main_mismatch");
        }
        topic.check(&current, self, number, base, head)?;
        self.check_proof_author(app, access, base, policy_upgrade, &current.user)
            .await?;
        if current.test_merge_sha()? != merge {
            return Err("merge_candidate_pending");
        }
        Ok(merge.to_owned())
    }

    pub(super) async fn landed_merge(
        &self,
        access: &ProofAccess<'_>,
        evidence: &MergeEvidence,
    ) -> Verification<Option<String>> {
        let canonical = self.fetch_pull(access, evidence.number).await?;
        if canonical.merged != Some(true) {
            return Ok(None);
        }
        evidence
            .topic
            .check_identity(&canonical, self, evidence.number, &evidence.head)?;
        let landed = canonical
            .merge_commit_sha
            .as_deref()
            .filter(|value| sha(value))
            .ok_or("merge_candidate_mismatch")?;
        if !policy::landed_candidate(
            canonical.state.as_deref() == Some("closed"),
            landed != evidence.base,
            landed != evidence.head,
        ) {
            return Err("merge_candidate_mismatch");
        }
        let prefix = format!("repos/{}", self.slug);
        let (commit, head, main) = tokio::try_join!(
            json::<Value>(access.request(Method::GET, &format!("{prefix}/git/commits/{landed}"))),
            json::<Value>(access.request(
                Method::GET,
                &format!("{prefix}/git/commits/{}", evidence.head)
            )),
            protected_main(access, self.slug, self.repository),
        )?;
        check_candidate(&commit, &head, &evidence.base, &evidence.head, landed)?;
        if main != landed {
            let comparison: Value = json(access.request(
                Method::GET,
                &format!("{prefix}/compare/{landed}...{main}?per_page=1"),
            ))
            .await?;
            if comparison["base_commit"]["sha"] != landed
                || comparison["merge_base_commit"]["sha"] != landed
            {
                return Err("merge_candidate_mismatch");
            }
        }
        Ok(Some(landed.to_owned()))
    }

    pub(super) async fn prepare_merge(
        &self,
        access: &ProofAccess<'_>,
        evidence: &MergeEvidence,
    ) -> Verification<RequestBuilder> {
        let url = format!(
            "https://github.com/{}/actions/runs/{}/attempts/{}",
            self.slug, self.run, self.attempt
        );
        access
            .prepare_guarded_merge(
                &self.registration.installation_id,
                self.repository,
                self.slug,
                evidence.number,
                (&evidence.base, &evidence.head),
                &url,
            )
            .await
            .map_err(|error| {
                if error.is_transport_unavailable()
                    || error.http_status().is_some_and(temporary_status)
                {
                    "github_temporarily_unavailable"
                } else {
                    "proof_merge_provider_unavailable"
                }
            })
    }
}

pub(super) async fn send_merge(request: RequestBuilder) -> MergeRequest {
    let code = FailureCode::ProofRulesetUnavailable;
    let Ok(response) = github::send_proof_request(request, code).await else {
        return MergeRequest::Unknown;
    };
    match github::expect_status(response, StatusCode::OK, code).await {
        Ok(response) => {
            let diagnostic = ResponseDiagnostics::new(code, &response);
            if let Ok(result) = decode_provider_json::<Value>(response, &diagnostic, None).await {
                if result["merged"] == true {
                    if let Some(sha) = result["sha"].as_str().filter(|value| sha(value)) {
                        return MergeRequest::Reported(sha.to_owned());
                    }
                }
                diagnostic.log(
                    StatusCode::OK,
                    None,
                    "merge_unconfirmed",
                    github::github_reason(&result),
                );
            }
            MergeRequest::Unknown
        }
        Err(error) => match error.http_status() {
            Some(StatusCode::METHOD_NOT_ALLOWED) => {
                MergeRequest::Rejected("proof_merge_checks_pending")
            }
            Some(
                StatusCode::BAD_REQUEST
                | StatusCode::UNAUTHORIZED
                | StatusCode::FORBIDDEN
                | StatusCode::NOT_FOUND
                | StatusCode::CONFLICT
                | StatusCode::UNPROCESSABLE_ENTITY,
            ) => MergeRequest::Rejected("proof_merge_rejected"),
            _ => MergeRequest::Unknown,
        },
    }
}

pub(super) async fn protected_main(
    access: &ProofAccess<'_>,
    slug: &str,
    repository: u64,
) -> Verification<String> {
    let prefix = format!("repos/{slug}");
    let (repo, main) = tokio::try_join!(
        json::<Value>(access.request(Method::GET, &prefix)),
        json::<Value>(access.request(Method::GET, &format!("{prefix}/branches/main"))),
    )?;
    if repo["id"] != repository
        || repo["full_name"] != slug
        || repo["default_branch"] != "main"
        || repo["private"] != false
        || main["name"] != "main"
        || main["protected"] != true
    {
        return Err("topic_main_mismatch");
    }
    main["commit"]["sha"]
        .as_str()
        .filter(|value| sha(value))
        .map(str::to_owned)
        .ok_or("topic_main_mismatch")
}

impl Registration {
    pub(super) async fn close_ineligible_pulls(
        &self,
        access: &ProofAccess<'_>,
        slug: &str,
        repository: u64,
        owner: &str,
        number: Option<u64>,
    ) -> Verification<()> {
        let path = format!("repos/{slug}/pulls");
        let mut numbers = Vec::new();
        if let Some(number) = number {
            numbers.push(number);
        } else {
            // Finish pagination before closing anything so our writes cannot shift a page.
            for page in 1_u64.. {
                #[derive(Deserialize)]
                struct Entry {
                    number: u64,
                }
                let pulls: Vec<Entry> = json(
                    access
                        .request(Method::GET, &path)
                        .query(&[
                            ("state", "open"),
                            ("base", "main"),
                            ("sort", "created"),
                            ("direction", "asc"),
                        ])
                        .query(&[("per_page", 100), ("page", page)]),
                )
                .await?;
                let last = pulls.len() < 100;
                numbers.extend(pulls.into_iter().map(|p| p.number));
                if last {
                    break;
                }
            }
        }
        let mut result = Ok(());
        for number in numbers {
            if let Err(error) = self
                .close_ineligible_pull(access, repository, slug, number, owner)
                .await
            {
                // One unavailable PR or permission lookup must not strand other contributors' PRs.
                result = Err(error);
            }
        }
        result
    }

    async fn close_ineligible_pull(
        &self,
        access: &ProofAccess<'_>,
        repository: u64,
        slug: &str,
        number: u64,
        owner: &str,
    ) -> Verification<()> {
        #[derive(Deserialize)]
        struct OpenPull {
            number: u64,
            base: PullRef,
            state: String,
            user: PullAuthor,
        }
        let pull: OpenPull =
            json(access.request(Method::GET, &format!("repos/{slug}/pulls/{number}"))).await?;
        if pull.number != number || pull.base.repo.id != repository || pull.user.id == 0 {
            return Err("canonical_pull_request_mismatch");
        }
        if pull.state == "open"
            && pull.base.branch == "main"
            && !pull.user.can_update(access, slug, owner).await?
        {
            access
                .close_pull(&self.installation_id, repository, slug, number)
                .await
                .map_err(|_| "pull_closure_unconfirmed")?;
        }
        Ok(())
    }

    pub(super) async fn repository_owner(
        &self,
        access: &ProofAccess<'_>,
        slug: &str,
        inbox: &Collection<Document>,
        base: &str,
        policy_upgrade: bool,
    ) -> Verification<Option<String>> {
        Ok(self
            .first_solution(access, slug, inbox, base, policy_upgrade, None)
            .await?
            .map(|solution| solution.owner))
    }

    pub(super) async fn first_solution(
        &self,
        access: &ProofAccess<'_>,
        slug: &str,
        inbox: &Collection<Document>,
        base: &str,
        policy_upgrade: bool,
        legacy_records: Option<&Collection<Document>>,
    ) -> Verification<Option<FirstSolution>> {
        let admission = self.baseline_sha.as_str();
        if base == admission {
            return Ok(None);
        }
        let prefix = format!("repos/{slug}");
        let mut history = BTreeMap::new();
        let mut page = 1;
        loop {
            let comparison: MainComparison = json(access.request(
                Method::GET,
                &format!("{prefix}/compare/{admission}...{base}?per_page=100&page={page}"),
            ))
            .await?;
            if comparison.merge_base_commit.sha != admission || comparison.commits.is_empty() {
                return Err(OWNER_UNVERIFIED);
            }
            for commit in comparison.commits {
                if !sha(&commit.sha) || history.insert(commit.sha, commit.parents).is_some() {
                    return Err(OWNER_UNVERIFIED);
                }
            }
            if history.len() == comparison.total_commits {
                break;
            }
            if history.len() > comparison.total_commits {
                return Err(OWNER_UNVERIFIED);
            }
            page += 1;
        }
        // Follow the protected branch's parents. Merges inside a contributor's
        // branch also appear in the comparison but cannot establish ownership.
        let mut current = base.to_owned();
        let mut merges = Vec::new();
        loop {
            let parents = history.remove(&current).ok_or(OWNER_UNVERIFIED)?;
            let [previous, proof] = parents.as_slice() else {
                return Err(OWNER_UNVERIFIED);
            };
            merges.push((current, previous.sha.clone(), proof.sha.clone()));
            if previous.sha == admission {
                break;
            }
            current = previous.sha.clone();
        }
        let mut prior_upgrade = None;
        for (merge, previous, head) in merges.into_iter().rev() {
            let pull = self.merged_pull(access, &prefix, &merge).await?;
            if !sha(&head) {
                return Err(OWNER_UNVERIFIED);
            }
            let owner = pull.user.id.to_string();
            let solution = FirstSolution {
                owner: owner.clone(),
                number: pull.number,
                head: head.clone(),
                merge,
            };
            let mut proof = self.proof_filter();
            proof.extend(doc! {
                "problemId": &self.problem_id,
                "verifiedReceipt.citation.proofSha": head,
                "verifiedReceipt.citation.pullRequestNumber": pull.number.to_string(),
                "verifiedReceipt.citation.author.githubId": &owner,
                "verifiedReceipt.citation.receiptEvidence.workflowKind": TOPIC_SOURCE,
                "verifiedReceipt.citation.receiptEvidence.workflowRevision": previous,
                "verifiedReceipt.citation.verdict": {"$in": ["proved", "disproved", POLICY_UPGRADE]},
            });
            let evidence = inbox
                .find_one(proof)
                .projection(doc! {"verifiedReceipt.citation.verdict": 1, "verifiedReceipt.citation.receiptEvidence.checkerRevision": 1, "verifiedReceipt.citation.receiptEvidence.nextCheckerRevision": 1, "verifiedReceipt.citation.receiptEvidence.bookTemplateRevision": 1})
                .await
                .map_err(|_| OWNER_UNVERIFIED)?;
            let Some(evidence) = evidence else {
                // Early verified receipts can predate the attempt archive. The canonical merged
                // PR must still match their target, exact head, PR number and stable author.
                if let Some(records) = legacy_records.filter(|_| prior_upgrade != Some(CHECKER)) {
                    if self
                        .solution_record(records, &solution)
                        .await
                        .map_err(|_| OWNER_UNVERIFIED)?
                        .is_some()
                    {
                        return Ok(Some(solution));
                    }
                }
                return Err(OWNER_UNVERIFIED);
            };
            let citation = evidence
                .get_document("verifiedReceipt")
                .and_then(|row| row.get_document("citation"))
                .map_err(|_| OWNER_UNVERIFIED)?;
            let verdict = citation.get_str("verdict").map_err(|_| OWNER_UNVERIFIED)?;
            match verdict {
                "proved" | "disproved" if prior_upgrade == Some(CHECKER) => {
                    return Err(OWNER_UNVERIFIED);
                }
                "proved" | "disproved" => return Ok(Some(solution)),
                POLICY_UPGRADE => {
                    let evidence = citation
                        .get_document("receiptEvidence")
                        .map_err(|_| OWNER_UNVERIFIED)?;
                    prior_upgrade = Some(next_policy_upgrade(prior_upgrade, evidence)?);
                }
                _ => return Err(OWNER_UNVERIFIED),
            }
        }
        if prior_upgrade == Some(CHECKER) && !policy_upgrade {
            return Err("topic_policy_upgrade_pending");
        }
        Ok(None)
    }

    async fn merged_pull(
        &self,
        access: &ProofAccess<'_>,
        prefix: &str,
        merge: &str,
    ) -> Verification<MergedPull> {
        let associated: Vec<MergedPull> = json(access.request(
            Method::GET,
            &format!("{prefix}/commits/{merge}/pulls?per_page=100"),
        ))
        .await?;
        let mut matching = associated.into_iter().filter(|pull| {
            pull.number > 0
                && pull.user.id > 0
                && pull.base.repo.id.to_string() == self.repository_id
                && pull.base.branch == "main"
                && pull.merge_commit_sha.as_deref() == Some(merge)
                && stamp(pull.merged_at.as_deref()).is_some()
        });
        let Some(pull) = matching.next() else {
            return Err(OWNER_UNVERIFIED);
        };
        if matching.next().is_some() {
            return Err(OWNER_UNVERIFIED);
        }
        Ok(pull)
    }
}

impl Attempt<'_> {
    fn verify_source(&self, run: &Run, suite: &Suite, saved: &Document) -> Verification<bool> {
        let mut captured_source = None;
        if saved
            .get_datetime("expiresAt")
            .is_ok_and(|expires| *expires > DateTime::now())
            && saved.contains_key("workflowSource")
        {
            let captured = saved
                .get_document("workflowSource")
                .map_err(|_| SOURCE_MISMATCH)?;
            let captured: Suite = mongodb::bson::deserialize_from_document(captured.clone())
                .map_err(|_| SOURCE_MISMATCH)?;
            captured_source = Some(
                self.check_source(run, &captured)
                    .map_err(|_| SOURCE_MISMATCH)?,
            );
        }
        match (
            self.source_binding(run, suite, captured_source)?,
            captured_source,
        ) {
            (_, Some(_)) => Ok(false),
            (SourceBinding::Exact(_), None) => Ok(true),
            (SourceBinding::CurrentPartial, None) => Err(SOURCE_PENDING),
            (SourceBinding::Later, None) => Err("workflow_source_unavailable"),
        }
    }

    fn check_source(&self, run: &Run, suite: &Suite) -> Verification<&'static str> {
        match self.source_binding(run, suite, None)? {
            SourceBinding::Exact(source) => Ok(source),
            SourceBinding::CurrentPartial => Err(SOURCE_PENDING),
            SourceBinding::Later => Err(SOURCE_MISMATCH),
        }
    }

    fn source_binding(
        &self,
        run: &Run,
        suite: &Suite,
        captured_source: Option<&str>,
    ) -> Verification<SourceBinding> {
        let commit = suite.commit.as_ref();
        let repository = commit.and_then(|commit| commit.repository.as_ref());
        let workflow_run = suite.workflow_run.as_ref();
        let workflow = workflow_run.and_then(|run| run.workflow.as_ref());
        let file = workflow_run.and_then(|run| run.file.as_ref());
        let resource_path = workflow.and_then(|workflow| workflow.resource_path.as_deref());
        let attempt = workflow_run.and_then(|run| run.run_attempt);
        let current = attempt == Some(self.attempt);
        let identity = [
            suite.id.as_deref().map(|id| id == run.check_suite_node_id),
            suite
                .app
                .as_ref()
                .and_then(|app| app.database_id)
                .map(|id| id == 15368),
            commit
                .and_then(|commit| commit.oid.as_deref())
                .map(|oid| oid == run.head_sha),
            repository
                .and_then(|repo| repo.database_id)
                .map(|id| id == self.repository),
            repository
                .and_then(|repo| repo.name_with_owner.as_deref())
                .map(|name| name == self.slug),
            workflow_run
                .and_then(|run| run.id.as_deref())
                .map(|id| id == run.node_id),
            workflow_run
                .and_then(|run| run.database_id)
                .map(|id| id == self.run),
            workflow_run
                .and_then(|run| run.event.as_deref())
                .map(|event| event == run.event),
            workflow
                .and_then(|workflow| workflow.database_id)
                .map(|id| id == run.workflow_id),
            attempt.map(|attempt| attempt >= self.attempt),
        ];
        let topic = run.topic_workflow();
        // A required workflow's file and path must identify the same approved source.
        // The topic workflow instead executes from the protected default branch.
        let source = if topic {
            (captured_source.is_none_or(|name| name == TOPIC_SOURCE)
                && resource_path.is_none_or(|path| {
                    path == format!("/{}/actions/workflows/paper-proof.yml", self.slug)
                }))
            .then_some(TOPIC_SOURCE)
        } else {
            [SOURCE, ORGANIZATION_SOURCE].into_iter().find(|source| {
                captured_source.is_none_or(|captured| captured == *source)
                    && resource_path.is_none_or(|path| {
                        path == format!("/{}/actions/workflows/required/{source}/{PATH}", self.slug)
                    })
                    && file.is_none_or(|file| file.agrees_with(source, !current))
            })
        };
        let file_complete = file.is_some_and(|file| {
            file.path.is_some()
                && file.repository_name.is_some()
                && file.repository_file_url.is_some()
        });
        match policy::source_evidence(
            topic,
            current,
            !identity.contains(&None) && resource_path.is_some(),
            file_complete,
            identity.contains(&Some(false)) || source.is_none(),
        ) {
            policy::SourceEvidence::Conflict => Err(SOURCE_MISMATCH),
            policy::SourceEvidence::Exact => {
                source.map(SourceBinding::Exact).ok_or(SOURCE_MISMATCH)
            }
            policy::SourceEvidence::Later => Ok(SourceBinding::Later),
            policy::SourceEvidence::Partial => Ok(SourceBinding::CurrentPartial),
            policy::SourceEvidence::Pending => Err(SOURCE_PENDING),
        }
    }

    fn check_pull<'a>(&self, run: &'a Run) -> Verification<Option<&'a RunPull>> {
        if run.head_repository.id == 0 || !sha(&run.head_sha) {
            return Err("original_pull_request_mismatch");
        }
        let pull = match run.pull_requests.as_slice() {
            [] => return Ok(None),
            [pull] => pull,
            _ => return Err("original_pull_request_unavailable"),
        };
        if pull.id == 0
            || pull.number == 0
            || pull.base.repo.id != self.repository
            || pull.head.repo.id != run.head_repository.id
            || pull.base.branch != "main"
            || !sha(&pull.base.sha)
            || pull.head.sha != run.head_sha
            || run
                .head_branch
                .as_ref()
                .is_some_and(|branch| *branch != pull.head.branch)
        {
            return Err("original_pull_request_mismatch");
        }
        Ok(Some(pull))
    }

    fn check_canonical_pull(
        &self,
        run: &Run,
        original: &Identity,
        canonical: &CanonicalPull,
    ) -> Verification<()> {
        let pull = &canonical.pull;
        // The pinned workflow binds the original commits. This lookup still
        // works after the PR closes, either branch advances, or the author changes login.
        if pull.id == 0
            || pull.number != original.pull_request
            || pull.base.repo.id != self.repository
            || pull.base.branch != "main"
            || pull.head.repo.id != run.head_repository.id
            || pull.head.branch.is_empty()
            || run.head_branch.as_deref() != Some(pull.head.branch.as_str())
            || canonical.user.id != original.contributor_id
        {
            return Err("canonical_pull_request_mismatch");
        }
        Ok(())
    }

    async fn upload_step(&self, access: &ProofAccess<'_>, run: &Run) -> Verification<UploadWindow> {
        let jobs: Jobs = json(access.request(
            Method::GET,
            &format!(
                "repos/{}/actions/runs/{}/attempts/{}/jobs",
                self.slug, self.run, self.attempt
            ),
        ))
        .await?;
        self.check_upload(run, &jobs)
    }

    fn check_upload(&self, run: &Run, jobs: &Jobs) -> Verification<UploadWindow> {
        let stock = run.topic_workflow();
        if jobs.jobs.len() > jobs.total_count || !stock && jobs.total_count > 1 {
            return Err(UPLOAD_UNAVAILABLE);
        }
        if jobs.jobs.len() < jobs.total_count {
            return Err(UPLOAD_PENDING);
        }
        let mut jobs = jobs
            .jobs
            .iter()
            .filter(|job| !stock || job.name.as_deref() == Some("Paper contribution checks"));
        let job = jobs.next().ok_or(UPLOAD_PENDING)?;
        if jobs.next().is_some() {
            return Err(UPLOAD_UNAVAILABLE);
        }
        if job.run_id != self.run
            || job.run_attempt != self.attempt
            || job.head_sha != run.head_sha
            || job
                .conclusion
                .as_deref()
                .is_some_and(|value| value != "success")
        {
            return Err(UPLOAD_UNAVAILABLE);
        }
        let steps = job.steps.as_deref().unwrap_or_default();
        let policy_upgrade = if stock {
            let proof = steps
                .iter()
                .find(|step| step.name == "Check the exact proof in the offline sandbox")
                .ok_or(UPLOAD_PENDING)?;
            let step = match proof.conclusion.as_deref() {
                Some("success") => policy::ProofStep::Successful,
                Some("skipped") => policy::ProofStep::Skipped,
                None => policy::ProofStep::Pending,
                _ => policy::ProofStep::Failed,
            };
            let elaborated = steps.iter().any(|s| {
                s.name == "Extract target statements for maintenance validation"
                    && s.conclusion.as_deref() == Some("success")
            });
            match policy::topic_job(step, elaborated) {
                policy::ReceiptJob::Proof => false,
                policy::ReceiptJob::Maintenance => true,
                policy::ReceiptJob::Wait => return Err(UPLOAD_PENDING),
                policy::ReceiptJob::Reject => return Err("stock_proof_step_not_successful"),
            }
        } else {
            false
        };
        // A topic's pinned workflow revision is in its original receipt. Select the
        // unique upload by name here and verify its position against that pin below.
        let upload_name = |step: &Step| {
            step.name == UPLOAD_STEP || stock && step.name == "Preserve actual inputs and receipts"
        };
        let mut uploads = steps.iter().filter(|step| upload_name(step));
        let step = uploads.next().ok_or_else(|| {
            if stock && !steps.is_empty() && job.conclusion.is_some()
                || !stock && steps.iter().any(|step| step.number == 10)
            {
                UPLOAD_UNAVAILABLE
            } else {
                UPLOAD_PENDING
            }
        })?;
        if uploads.next().is_some()
            || steps
                .iter()
                .filter(|other| other.number == step.number)
                .count()
                != 1
            || !stock && step.number != 10
            || step
                .conclusion
                .as_deref()
                .is_some_and(|value| value != "success")
        {
            return Err(UPLOAD_UNAVAILABLE);
        }
        let timestamp = |value: Option<&str>| {
            value
                .map(|value| stamp(Some(value)).ok_or(UPLOAD_UNAVAILABLE))
                .transpose()
        };
        let started = timestamp(step.started_at.as_deref())?;
        let completed = timestamp(step.completed_at.as_deref())?;
        let (Some(started), Some(completed)) = (started, completed) else {
            return Err(UPLOAD_PENDING);
        };
        if completed < started {
            return Err(UPLOAD_UNAVAILABLE);
        }
        if job.conclusion.is_none() || step.conclusion.is_none() {
            return Err(UPLOAD_PENDING);
        }
        Ok(UploadWindow {
            number: step.number,
            started,
            completed,
            policy_upgrade,
        })
    }

    async fn artifacts(&self, access: &ProofAccess<'_>) -> Verification<Artifacts> {
        let result: Artifacts = json(access.request(
            Method::GET,
            &format!(
                "repos/{}/actions/runs/{}/artifacts?per_page=100",
                self.slug, self.run
            ),
        ))
        .await?;
        if result.total_count != result.artifacts.len() {
            return Err("artifact_list_incomplete");
        }
        Ok(result)
    }
}

#[derive(Deserialize)]
struct MainActivity {
    #[serde(rename = "ref")]
    reference: String,
    before: String,
    after: String,
    timestamp: String,
}

fn check_main_activity(
    activity: &[MainActivity],
    baseline: &str,
    created: OffsetDateTime,
) -> Verification<()> {
    if activity.is_empty() {
        return Err("main_activity_pending");
    }
    // GitHub returns ref updates newest first. Read only the history needed to
    // establish which revision was current at the original event.
    for row in activity {
        let time = stamp(Some(&row.timestamp)).ok_or("main_activity_mismatch")?;
        if row.reference != MAIN_REF || !sha(&row.before) || !sha(&row.after) || time == created {
            return Err("main_activity_mismatch");
        }
        if time < created {
            return if row.after == baseline {
                Ok(())
            } else {
                Err("main_activity_mismatch")
            };
        }
    }
    Err("main_activity_mismatch")
}

async fn raw_file(
    access: &ProofAccess<'_>,
    prefix: &str,
    path: &str,
    revision: &str,
) -> Verification<Vec<u8>> {
    let request = access
        .raw(&format!("{prefix}/contents/{path}"))
        .query(&[("ref", revision)]);
    let response = provider_response(request, StatusCode::OK, "topic_workflow_unavailable").await?;
    bounded(response, MAX_JSON).await
}

pub(super) struct MergeEvidence {
    topic: TopicProof,
    pub number: u64,
    pub head: String,
    pub base: String,
}

pub(super) enum MergeRequest {
    Reported(String),
    Rejected(&'static str),
    Unknown,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct TopicProof {
    pull_id: String,
    head_repository: String,
    head_branch: String,
    author_id: String,
    #[serde(default)]
    base_sha: Option<String>,
}

impl TopicProof {
    fn check(
        &self,
        canonical: &CanonicalPull,
        attempt: &Attempt<'_>,
        number: u64,
        base: &str,
        head: &str,
    ) -> Verification<()> {
        if !policy::open_at_base(
            canonical.state.as_deref() == Some("open"),
            canonical.pull.base.sha == base,
        ) {
            return Err("merge_candidate_stale");
        }
        self.check_identity(canonical, attempt, number, head)
    }

    fn check_identity(
        &self,
        canonical: &CanonicalPull,
        attempt: &Attempt<'_>,
        number: u64,
        head: &str,
    ) -> Verification<()> {
        let pull = &canonical.pull;
        if !policy::bound_pull(policy::PullIdentity {
            pull: pull.number == number && pull.id.to_string() == self.pull_id,
            target: pull.base.repo.id == attempt.repository && pull.base.branch == "main",
            source: pull.head.repo.id.to_string() == self.head_repository
                && pull.head.branch == self.head_branch
                && pull.head.sha == head,
            author: canonical.user.id.to_string() == self.author_id,
        }) {
            return Err("merge_candidate_stale");
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct MainComparison {
    merge_base_commit: CommitRef,
    total_commits: usize,
    commits: Vec<ComparedCommit>,
}

#[derive(Deserialize)]
struct CommitRef {
    sha: String,
}

#[derive(Deserialize)]
struct ComparedCommit {
    sha: String,
    parents: Vec<CommitRef>,
}

#[derive(Deserialize)]
struct MergedPull {
    number: u64,
    base: PullRef,
    user: GithubId,
    merged_at: Option<String>,
    merge_commit_sha: Option<String>,
}

pub(super) struct FirstSolution {
    pub(super) owner: String,
    pub(super) number: u64,
    pub(super) head: String,
    pub(super) merge: String,
}

impl CanonicalPull {
    fn test_merge_sha(&self) -> Verification<&str> {
        // For an open mergeable PR, GitHub documents this as the test merge commit.
        match self.mergeable {
            Some(true) => self
                .merge_commit_sha
                .as_deref()
                .filter(|sha_value| sha(sha_value))
                .ok_or("merge_candidate_pending"),
            Some(false) => Err("merge_candidate_conflicts"),
            None => Err("merge_candidate_pending"),
        }
    }
}

fn check_candidate(
    candidate: &Value,
    head_commit: &Value,
    base: &str,
    head: &str,
    merge: &str,
) -> Verification<()> {
    let tree = head_commit["tree"]["sha"].as_str().filter(|tree| sha(tree));
    let parents = candidate["parents"].as_array().map(Vec::as_slice);
    if !policy::checked_tree(policy::MergeTree {
        candidate_identity: candidate["sha"] == merge,
        base_and_head_parents: matches!(parents, Some([first, second]) if first["sha"] == base && second["sha"] == head),
        head_identity: head_commit["sha"] == head,
        valid_head_tree: tree.is_some(),
        same_tree: candidate["tree"]["sha"].as_str() == tree,
    }) {
        return Err("merge_candidate_mismatch");
    }
    Ok(())
}

async fn fetch_source(access: &ProofAccess<'_>, run: &Run) -> Verification<Suite> {
    let source = access.request(Method::POST, "graphql").json(&json!({
        "query": SOURCE_QUERY,
        "variables": {"suite": run.check_suite_node_id}
    }));
    let result: Graphql<SourceData> = graphql(
        source,
        "workflowSource",
        |result: &Graphql<SourceData>| {
            (!result.errors.is_empty()).then_some(result.errors.as_slice())
        },
        "workflow_source_unavailable",
    )
    .await?;
    result.data.and_then(|data| data.node).ok_or(SOURCE_PENDING)
}

enum SourceBinding {
    Exact(&'static str),
    CurrentPartial,
    Later,
}

#[derive(Deserialize)]
struct Graphql<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<Value>,
}
#[derive(Deserialize)]
struct SourceData {
    node: Option<Suite>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Suite {
    id: Option<String>,
    app: Option<DatabaseId>,
    commit: Option<SourceCommit>,
    workflow_run: Option<SourceRun>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct DatabaseId {
    database_id: Option<u64>,
}
#[derive(Deserialize, Serialize)]
struct SourceCommit {
    oid: Option<String>,
    repository: Option<SourceRepo>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceRepo {
    database_id: Option<u64>,
    name_with_owner: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceRun {
    id: Option<String>,
    database_id: Option<u64>,
    run_attempt: Option<i64>,
    event: Option<String>,
    workflow: Option<Workflow>,
    file: Option<SourceFile>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Workflow {
    database_id: Option<u64>,
    resource_path: Option<String>,
}
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceFile {
    path: Option<String>,
    repository_name: Option<String>,
    repository_file_url: Option<String>,
}

impl SourceFile {
    fn agrees_with(&self, source: &str, allow_unpinned_ref: bool) -> bool {
        self.path.as_deref().is_none_or(|path| path == PATH)
            && self
                .repository_name
                .as_deref()
                .is_none_or(|name| name == source)
            && self.repository_file_url.as_deref().is_none_or(|url| {
                // A rerun can use a different ref. Only the exact attempt's
                // file URL can attest to its revision.
                url.strip_prefix(&format!("https://github.com/{source}/blob/"))
                    .and_then(|path| path.strip_suffix(&format!("/{PATH}")))
                    .is_some_and(|reference| {
                        reference == REVISION || (allow_unpinned_ref && !reference.is_empty())
                    })
            })
    }
}

#[derive(Deserialize)]
struct Jobs {
    total_count: usize,
    jobs: Vec<Job>,
}
#[derive(Deserialize)]
struct Job {
    name: Option<String>,
    run_id: u64,
    run_attempt: i64,
    head_sha: String,
    conclusion: Option<String>,
    steps: Option<Vec<Step>>,
}
#[derive(Deserialize)]
struct Step {
    number: u64,
    name: String,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
}
struct UploadWindow {
    number: u64,
    started: OffsetDateTime,
    completed: OffsetDateTime,
    policy_upgrade: bool,
}

impl UploadWindow {
    fn check_topic_step(&self, policy: &crate::provisioning::PaperPolicy) -> Verification<()> {
        if self.number != policy.receipt_upload_step {
            return Err(UPLOAD_UNAVAILABLE);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Artifacts {
    total_count: usize,
    artifacts: Vec<Artifact>,
}
#[derive(Deserialize)]
struct Artifact {
    id: u64,
    name: String,
    digest: Option<String>,
    size_in_bytes: usize,
    expired: bool,
    created_at: String,
    workflow_run: Option<ArtifactRun>,
}
#[derive(Deserialize)]
struct ArtifactRun {
    id: u64,
    repository_id: u64,
    head_repository_id: u64,
    head_sha: String,
}

impl Artifacts {
    fn original(
        &self,
        attempt: &Attempt<'_>,
        run: &Run,
        upload: &UploadWindow,
    ) -> Verification<&Artifact> {
        let mut in_window = false;
        let mut original = None;
        for item in &self.artifacts {
            let created = stamp(Some(&item.created_at)).ok_or("artifact_binding_mismatch")?;
            if created < upload.started
                || created > upload.completed
                || run.topic_workflow() && !item.name.starts_with("paper-proof-")
            {
                continue;
            }
            in_window = true;
            if item.compatible(attempt, run) && original.replace(item).is_some() {
                return Err("artifact_binding_mismatch");
            }
        }
        let digest = original.is_some_and(|item| item.digest.is_some());
        let run_bound = original.is_some_and(|item| item.workflow_run.is_some());
        let unique_name =
            (!digest || !run_bound) && original.is_some_and(|item| self.name_is_unique(&item.name));
        match policy::original_artifact(
            original.is_some(),
            digest,
            run_bound,
            unique_name,
            in_window,
        ) {
            policy::ArtifactEvidence::Original => original.ok_or("artifact_binding_mismatch"),
            policy::ArtifactEvidence::Unavailable => Err("artifact_unavailable"),
            policy::ArtifactEvidence::Mismatch => Err("artifact_binding_mismatch"),
        }
    }

    fn check_name(
        &self,
        artifact: &Artifact,
        number: u64,
        attempt: i64,
        stock: bool,
    ) -> Verification<()> {
        let prefix = if stock {
            "paper-proof"
        } else {
            "mathesis-proof-decision"
        };
        let expected = format!("{prefix}-{number}-{attempt}");
        if artifact.name != expected || !self.name_is_unique(&expected) {
            return Err("artifact_binding_mismatch");
        }
        Ok(())
    }

    fn name_is_unique(&self, name: &str) -> bool {
        self.artifacts
            .iter()
            .filter(|item| item.name == name)
            .count()
            == 1
    }
}

impl Artifact {
    fn compatible(&self, attempt: &Attempt<'_>, run: &Run) -> bool {
        self.id != 0
            && !self.expired
            && (1..=MAX_ARCHIVE).contains(&self.size_in_bytes)
            && self
                .digest
                .as_deref()
                .is_none_or(|value| value.strip_prefix("sha256:").is_some_and(sha256))
            && self.workflow_run.as_ref().is_none_or(|bound| {
                bound.id == attempt.run
                    && bound.repository_id == attempt.repository
                    && bound.head_repository_id == run.head_repository.id
                    && bound.head_sha == run.head_sha
            })
    }
}

pub(super) fn stamp(value: Option<&str>) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(value?, &Rfc3339).ok()
}

async fn json<T: DeserializeOwned>(request: RequestBuilder) -> Verification<T> {
    let response = provider_response(request, StatusCode::OK, "github_unavailable").await?;
    let diagnostic = ResponseDiagnostics::new(FailureCode::TargetReadUnavailable, &response);
    decode_provider_json(response, &diagnostic, None).await
}

async fn graphql<T: DeserializeOwned>(
    request: RequestBuilder,
    operation: &'static str,
    errors: fn(&T) -> Option<&[Value]>,
    error_reason: &'static str,
) -> Verification<T> {
    let response = provider_response_for(
        request,
        StatusCode::OK,
        "github_unavailable",
        Some(operation),
    )
    .await?;
    let diagnostic = ResponseDiagnostics::new(FailureCode::TargetReadUnavailable, &response);
    let result = decode_provider_json(response, &diagnostic, Some(operation)).await?;
    if let Some(errors) = errors(&result) {
        diagnostic.log(
            StatusCode::OK,
            Some(operation),
            "graphql_error",
            errors.iter().find_map(github::github_reason),
        );
        return Err(error_reason);
    }
    Ok(result)
}

async fn decode_provider_json<T: DeserializeOwned>(
    response: reqwest::Response,
    diagnostic: &ResponseDiagnostics,
    operation: Option<&str>,
) -> Verification<T> {
    let bytes = read_bounded(response, MAX_JSON)
        .await
        .inspect_err(|failure| {
            diagnostic.log(StatusCode::OK, operation, failure, None);
        })?;
    serde_json::from_slice(&bytes).map_err(|_| {
        diagnostic.log(StatusCode::OK, operation, "decode_failed", None);
        "invalid_github_response"
    })
}

async fn provider_response(
    request: RequestBuilder,
    expected: StatusCode,
    reason: &'static str,
) -> Verification<reqwest::Response> {
    provider_response_for(request, expected, reason, None).await
}

async fn provider_response_for(
    request: RequestBuilder,
    expected: StatusCode,
    reason: &'static str,
    operation: Option<&str>,
) -> Verification<reqwest::Response> {
    let code = FailureCode::TargetReadUnavailable;
    let response = github::send_proof_request(request, code).await;
    let response = match response {
        Ok(response) => github::expect_status_for(response, expected, code, operation).await,
        Err(error) => Err(error),
    };
    response.map_err(|error| {
        if error.is_transport_unavailable() {
            "github_temporarily_unavailable"
        } else {
            error
                .http_status()
                .map_or(reason, |status| read_status(status, reason))
        }
    })
}

fn read_status(status: StatusCode, reason: &'static str) -> &'static str {
    if temporary_status(status) {
        "github_temporarily_unavailable"
    } else {
        reason
    }
}

async fn bounded(response: reqwest::Response, limit: usize) -> Verification<Vec<u8>> {
    let diagnostic = ResponseDiagnostics::new(FailureCode::TargetReadUnavailable, &response);
    read_bounded(response, limit).await.inspect_err(|reason| {
        diagnostic.log(StatusCode::OK, None, reason, None);
    })
}

async fn read_bounded(mut response: reqwest::Response, limit: usize) -> Verification<Vec<u8>> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err("github_response_too_large");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "github_temporarily_unavailable")?
    {
        if chunk.len() > limit - bytes.len() {
            return Err("github_response_too_large");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn download(
    access: &ProofAccess<'_>,
    http: &reqwest::Client,
    slug: &str,
    artifact: &Artifact,
) -> Verification<Vec<u8>> {
    let request = access.request(
        Method::GET,
        &format!("repos/{slug}/actions/artifacts/{}/zip", artifact.id),
    );
    let response =
        provider_response(request, StatusCode::FOUND, "artifact_download_failed").await?;
    let url = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|value| url::Url::parse(value.to_str().ok()?).ok())
        .filter(|url| {
            #[cfg(test)]
            if access.is_test_origin(url) {
                return true;
            }
            download_host(url)
        });
    let Some(url) = url else {
        ResponseDiagnostics::new(FailureCode::TargetReadUnavailable, &response).log(
            StatusCode::FOUND,
            None,
            "invalid_download_redirect",
            None,
        );
        return Err("artifact_download_origin_mismatch");
    };
    // The artifact redirect is signed by GitHub. The storage request carries no App token.
    let response =
        provider_response(http.get(url), StatusCode::OK, "artifact_download_failed").await?;
    let bytes = bounded(response, MAX_ARCHIVE).await?;
    if bytes.len() != artifact.size_in_bytes
        || artifact.digest.as_deref() != Some(&format!("sha256:{}", hash(&bytes)))
    {
        return Err("artifact_digest_mismatch");
    }
    Ok(bytes)
}

fn download_host(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.domain().is_some_and(|host| {
            host.ends_with(".blob.core.windows.net")
                || host.ends_with(".actions.githubusercontent.com")
        })
}

#[derive(Deserialize)]
struct Registry {
    schema: String,
    repository: String,
    branch: String,
    harness_revision: String,
    environment: Value,
    targets: BTreeMap<String, Target>,
}
#[derive(Deserialize)]
struct Plan {
    schema: String,
    identity: Identity,
    branch: String,
    maintenance: bool,
    shards: Vec<Shard>,
}
#[derive(Deserialize, PartialEq)]
struct Identity {
    repository: String,
    pull_request: u64,
    contributor: String,
    contributor_id: u64,
    base: String,
    head: String,
    harness_revision: String,
}
#[derive(Deserialize)]
struct Shard {
    upstream_mode: Option<String>,
    upstream: Option<Upstream>,
    id: String,
    target: Target,
    environment: Value,
    environment_files: BTreeMap<String, String>,
    input_digest: String,
    verification: VerificationInput,
}
#[derive(Deserialize)]
struct Upstream {
    revision: String,
    modules: Vec<String>,
    module_packages: BTreeMap<String, String>,
    packages: Vec<PackagePin>,
}
#[derive(Deserialize)]
struct PackagePin {
    name: String,
    url: String,
    revision: String,
}
#[derive(Deserialize, PartialEq)]
struct Target {
    kind: String,
    state: String,
    target_digest: String,
    source: Value,
}
#[derive(Deserialize)]
struct VerificationInput {
    target_digest: String,
    toolchain: String,
}
#[derive(Deserialize)]
struct Receipt {
    upstream_revision: Option<String>,
    schema: String,
    identity: Identity,
    target: String,
    kind: String,
    source: Value,
    input_digest: String,
    receipt: Verdict,
    comparison: Comparison,
}
#[derive(Deserialize)]
struct Verdict {
    library_use: Option<mathesis_verifier::LibraryUse>,
    verdict: String,
    target_digest: String,
    solution_digest: String,
    toolchain: String,
}
#[derive(Deserialize)]
struct Comparison {
    backend: String,
    sandboxed: bool,
    lean_kernel: bool,
    nanoda: bool,
    target_digest: String,
    solution_digest: String,
    toolchain: String,
    report_digest: String,
}

pub(super) fn hash(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sha256(value: &str) -> bool {
    value.len() == 64 && sha(value)
}

fn check_upgrade_archive(
    attempt: &Attempt<'_>,
    run: &Run,
    pull: Option<&RunPull>,
    registry: &Registry,
    bytes: &[u8],
) -> Verification<Identity> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| INVALID_UPGRADE)?;
    if zip.len() != 2 || zip.has_overlapping_files().map_err(|_| INVALID_UPGRADE)? {
        return Err(INVALID_UPGRADE);
    }
    let plan: Plan = serde_json::from_slice(&entry(&mut zip, "plan.json", MAX_JSON)?)
        .map_err(|_| INVALID_UPGRADE)?;
    let elaboration: Value =
        serde_json::from_slice(&entry(&mut zip, "proof-output/elaboration.json", MAX_JSON)?)
            .map_err(|_| INVALID_UPGRADE)?;
    let identity = plan.identity;
    let id = &attempt.registration.target_id;
    let target_digest = &attempt.registration.target_digest;
    let valid_hash = |value: &Value| value.as_str().is_some_and(sha256);
    if !run.topic_workflow()
        || run.head_repository.id != attempt.repository
        || plan.schema != SCHEMA
        || plan.branch != "main"
        || !plan.maintenance
        || !plan.shards.is_empty()
        || identity.repository != attempt.slug
        || identity.head != run.head_sha
        || !sha(&identity.base)
        || !matches!(
            identity.harness_revision.as_str(),
            CHECKER
                | UPDATE_CHECKER
                | FORK_CHECKER
                | VERIFIED_FORK_CHECKER
                | SITE_REVIEW_CHECKER
                | RUN_UPSTREAM_CHECKER
                | MODULE_CACHE_CHECKER
                | ORIGINAL_EVENT_CHECKER
                | PUBLICATION_CHECKER
                | RELEASE_CACHE_CHECKER
        )
        || identity.base == attempt.registration.baseline_sha
            && identity.harness_revision != registry.harness_revision
        || identity.contributor_id == 0
        || identity.contributor.is_empty()
        || identity.pull_request == 0
        || pull.is_some_and(|pull| {
            pull.number != identity.pull_request || pull.base.sha != identity.base
        })
        || registry.schema != "mathesis.paper-targets.v1"
        || registry.repository != attempt.slug
        || registry.branch != "main"
        || !matches!(
            registry.harness_revision.as_str(),
            CHECKER
                | UPDATE_CHECKER
                | FORK_CHECKER
                | VERIFIED_FORK_CHECKER
                | SITE_REVIEW_CHECKER
                | RUN_UPSTREAM_CHECKER
                | MODULE_CACHE_CHECKER
                | ORIGINAL_EVENT_CHECKER
                | PUBLICATION_CHECKER
                | RELEASE_CACHE_CHECKER
        )
        || registry.targets.len() != 1
        || !registry
            .targets
            .get(id)
            .is_some_and(|target| target.state == "ready" && &target.target_digest == target_digest)
        || !registry.environment.is_object()
        || elaboration["schema"] != "mathesis.target-elaboration.v1"
        || elaboration["closed_prop_guard"] != true
        || elaboration["environment"] != registry.environment
        || elaboration["targets"] != json!({id: target_digest})
        || stamp(elaboration["checked_at"].as_str()).is_none()
        || !["lake-manifest.json", "lakefile.toml", "lean-toolchain"]
            .into_iter()
            .all(|key| valid_hash(&elaboration["environment_files"][key]))
    {
        return Err(INVALID_UPGRADE);
    }
    Ok(identity)
}

fn check_upgrade_paths(
    comparison: &Value,
    tree: &Value,
    base: &str,
    paths: &[&str],
) -> Verification<()> {
    if comparison["base_commit"]["sha"] != base
        || comparison["merge_base_commit"]["sha"] != base
        || tree["truncated"] != false
    {
        return Err(INVALID_UPGRADE);
    }
    let changes = comparison["files"].as_array().ok_or(INVALID_UPGRADE)?;
    let files = tree["tree"].as_array().ok_or(INVALID_UPGRADE)?;
    if changes.len() != paths.len()
        || !paths.iter().all(|path| {
            changes
                .iter()
                .any(|file| file["filename"] == *path && file["status"] == "modified")
                && files.iter().any(|file| {
                    file["path"] == *path && file["type"] == "blob" && file["mode"] == "100644"
                })
        })
    {
        return Err(INVALID_UPGRADE);
    }
    Ok(())
}

fn next_policy_upgrade(prior: Option<&str>, evidence: &Document) -> Verification<&'static str> {
    let checker = evidence
        .get_str("checkerRevision")
        .map_err(|_| OWNER_UNVERIFIED)?;
    // Older verified migration receipts only stored the checker at the PR base.
    let next = evidence
        .get("nextCheckerRevision")
        .map(|value| value.as_str().ok_or(OWNER_UNVERIFIED))
        .transpose()?;
    if let Some(release) = evidence.get("bookTemplateRevision") {
        return (release.as_str().is_some_and(sha)
            && checker == ORIGINAL_EVENT_CHECKER
            && next == Some(checker)
            && prior.is_none_or(|pin| pin == checker))
        .then_some(ORIGINAL_EVENT_CHECKER)
        .ok_or(OWNER_UNVERIFIED);
    }
    let revision = |pin: &str| match pin {
        CHECKER => policy::Checker::Original,
        UPDATE_CHECKER => policy::Checker::Updates,
        FORK_CHECKER => policy::Checker::Fork,
        VERIFIED_FORK_CHECKER => policy::Checker::VerifiedFork,
        SITE_REVIEW_CHECKER => policy::Checker::SiteReview,
        RUN_UPSTREAM_CHECKER => policy::Checker::RunUpstream,
        MODULE_CACHE_CHECKER => policy::Checker::ModuleCache,
        ORIGINAL_EVENT_CHECKER => policy::Checker::OriginalEvent,
        PUBLICATION_CHECKER => policy::Checker::Publication,
        RELEASE_CACHE_CHECKER => policy::Checker::ReleaseCache,
        INDEX_COVERAGE_CHECKER => policy::Checker::IndexCoverage,
        _ => policy::Checker::Unknown,
    };
    match policy::migration(prior.map(revision), revision(checker), next.map(revision)) {
        Some(policy::Checker::Original) => Ok(CHECKER),
        Some(policy::Checker::Updates) => Ok(UPDATE_CHECKER),
        Some(policy::Checker::Fork) => Ok(FORK_CHECKER),
        Some(policy::Checker::VerifiedFork) => Ok(VERIFIED_FORK_CHECKER),
        Some(policy::Checker::SiteReview) => Ok(SITE_REVIEW_CHECKER),
        Some(policy::Checker::RunUpstream) => Ok(RUN_UPSTREAM_CHECKER),
        Some(policy::Checker::ModuleCache) => Ok(MODULE_CACHE_CHECKER),
        Some(policy::Checker::OriginalEvent) => Ok(ORIGINAL_EVENT_CHECKER),
        Some(policy::Checker::ReleaseCache) => Ok(RELEASE_CACHE_CHECKER),
        Some(policy::Checker::IndexCoverage) => Ok(INDEX_COVERAGE_CHECKER),
        _ => Err(OWNER_UNVERIFIED),
    }
}

fn check_upgrade_registry(
    original: &[u8],
    candidate: &[u8],
    checker: &str,
) -> Verification<&'static str> {
    let mut expected: Value = serde_json::from_slice(original).map_err(|_| INVALID_UPGRADE)?;
    let candidate: Value = serde_json::from_slice(candidate).map_err(|_| INVALID_UPGRADE)?;
    let expected_registry = expected.as_object_mut().ok_or(INVALID_UPGRADE)?;
    if expected_registry
        .get("harness_revision")
        .and_then(Value::as_str)
        != Some(checker)
    {
        return Err(INVALID_UPGRADE);
    }
    let next = match checker {
        CHECKER if !expected_registry.contains_key("allow_solution_updates") => {
            expected_registry.insert("harness_revision".into(), json!(UPDATE_CHECKER));
            UPDATE_CHECKER
        }
        UPDATE_CHECKER
            if expected_registry
                .get("allow_solution_updates")
                .is_none_or(|value| value == false) =>
        {
            expected_registry.insert("allow_solution_updates".into(), json!(true));
            UPDATE_CHECKER
        }
        _ if expected_registry.get("allow_solution_updates") == Some(&Value::Bool(true)) => {
            let next = match checker {
                UPDATE_CHECKER => FORK_CHECKER,
                FORK_CHECKER => VERIFIED_FORK_CHECKER,
                VERIFIED_FORK_CHECKER if candidate["harness_revision"] == SITE_REVIEW_CHECKER => {
                    SITE_REVIEW_CHECKER
                }
                VERIFIED_FORK_CHECKER | SITE_REVIEW_CHECKER => RUN_UPSTREAM_CHECKER,
                RUN_UPSTREAM_CHECKER if candidate["harness_revision"] == MODULE_CACHE_CHECKER => {
                    MODULE_CACHE_CHECKER
                }
                RUN_UPSTREAM_CHECKER | MODULE_CACHE_CHECKER => ORIGINAL_EVENT_CHECKER,
                PUBLICATION_CHECKER => RELEASE_CACHE_CHECKER,
                RELEASE_CACHE_CHECKER => INDEX_COVERAGE_CHECKER,
                _ => return Err(INVALID_UPGRADE),
            };
            expected_registry.insert("harness_revision".into(), json!(next));
            next
        }
        _ => return Err(INVALID_UPGRADE),
    };
    if candidate != expected {
        return Err(INVALID_UPGRADE);
    }
    Ok(next)
}

// The admitted proposition uses a fixed Mathlib base. A proof run can extend
// that exact base with the upstream commit compiled for this attempt.
fn proof_environment_matches(
    admitted: &Value,
    prepared: &Value,
    used: Option<&mathesis_verifier::LibraryUse>,
    resolve_upstream: bool,
    mode: Option<&str>,
    selected: Option<&Upstream>,
    recorded: Option<&str>,
) -> bool {
    let upstream = match (resolve_upstream, mode, selected, recorded) {
        (false, None, None, None) => policy::ProofUpstream::Absent,
        (true, Some("disabled"), None, None)
            if used.is_none() && admitted.get("libraries").is_none() =>
        {
            policy::ProofUpstream::Absent
        }
        (true, Some("trureturing"), Some(upstream), Some(revision)) => {
            policy::ProofUpstream::Selected(policy::UpstreamSelection {
                revision_bound: upstream.revision == revision
                    && revision.len() == 40
                    && sha(revision)
                    && admitted.get("libraries").is_none()
                    && upstream.modules.iter().eq(upstream.module_packages.keys()),
                imports_library: !upstream.modules.is_empty(),
                has_library_report: used.is_some(),
                compiled_library_bound: used.is_some_and(|usage| {
                    compiled_library_matches(admitted, prepared, usage, upstream)
                }),
            })
        }
        _ => policy::ProofUpstream::Incomplete,
    };
    policy::proof_environment(resolve_upstream, admitted == prepared, upstream)
}

fn compiled_library_matches(
    admitted: &Value,
    prepared: &Value,
    used: &mathesis_verifier::LibraryUse,
    upstream: &Upstream,
) -> bool {
    let Some(libraries) = prepared["libraries"].as_array() else {
        return false;
    };
    let mut origins =
        BTreeMap::from([("trureturing", (TRURETURING_URL, upstream.revision.as_str()))]);
    for pin in &upstream.packages {
        if !sha(&pin.revision)
            || pin.revision.len() != 40
            || origins
                .insert(&pin.name, (pin.url.trim_end_matches(".git"), &pin.revision))
                .is_some()
        {
            return false;
        }
    }
    let mut roots_by_package = BTreeMap::<&str, BTreeSet<&str>>::new();
    for (module, package) in &upstream.module_packages {
        roots_by_package
            .entry(package)
            .or_default()
            .insert(module.split('.').next().unwrap_or_default());
    }
    let mut expected = admitted.clone();
    expected["libraries"] = prepared["libraries"].clone();
    if expected != *prepared || libraries.len() != roots_by_package.len() {
        return false;
    }
    let direct_matches = roots_by_package.iter().all(|(name, roots)| {
        let Some(&(url, revision)) = origins.get(name) else {
            return false;
        };
        libraries.iter().any(|lib| {
            lib["name"] == *name
                && lib["url"] == url
                && lib["revision"] == revision
                && lib["roots"] == json!(roots)
        })
    });
    // References to re-exported declarations can add a locked library to the
    // compiler report even when the proof only imports its parent package.
    let cited: BTreeSet<_> = roots_by_package
        .keys()
        .copied()
        .chain(used.declarations.iter().map(|decl| decl.library.as_str()))
        .collect();
    direct_matches
        && used.libraries.len() == cited.len()
        && cited.into_iter().all(|name| {
            let Some(&(url, revision)) = origins.get(name) else {
                return false;
            };
            used.libraries.iter().any(|pin| {
                pin.name == name && pin.url.as_deref() == Some(url) && pin.revision == revision
            })
        })
}

fn check_archive(
    attempt: &Attempt<'_>,
    run: &Run,
    pull: Option<&RunPull>,
    registry: Registry,
    bytes: &[u8],
) -> Verification<(Receipt, ProofVerdict)> {
    let invalid = "invalid_original_artifact";
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid)?;
    if zip.len() != 3 || zip.has_overlapping_files().map_err(|_| invalid)? {
        return Err(invalid);
    }
    let plan: Plan =
        serde_json::from_slice(&entry(&mut zip, "plan.json", MAX_JSON)?).map_err(|_| invalid)?;
    let receipt: Receipt =
        serde_json::from_slice(&entry(&mut zip, "proof-output/receipt.json", MAX_JSON)?)
            .map_err(|_| invalid)?;
    let log = entry(&mut zip, "proof-output/kernel.log", MAX_LOG)?;
    let [shard] = plan.shards.as_slice() else {
        return Err("target_binding_mismatch");
    };
    let registered = attempt.registration;
    if registry.schema != "mathesis.paper-targets.v1"
        || registry.repository != attempt.slug
        || registry.branch != "main"
        || paper_policy(&registry.harness_revision).is_none()
        || registry.targets.len() != 1
        || registry.targets.get(&registered.target_id) != Some(&shard.target)
        || plan.schema != SCHEMA
        || plan.branch != "main"
        || plan.maintenance
        || shard.id != registered.target_id
        || shard.target.target_digest != registered.target_digest
        || !matches!(
            shard.target.kind.as_str(),
            "open-question" | "written-result"
        )
        || shard.target.state != "ready"
        || !sha256(&shard.target.target_digest)
        || shard.verification.target_digest != registered.target_digest
        || !registry.environment.is_object()
        || !proof_environment_matches(
            &registry.environment,
            &shard.environment,
            receipt.receipt.library_use.as_ref(),
            paper_policy(&plan.identity.harness_revision)
                .is_some_and(|policy| policy.resolve_upstream)
                && run.topic_workflow(),
            shard.upstream_mode.as_deref(),
            shard.upstream.as_ref(),
            receipt.upstream_revision.as_deref(),
        )
        || shard.environment_files.is_empty()
        || !shard.environment_files.values().all(|value| sha256(value))
        || !sha256(&shard.input_digest)
    {
        return Err("target_binding_mismatch");
    }
    let identity = &plan.identity;
    if identity.repository != attempt.slug
        || identity.pull_request == 0
        || pull.is_some_and(|pull| {
            identity.pull_request != pull.number || identity.base != pull.base.sha
        })
        || !sha(&identity.base)
        || identity.head != run.head_sha
        || !policy::checker_allowed(
            run.topic_workflow(),
            identity.base == registered.baseline_sha,
            paper_policy(&identity.harness_revision).is_some(),
            identity.harness_revision == CHECKER,
            registry.harness_revision == CHECKER,
        )
        || identity.contributor_id == 0
        || identity.contributor.is_empty()
        || receipt.identity != *identity
    {
        return Err("receipt_identity_mismatch");
    }
    let verdict = &receipt.receipt;
    let comparison = &receipt.comparison;
    if receipt.schema != SCHEMA
        || !policy::kernel_evidence(policy::KernelReceipt {
            target_bound: receipt.target == shard.id
                && receipt.kind == shard.target.kind
                && receipt.source == shard.target.source
                && receipt.input_digest == shard.input_digest
                && verdict.target_digest == registered.target_digest
                && comparison.target_digest == registered.target_digest,
            solution_bound: sha256(&verdict.solution_digest)
                && comparison.solution_digest == verdict.solution_digest,
            toolchain_bound: !verdict.toolchain.is_empty()
                && verdict.toolchain == shard.verification.toolchain
                && comparison.toolchain == verdict.toolchain,
            comparator_bound: comparison.backend == "lean-lake-comparator.v1",
            sandboxed: comparison.sandboxed,
            lean_kernel: comparison.lean_kernel,
            nanoda: comparison.nanoda,
            log_bound: comparison.report_digest == hash(&log),
        })
    {
        return Err("receipt_evidence_mismatch");
    }
    // Mathesis aggregates a written result's disproof as source-conflict.
    // The verified raw receipt carries the mathematical verdict for the fixed proposition.
    let verdict = ProofVerdict::parse(&verdict.verdict).ok_or("unknown_receipt_verdict")?;
    Ok((receipt, verdict))
}

fn entry(
    zip: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
    limit: usize,
) -> Verification<Vec<u8>> {
    let invalid = "invalid_original_artifact";
    let file = zip.by_name(name).map_err(|_| invalid)?;
    if !file.is_file() || file.is_symlink() || file.size() == 0 || file.size() > limit as u64 {
        return Err(invalid);
    }
    let size = file.size() as usize;
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid)?;
    if bytes.len() != size {
        return Err(invalid);
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "../../tests/proof_receipts.rs"]
mod tests;

#[cfg(test)]
mod availability_tests {
    use super::*;

    fn with_attempt(test: impl FnOnce(&Attempt<'_>, &Run, &Value)) {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/proof-receipt-provider.json"
        ))
        .unwrap();
        let run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
        let registration = Registration::read(&doc! {
            "problemId": "L4H-20261203-000000-ABCD-Fixed-Proposition",
            "target": {
                "id": "fixed-proposition",
                "digest": hash(b"fixed proposition"),
                "baselineSha": &run.pull_requests[0].base.sha,
            },
            "repository": {"id": run.repository.id.to_string(), "installationId": "20"},
        })
        .unwrap();
        let attempt = Attempt {
            registration: &registration,
            slug: &run.repository.full_name,
            repository: run.repository.id,
            run: run.id,
            attempt: run.run_attempt,
        };
        test(&attempt, &run, &fixture);
    }

    #[test]
    fn missing_source_file_is_pending_only_when_present_fields_agree() {
        with_attempt(|attempt, run, fixture| {
            let node = &fixture["source"]["data"]["node"];
            let check = |node: &Value| {
                attempt.check_source(run, &serde_json::from_value(node.clone()).unwrap())
            };
            for (missing, contradicted, wrong_value) in [
                (
                    "/workflowRun/file",
                    "/workflowRun/workflow/resourcePath",
                    json!("/wrong/path"),
                ),
                ("/workflowRun", "/commit/repository/databaseId", json!(123)),
                ("/commit", "/workflowRun/runAttempt", json!(0)),
                (
                    "/app/databaseId",
                    "/workflowRun/file/repositoryFileUrl",
                    json!("https://example.com"),
                ),
                (
                    "/workflowRun/file/path",
                    "/workflowRun/file/repositoryName",
                    json!(ORGANIZATION_SOURCE),
                ),
            ] {
                let mut partial = node.clone();
                *partial.pointer_mut(missing).unwrap() = Value::Null;
                assert_eq!(check(&partial), Err(SOURCE_PENDING), "{missing}");
                *partial.pointer_mut(contradicted).unwrap() = wrong_value;
                assert_eq!(check(&partial), Err(SOURCE_MISMATCH), "{contradicted}");
            }
        });
    }

    #[test]
    fn uses_captured_source_only_for_matching_exact_or_historical_attempt() {
        with_attempt(|attempt, run, fixture| {
            let node = &fixture["source"]["data"]["node"];
            let capture_needed = |node: &Value, saved: &Document| {
                attempt.verify_source(run, &serde_json::from_value(node.clone()).unwrap(), saved)
            };
            let check = |node: &Value, saved: &Document| capture_needed(node, saved).map(|_| ());
            let captured: Suite = serde_json::from_value(node.clone()).unwrap();
            let mut saved = doc! {
                "expiresAt": DateTime::from_millis(DateTime::now().timestamp_millis() + 60_000),
                "workflowSource": serialize_to_document(&captured).unwrap(),
            };
            assert_eq!(capture_needed(node, &doc! {}), Ok(true));
            assert_eq!(capture_needed(node, &saved), Ok(false));
            let mut live = node.clone();
            live["workflowRun"]["file"] = Value::Null;
            assert_eq!(check(&live, &doc! {}), Err(SOURCE_PENDING));
            assert_eq!(check(&live, &saved), Ok(()));

            let mut wrong_path = live.clone();
            wrong_path["workflowRun"]["workflow"]["resourcePath"] = json!(format!(
                "/{}/actions/workflows/required/{ORGANIZATION_SOURCE}/{PATH}",
                attempt.slug
            ));
            assert_eq!(check(&wrong_path, &saved), Err(SOURCE_MISMATCH));
            let mut missing_identity = live.clone();
            missing_identity["workflowRun"]["workflow"]["resourcePath"] = Value::Null;
            assert_eq!(check(&missing_identity, &doc! {}), Err(SOURCE_PENDING));
            assert_eq!(check(&missing_identity, &saved), Ok(()));
            missing_identity["workflowRun"]["file"] =
                json!({"repositoryName": ORGANIZATION_SOURCE});
            assert_eq!(check(&missing_identity, &saved), Err(SOURCE_MISMATCH));

            let mut rerun = node.clone();
            rerun["workflowRun"]["runAttempt"] = json!(attempt.attempt + 1);
            rerun["workflowRun"]["file"]["repositoryFileUrl"] =
                json!(format!("https://github.com/{SOURCE}/blob/main/{PATH}"));
            assert_eq!(check(&rerun, &saved), Ok(()));
            assert_eq!(check(&rerun, &doc! {}), Err("workflow_source_unavailable"));
            rerun["workflowRun"]["runAttempt"] = Value::Null;
            assert_eq!(check(&rerun, &saved), Err(SOURCE_PENDING));
            rerun["workflowRun"]["file"]["path"] = json!("wrong");
            assert_eq!(check(&rerun, &saved), Err(SOURCE_MISMATCH));
            rerun["workflowRun"]["file"]["path"] = json!(PATH);
            rerun["workflowRun"]["runAttempt"] = json!(attempt.attempt);
            assert_eq!(check(&rerun, &saved), Err(SOURCE_MISMATCH));

            let mut wrong_capture = node.clone();
            wrong_capture["workflowRun"]["runAttempt"] = json!(attempt.attempt + 1);
            saved.insert(
                "workflowSource",
                serialize_to_document(&wrong_capture).unwrap(),
            );
            assert_eq!(check(&live, &saved), Err(SOURCE_MISMATCH));
            assert_eq!(check(node, &saved), Err(SOURCE_MISMATCH));
            saved.insert("expiresAt", DateTime::from_millis(0));
            assert_eq!(check(&live, &saved), Err(SOURCE_PENDING));
        });
    }

    #[test]
    fn pending_upload_fields_do_not_mask_contradictions() {
        with_attempt(|attempt, run, fixture| {
            let jobs = &fixture["jobs"];
            let check = |jobs: &Value| {
                attempt
                    .check_upload(run, &serde_json::from_value(jobs.clone()).unwrap())
                    .map(|_| ())
            };
            assert_eq!(check(jobs), Ok(()));
            for count in [0, 1] {
                assert_eq!(
                    check(&json!({"total_count": count, "jobs": []})),
                    Err(UPLOAD_PENDING)
                );
            }
            for field in [
                "/jobs/0/conclusion",
                "/jobs/0/steps",
                "/jobs/0/steps/0/conclusion",
                "/jobs/0/steps/0/started_at",
                "/jobs/0/steps/0/completed_at",
            ] {
                let mut partial = jobs.clone();
                *partial.pointer_mut(field).unwrap() = Value::Null;
                assert_eq!(check(&partial), Err(UPLOAD_PENDING), "{field}");
                partial["jobs"][0]["run_attempt"] = json!(attempt.attempt + 1);
                assert_eq!(check(&partial), Err(UPLOAD_UNAVAILABLE), "{field}");
            }
            for (field, value) in [
                ("/total_count", json!(2)),
                ("/jobs/0/steps/0/name", json!("wrong")),
                ("/jobs/0/steps/0/number", json!(11)),
                ("/jobs/0/steps/0/conclusion", json!("failure")),
                ("/jobs/0/steps/0/completed_at", json!("malformed")),
                (
                    "/jobs/0/steps/0/completed_at",
                    json!("2026-12-01T23:47:10Z"),
                ),
            ] {
                let mut contradicted = jobs.clone();
                contradicted["jobs"][0]["conclusion"] = Value::Null;
                *contradicted.pointer_mut(field).unwrap() = value;
                assert_eq!(check(&contradicted), Err(UPLOAD_UNAVAILABLE), "{field}");
            }
        });
    }

    #[test]
    fn topic_upload_uses_the_position_in_the_proof_workflow_pin() {
        with_attempt(|attempt, _, fixture| {
            let mut topic = fixture["attempt"].clone();
            topic["path"] = json!(PROOF_WORKFLOW);
            topic["event"] = json!("pull_request_target");
            let run = serde_json::from_value(topic).unwrap();
            let mut jobs = fixture["jobs"].clone();
            let job = &mut jobs["jobs"][0];
            job["name"] = json!("Paper contribution checks");
            job["steps"][0]["name"] = json!("Preserve actual inputs and receipts");
            job["steps"][0]["number"] = json!(18);
            job["steps"].as_array_mut().unwrap().extend([
                json!({"number":16,"name":"Check the exact proof in the offline sandbox","conclusion":"success"}),
                json!({"number":19,"name":"Clean disposable sources and build scratch","conclusion":"success"}),
            ]);
            let check = |jobs: &Value, checker: &str| {
                let jobs = serde_json::from_value(jobs.clone()).unwrap();
                let upload = attempt.check_upload(&run, &jobs)?;
                upload.check_topic_step(paper_policy(checker).unwrap())
            };
            let current = "e23bd358a985e46c85333ec5d51cdba90b7c58e2";
            assert_eq!(check(&jobs, current), Ok(()));
            assert_eq!(check(&jobs, CHECKER), Err(UPLOAD_UNAVAILABLE));
            let mut duplicate = jobs.clone();
            duplicate["jobs"][0]["steps"][2]["name"] = json!(UPLOAD_STEP);
            assert_eq!(check(&duplicate, current), Err(UPLOAD_UNAVAILABLE));
            duplicate["jobs"][0]["steps"][2]["name"] = json!("other");
            duplicate["jobs"][0]["steps"][2]["number"] = json!(18);
            assert_eq!(check(&duplicate, current), Err(UPLOAD_UNAVAILABLE));
            jobs["jobs"][0]["steps"][0]["number"] = json!(19);
            jobs["jobs"][0]["steps"][2]["number"] = json!(20);
            assert_eq!(check(&jobs, CHECKER), Ok(()));
            assert_eq!(check(&jobs, current), Err(UPLOAD_UNAVAILABLE));
        });
    }

    #[test]
    fn absent_or_incomplete_artifacts_are_pending_without_conflicting_metadata() {
        with_attempt(|attempt, run, fixture| {
            let mut item = fixture["artifact"].clone();
            item["size_in_bytes"] = json!(1000);
            item["digest"] = json!(format!("sha256:{}", hash(b"archive")));
            let upload = UploadWindow {
                number: 10,
                started: stamp(Some("2026-12-01T23:47:11Z")).unwrap(),
                completed: stamp(Some("2026-12-01T23:47:13Z")).unwrap(),
                policy_upgrade: false,
            };
            let check = |items: Vec<Value>| {
                let artifacts: Artifacts =
                    serde_json::from_value(json!({"total_count": items.len(), "artifacts": items}))
                        .unwrap();
                artifacts
                    .original(attempt, run, &upload)
                    .map(|item| item.id)
            };
            let mut earlier = item.clone();
            earlier["created_at"] = json!("2026-12-01T23:47:10Z");
            earlier["name"] = json!("mathesis-proof-decision-4-2");
            assert_eq!(check(vec![]), Err("artifact_unavailable"));
            assert_eq!(check(vec![earlier.clone()]), Err("artifact_unavailable"));
            assert_eq!(check(vec![earlier, item.clone()]), Ok(123456));
            assert_eq!(
                check(vec![item.clone(), item.clone()]),
                Err("artifact_binding_mismatch")
            );
            for field in ["digest", "workflow_run"] {
                let mut partial = item.clone();
                partial[field] = Value::Null;
                assert_eq!(check(vec![partial.clone()]), Err("artifact_unavailable"));
                assert_eq!(
                    check(vec![item.clone(), partial.clone()]),
                    Err("artifact_binding_mismatch")
                );
                let mut duplicate_name = item.clone();
                duplicate_name["created_at"] = json!("2026-12-01T23:47:10Z");
                assert_eq!(
                    check(vec![duplicate_name, partial.clone()]),
                    Err("artifact_binding_mismatch")
                );
                partial["expired"] = json!(true);
                assert_eq!(check(vec![partial]), Err("artifact_binding_mismatch"));
            }
            let mut wrong_digest = item.clone();
            wrong_digest["digest"] = json!("sha256:invalid");
            wrong_digest["workflow_run"] = Value::Null;
            assert_eq!(check(vec![wrong_digest]), Err("artifact_binding_mismatch"));
            item["workflow_run"]["head_sha"] = json!("wrong");
            item["digest"] = Value::Null;
            assert_eq!(check(vec![item.clone()]), Err("artifact_binding_mismatch"));
            item["created_at"] = json!("malformed");
            assert_eq!(check(vec![item]), Err("artifact_binding_mismatch"));
        });
    }
}

#[cfg(test)]
mod kind_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn raw_receipt_decides_the_same_baseline_target_for_both_kinds() {
        for kind in ["open-question", "written-result"] {
            for verdict in ["proved", "disproved"] {
                assert_eq!(
                    verify_kind(kind, kind, kind, verdict),
                    Ok(verdict.to_owned()),
                    "{kind} {verdict}"
                );
            }
        }
    }

    #[test]
    fn rejects_mismatched_kinds_and_nonmathematical_outcomes() {
        assert_eq!(
            verify_kind(
                "open-question",
                "written-result",
                "written-result",
                "proved"
            ),
            Err("target_binding_mismatch")
        );
        assert_eq!(
            verify_kind(
                "written-result",
                "written-result",
                "open-question",
                "disproved"
            ),
            Err("receipt_evidence_mismatch")
        );
        assert_eq!(
            verify_kind("unsupported", "unsupported", "unsupported", "proved"),
            Err("target_binding_mismatch")
        );
        for verdict in ["source-conflict", "failed"] {
            assert_eq!(
                verify_kind(
                    "written-result",
                    "written-result",
                    "written-result",
                    verdict
                ),
                Err("unknown_receipt_verdict")
            );
        }
    }

    fn verify_kind(
        baseline_kind: &str,
        plan_kind: &str,
        receipt_kind: &str,
        verdict: &str,
    ) -> Verification<String> {
        const PROBLEM_ID: &str = "L4H-20261203-000000-ABCD-Fixed-Proposition";
        const TARGET_ID: &str = "fixed-proposition";
        let fixture: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/proof-receipt-provider.json"
        ))
        .unwrap();
        let run: Run = serde_json::from_value(fixture["attempt"].clone()).unwrap();
        let pull = &run.pull_requests[0];
        let slug = run.repository.full_name.as_str();
        let log = b"original kernel result";
        let target_digest = hash(b"fixed Lean proposition");
        let solution_digest = hash(b"submitted Lean solution");
        let input_digest = hash(b"prepared inputs");
        let toolchain = "leanprover/lean4:v4.35.0";
        let registration = Registration::read(&doc! {
            "problemId": PROBLEM_ID,
            "target": {"id": TARGET_ID, "digest": &target_digest, "baselineSha": &pull.base.sha},
            "repository": {"id": run.repository.id.to_string(), "installationId": "20"},
        })
        .unwrap();
        let attempt = Attempt {
            registration: &registration,
            slug,
            repository: run.repository.id,
            run: run.id,
            attempt: run.run_attempt,
        };
        let identity = json!({
            "repository": slug, "pull_request": pull.number, "contributor": "fixture-author",
            "contributor_id": 234, "base": pull.base.sha, "head": run.head_sha,
            "harness_revision": CHECKER,
        });
        let environment = &fixture["registry"]["environment"];
        let source = json!({"locator": "fixture", "path": "source.md"});
        let target = |kind| {
            json!({
                "kind": kind, "state": "ready", "target_digest": target_digest, "source": source,
            })
        };
        let registry = serde_json::from_value(json!({
            "schema": "mathesis.paper-targets.v1", "repository": slug, "branch": "main",
            "harness_revision": CHECKER, "environment": environment,
            "targets": {TARGET_ID: target(baseline_kind)},
        }))
        .unwrap();
        let plan = json!({
            "schema": SCHEMA, "identity": identity, "branch": "main", "maintenance": false,
            "shards": [{
                "id": TARGET_ID, "target": target(plan_kind), "environment": environment,
                "input_digest": input_digest, "environment_files": {"lean-toolchain": hash(toolchain.as_bytes())},
                "verification": {"target_digest": target_digest, "toolchain": toolchain},
            }],
        });
        let receipt = json!({
            "schema": SCHEMA, "identity": identity, "target": TARGET_ID, "kind": receipt_kind,
            "source": source, "input_digest": input_digest,
            "receipt": {"verdict": verdict, "target_digest": target_digest, "solution_digest": solution_digest, "toolchain": toolchain},
            "comparison": {
                "backend": "lean-lake-comparator.v1", "sandboxed": true, "lean_kernel": true, "nanoda": true,
                "target_digest": target_digest, "solution_digest": solution_digest, "toolchain": toolchain,
                "report_digest": hash(log),
            },
        });
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, contents) in [
            ("plan.json", serde_json::to_vec(&plan).unwrap()),
            (
                "proof-output/receipt.json",
                serde_json::to_vec(&receipt).unwrap(),
            ),
            ("proof-output/kernel.log", log.to_vec()),
        ] {
            zip.start_file(path, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&contents).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        check_archive(&attempt, &run, Some(pull), registry, &bytes)
            .map(|(_, verdict)| verdict.as_str().to_owned())
    }
}
