use super::*;
use crate::provisioning::{ProblemProvisioner, PROBLEM_INPUT_WORKFLOW};
use mongodb::bson::{doc, oid::ObjectId, Document};

#[path = "verify_generation.rs"]
mod verification;
pub(super) use verification::{generated_review_actor, portal_author};

const PATH: &str = "problem.json";
const GENERATOR: &str = ".github/problem-input.cjs";
const DECLARATION: &str = ".github/problem-input.json";
const SCHEMA: &str = "lean4human.problem.v1";

// The verified initial tree pins the generator and workflow for this topic.
// The protected declaration selects the wire format across template revisions.
// verus-boundary 1c7c1d3bcb7bac53a0f51a1e65386e95dca4894e7e686e23013d7589bba5e308 Loads the pinned recursive GitHub tree and passes it to the template policy.
pub(in crate::provisioning) async fn supported(
    reader: &ReadSession<'_>,
    repo: &Repository,
    verified: &VerifiedRepository,
) -> Result<bool, Failure> {
    supports_input(&git_tree(reader, repo, &verified.initial_tree_sha).await?)
}

// verus-boundary 6a7f8a7a28348eff59e6a2ecc3a55405a4b7e190ca4b4ce4f0da91569dc7a42e Reads the three protected entries in the verified Git tree and matches the canonical declaration for problem_input_template.
pub(in crate::provisioning) fn supports_input(tree: &GitTree) -> Result<bool, Failure> {
    let workflow = tree.regular_blob_oid(PROBLEM_INPUT_WORKFLOW)?;
    let script = tree.regular_blob_oid(GENERATOR)?;
    let declaration = tree.regular_blob_oid(DECLARATION)?;
    let expected = git_blob_oid(format!("{{\"schema\":\"{SCHEMA}\"}}\n").as_bytes());
    crate::repository_policy::problem_input_template(
        workflow.is_some(),
        script.is_some(),
        declaration.is_some(),
        declaration == Some(expected.as_str()),
    )
    .ok_or_else(|| FailureCode::TemplateUnavailable.into())
}

impl ProblemProvisioner {
    // verus-boundary 0897a4f645630c303104711cd05141cf0f767288fe31346a09ef0b975720aca3 Rebuilds the reserved correction and conditionally claims a single administrator-confirmed PUT.
    pub(crate) async fn reissue_correction(
        &self,
        id: ObjectId,
        row: &Document,
        input: &Document,
    ) -> Result<bool, Failure> {
        let mut filter = doc! {
            "_id": id, "problemInput":input, "provisioning.step":"awaiting_target",
            "sourceCorrection.changes":{"$exists":true},
            "revision":row.get_i64("revision").map_err(|_| WORKSPACE)?,
        };
        let Some(pending) = self
            .publisher_attempt(filter.clone())
            .await
            .map_err(|_| READ)?
        else {
            return Ok(false);
        };
        let verified = &pending.verified;
        let frozen = crate::publishing::correction_input(row).map_err(|_| WORKSPACE)?;
        let base = input.get_str("base").map_err(|_| WORKSPACE)?;
        let blob = input.get_str("blob").map_err(|_| WORKSPACE)?;
        let previous = frozen.manuscript.as_ref().ok_or(WORKSPACE)?;
        require(
            verified.publication_commit_sha.as_deref() == Some(&previous.previous_revision),
            WORKSPACE,
        )?;
        let github = self
            .github
            .as_ref()
            .ok_or(FailureCode::GithubAppNotConfigured)?;
        let session = github.installation().await?;
        require(
            crate::repository_policy::installation_scope(
                session.owner_id == pending.intent.owner_id,
                session.installation_id == verified.installation_id,
            ),
            FailureCode::InstallationScope,
        )?;
        let repo = pending
            .attempt
            .read_repository(&session.reader, &pending.intent, verified)
            .await?;
        let head = session.reader.initial_commit(&repo).await?;
        if head.sha != base {
            return Ok(false);
        }
        let tree = git_tree(&session.reader, &repo, &head.commit.tree.sha).await?;
        let old = tree.regular_blob_oid(PATH)?;
        let bytes = encode(&repo.full_name, base, &verified.initial_tree_sha, &frozen)?;
        if !crate::repository_policy::reissue_problem_input(
            head.sha == base,
            git_blob_oid(&bytes) == blob,
            old.is_some(),
            old != Some(blob),
        ) {
            return Ok(false);
        }
        let token = session.problem_input_token(&repo).await?;
        filter.extend(pending.attempt.filter);
        let collection = self.problems.clone_with_type::<Document>();
        let result = collection
            .update_one(
                filter,
                doc! {
                    "$set":{"problemInput.reissued":true},
                    "$unset":{"problemInput.failure":""}
                },
            )
            .await
            .map_err(|_| READ)?;
        if result.matched_count != 1 {
            return Ok(false);
        }
        let selector = doc! {
            "_id":id,"problemInput.base":base,"problemInput.blob":blob,
            "problemInput.correction":true,"problemInput.reissued":true,
            "problemInput.commit":{"$exists":false}
        };
        let sha =
            match session
                .put_problem_input(&repo, &token, &bytes, old, base)
                .await
            {
                Ok(sha) => sha,
                Err(error) => {
                    let failure = mongodb::bson::serialize_to_document(&error).map_err(|_| READ)?;
                    collection.update_one(selector, doc!{
                    "$set":{"problemInput.failure":{"stage":"put_input","error":failure}}
                }).await.map_err(|_| READ)?;
                    return Err(error);
                }
            };
        collection
            .update_one(selector, doc! {"$set":{"problemInput.commit":sha}})
            .await
            .map_err(|_| READ)?;
        Ok(true)
    }

    // Explicit admin recovery is allowed to locate a lost workflow notification.
    // It must not write the input again, including after a lost PUT response.
    // verus-boundary e95f8c10e5011238dc423a41436baff9873b33b88e9caccb467dc3a0f00b650e Looks up the original input push and workflow attempt for an authorized recovery without rewriting the file.
    pub(crate) async fn recover_problem_input(
        &self,
        app: &crate::App,
        id: ObjectId,
        input: &Document,
    ) -> Result<bool, Failure> {
        let pending = self
            .publisher_attempt(doc! {
                "_id": id, "problemInput":input, "provisioning.step":"awaiting_target",
            })
            .await
            .map_err(|_| READ)?
            .ok_or(WORKSPACE)?;
        let verified = &pending.verified;
        let github = self
            .github
            .as_ref()
            .ok_or(FailureCode::GithubAppNotConfigured)?;
        let reader = github
            .evidence_access(
                &verified.installation_id,
                verified.id.parse().map_err(|_| WORKSPACE)?,
            )
            .await?;
        let repo = pending
            .attempt
            .read_repository(&reader, &pending.intent, verified)
            .await?;
        let commit = if let Ok(sha) = input.get_str("commit") {
            commit_sha(&Value::String(sha.to_owned()))?.to_owned()
        } else {
            let base = input.get_str("base").map_err(|_| WORKSPACE)?;
            let head = reader.initial_commit(&repo).await?;
            if head.sha == base {
                return Ok(false);
            }
            let history = repository_json(
                &reader,
                &repo,
                &format!("commits?sha={}&path=problem.json&per_page=1", head.sha),
            )
            .await?;
            let Some(last) = history.as_array().ok_or(READ)?.first() else {
                return Ok(false);
            };
            require(
                matches!(last["parents"].as_array().map(Vec::as_slice),
                Some([parent]) if parent["sha"] == base),
                WORKSPACE,
            )?;
            commit_sha(&last["sha"])?.to_owned()
        };
        let result = repository_json(
            &reader,
            &repo,
            &format!(
                "actions/workflows/layer-lean4human-problem-input.yml/runs?event=push&head_sha={commit}&per_page=2"
            ),
        )
        .await?;
        let runs = result["workflow_runs"].as_array().ok_or(READ)?;
        if runs.is_empty() {
            return Ok(false);
        }
        let [run] = runs.as_slice() else {
            return Err(ADMISSION.into());
        };
        if run["status"] != "completed" {
            return Ok(false);
        }
        require(
            run["conclusion"] == "success" && run["head_sha"] == commit,
            ADMISSION,
        )?;
        let run = PublisherRun {
            id: positive(&run["id"])?,
            attempt: run["run_attempt"].as_i64().ok_or(READ)?,
            workflow: positive(&run["workflow_id"])?,
            head: &commit,
            event: "push",
        };
        self.complete_problem_input(app, id, run).await?;
        Ok(true)
    }

    // verus-boundary c4f0b8bf93c7623e87336acdecfe69d49e1d4bece11f5097aa842438516d0d5a Verifies a GitHub run and conditionally stores its exact manuscript, receipt and MongoDB revision.
    pub(in crate::provisioning) async fn complete_problem_input(
        &self,
        app: &crate::App,
        id: ObjectId,
        run: PublisherRun<'_>,
    ) -> Result<(), Failure> {
        let collection = self.problems.clone_with_type::<Document>();
        let Some(row) = collection
            .find_one(doc! {
                "_id":id, "problemInput":{"$exists":true},
            })
            .await
            .map_err(|_| READ)?
        else {
            return Ok(());
        };
        let input = row.get_document("problemInput").map_err(|_| WORKSPACE)?;
        let base = input.get_str("base").map_err(|_| WORKSPACE)?;
        let blob = input.get_str("blob").map_err(|_| WORKSPACE)?;
        let correction = input.get_bool("correction").map_err(|_| WORKSPACE)?;
        if let Ok(saved) = input.get_str("commit") {
            require(saved == run.head, WORKSPACE)?;
        }
        let mut filter = doc! {
            "_id":id, "problemInput.base":base,"problemInput.blob":blob,
            "problemInput.correction":correction,
            "provisioning.step":"awaiting_target",
        };
        if !correction {
            filter.extend(crate::publishing::source_correction_idle());
            filter.insert("repository.publicationCommitSha", doc! {"$exists":false});
        }
        let pending = self
            .publisher_attempt(filter)
            .await
            .map_err(|_| READ)?
            .ok_or(WORKSPACE)?;
        let verified = &pending.verified;
        let frozen = if correction {
            crate::publishing::correction_input(&row).map_err(|_| WORKSPACE)?
        } else {
            pending.frozen
        };
        let github = self
            .github
            .as_ref()
            .ok_or(FailureCode::GithubAppNotConfigured)?;
        let reader = github
            .evidence_access(
                &verified.installation_id,
                verified.id.parse().map_err(|_| WORKSPACE)?,
            )
            .await?;
        let repo = pending
            .attempt
            .read_repository(&reader, &pending.intent, verified)
            .await?;
        require(supported(&reader, &repo, verified).await?, WORKSPACE)?;
        let manuscript =
            verification::verify_generation(&reader, &repo, verified, &frozen, base, blob, &run)
                .await?;
        let receipt = doc! {
            "base":base, "blob":blob, "commit":run.head, "manuscript":&manuscript,
            "workflowId":run.workflow.to_string(), "runId":run.id.to_string(), "runAttempt":run.attempt,
        };
        if correction {
            return crate::publishing::confirm_generated_correction(
                app, id, row, manuscript, receipt,
            )
            .await
            .map_err(|_| Failure::from(READ));
        }
        let applied = collection.update_one(pending.attempt.filter,doc!{
            "$set":{"repository.publicationCommitSha":manuscript, "problemGeneration":receipt, "stage":"provisioning"},
            "$inc":{"provisioning.revision":1_i64},
            "$unset":{"problemInput":"", "provisioning.error":""}
        }).await.map_err(|_| READ)?;
        require(applied.matched_count == 1, READ)
    }

    // verus-boundary d8c67e49f287a73c7bd78e20c0301b3ab687da9a1662d6d9911df034e117aa3c Claims a MongoDB input before one scoped GitHub PUT and saves its observed commit or rejection.
    pub(in crate::provisioning) async fn write_problem_input(
        &self,
        mut filter: Document,
        session: &Session<'_>,
        repo: &Repository,
        verified: &VerifiedRepository,
        frozen: &Frozen,
    ) -> Result<(), Failure> {
        let collection = self.problems.clone_with_type::<Document>();
        // Do not re-submit a write whose response may have been lost.
        let before = collection
            .find_one(filter.clone())
            .projection(doc! {"problemInput":1})
            .await
            .map_err(|_| READ)?
            .ok_or(WORKSPACE)?;
        if before.contains_key("problemInput") {
            return Ok(());
        }
        let correction = verified.publication_commit_sha.is_some();
        let head = session.reader.initial_commit(repo).await?;
        let previous = if correction {
            let tree = git_tree(&session.reader, repo, &head.commit.tree.sha).await?;
            Some(tree.regular_blob_oid(PATH)?.ok_or(WORKSPACE)?.to_owned())
        } else {
            require(
                head.sha == verified.initial_commit_sha
                    && head.commit.tree.sha == verified.initial_tree_sha,
                WORKSPACE,
            )?;
            None
        };
        let bytes = encode(
            &repo.full_name,
            &head.sha,
            &verified.initial_tree_sha,
            frozen,
        )?;
        let blob = git_blob_oid(&bytes);
        // A failed grant cannot have written the input. Claim only once the PUT is ready.
        let token = session.problem_input_token(repo).await?;
        filter.insert("problemInput", doc! {"$exists":false});
        let input = doc! {"base":&head.sha, "blob":&blob, "correction":correction};
        let claim = collection
            .update_one(filter.clone(), doc! {"$set":{"problemInput":&input}})
            .await
            .map_err(|_| READ)?;
        if claim.matched_count == 0 {
            return Ok(());
        }
        let result = session
            .put_problem_input(repo, &token, &bytes, previous.as_deref(), &head.sha)
            .await;
        // A completion event can add diagnostics while the PUT is in flight.
        filter.remove("problemInput");
        filter.extend(doc! {
            "problemInput.base":&head.sha, "problemInput.blob":&blob,
            "problemInput.correction":correction, "problemInput.commit":{"$exists":false},
            "problemInput.reissued":{"$exists":false},
        });
        match result {
            Ok(sha) => {
                collection
                    .update_one(filter, doc! {"$set":{"problemInput.commit":sha}})
                    .await
                    .map_err(|_| READ)?;
                Ok(())
            }
            Err(error) => {
                if error.http_status().is_some_and(|status| {
                    status.is_client_error() && status != StatusCode::REQUEST_TIMEOUT
                }) {
                    collection
                        .update_one(filter, doc! {"$unset":{"problemInput":""}})
                        .await
                        .map_err(|_| READ)?;
                }
                Err(error)
            }
        }
    }
}

// Serialize the public inputs explicitly. Frozen also carries the private
// account that requested a replacement and cannot be sent to a public repo.
// verus-boundary 7ab7eec2547e575de06209d61bfc4e5635f33b961271307da8ef8886af070f7c Serializes public manuscript and registration fields into the versioned input document.
pub(in crate::provisioning) fn encode(
    repository: &str,
    base: &str,
    template_tree: &str,
    frozen: &Frozen,
) -> Result<Vec<u8>, Failure> {
    let registration = frozen.target_registration.as_ref().map(|entry| {
        let credit = &entry.registration;
        json!({
            "kind": credit.kind,
            "authors": credit.authors,
            "locator": credit.locator,
            "priorCredit": credit.prior_credit,
            "value": credit.value,
            "reading": entry.reading,
        })
    });
    let mut bytes = serde_json::to_vec(&json!({
        "schema": SCHEMA,
        "repository": repository,
        "base": base,
        "templateTree": template_tree,
        "title": frozen.title,
        "statement": frozen.statement,
        "source": frozen.source,
        "assumptions": frozen.assumptions,
        "lean": lean_file(frozen),
        "paperCitation": frozen.paper_citation,
        "registration": registration,
        "manuscript": frozen.manuscript,
    }))
    .map_err(|_| WORKSPACE)?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_contains_public_bytes_and_never_the_replacement_subject() {
        let mut frozen: Frozen = serde_json::from_value(json!({
            "title":"T", "statement":"S", "source":"A", "assumptions":"",
            "leanStatement":"import Mathlib\n-- trailing spaces  \n",
            "targetReplacement":{"subject":"private-user","sourceRevision":"deadbeef","targetDigest":"old"}
        })).unwrap();
        let payload = || encode("org/topic", &"a".repeat(40), &"b".repeat(40), &frozen).unwrap();
        let bytes = payload();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["lean"], frozen.lean_statement);
        assert_eq!(value["repository"], "org/topic");
        assert_eq!(value["base"], "a".repeat(40));
        let contract: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/mathesis/template-contract.json"
        ))
        .unwrap();
        let schema = &contract["problemInput"]["schema"];
        assert_eq!(value["schema"], *schema);
        let declaration = format!("{}\n", json!({"schema": schema}));
        assert_eq!(
            contract["problemInput"]["declarationBlob"],
            git_blob_oid(declaration.as_bytes())
        );
        assert!(value["registration"].is_null());
        assert!(!String::from_utf8_lossy(&bytes).contains("private-user"));
        frozen.target_replacement = None;
        assert_eq!(
            encode("org/topic", &"a".repeat(40), &"b".repeat(40), &frozen).unwrap(),
            bytes
        );
    }
}
