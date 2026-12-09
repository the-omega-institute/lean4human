use super::*;
use axum::http::Method;

impl Registration {
    pub(super) async fn solution_record(
        &self,
        records: &Collection<Document>,
        first: &receipt::FirstSolution,
    ) -> Result<Option<Document>> {
        let mut filter = registered_proofs(self.proof_filter(), &self.problem_id);
        filter.extend(doc! {
            "proofSha": &first.head, "pullRequestNumber": first.number.to_string(),
            "$expr": {"$eq": ["$author.githubId", &first.owner]},
        });
        Ok(records
            .find_one(verified_proofs(filter))
            .projection(doc! {"_id": 1})
            .await?)
    }

    pub(super) async fn save_first_solution(
        &self,
        app: &App,
        problem: &Document,
        first: &receipt::FirstSolution,
    ) -> Result<()> {
        self.store_first_solution(app, problem, first, None).await
    }

    // A review may replace only the exact prior pointer it read for this frozen target.
    // Ordinary writes only fill a missing pointer or confirm the same solution.
    async fn store_first_solution(
        &self,
        app: &App,
        problem: &Document,
        first: &receipt::FirstSolution,
        reviewed: Option<&Document>,
    ) -> Result<()> {
        let records = app.store.db.collection(store::PROOF_RECORDS);
        let record = self
            .solution_record(&records, first)
            .await?
            .ok_or(CHANGED)?;
        let accepted = doc! {"proofId": record.get_object_id("_id").map_err(|_| CHANGED)?,
        "mergeSha": &first.merge};
        let mut target = problems::ready();
        target.extend(doc! {
            "_id": problem.get_object_id("_id").map_err(|_| CHANGED)?,
            "problemId": &self.problem_id,
            "repository.id": &self.repository_id, "repository.installationId": &self.installation_id,
            "target.id": &self.target_id, "target.digest": &self.target_digest,
            "target.baselineSha": &self.baseline_sha,
            "$or": [{"acceptedSolution": {"$exists": false}}, {"acceptedSolution": &accepted}],
        });
        if let Some(previous) = reviewed {
            target.remove("$or");
            target.insert("acceptedSolution", previous.clone());
        }
        let saved = app
            .store
            .problems()
            .await?
            .update_one(target, doc! {"$set": {"acceptedSolution": accepted}})
            .await?;
        if saved.matched_count == 0 {
            return Err(CHANGED);
        }
        if saved.modified_count != 0 {
            honors_projection::changed(app, &self.problem_id).await;
        }
        Ok(())
    }
}

// Historic topics can have an archived receipt long before this field exists. Resolve only
// published targets with verified evidence and a missing first solution; GET never calls GitHub.
pub(crate) async fn recover_accepted_solutions(app: &App) -> Result<()> {
    if !app.problem_provisioner.configured() {
        return Ok(());
    }
    let mut pending = problems::ready();
    pending.insert("acceptedSolution", doc! {"$exists": false});
    let mut candidates = app
        .store
        .db
        .collection::<Document>("proofProblems")
        .aggregate([
            doc! {"$match": pending},
            receipt_lookup("proof", doc! {}, doc! {"$literal": true}, doc! {"_id": 1}),
            doc! {"$match": {"proof.0": {"$exists": true}}},
            doc! {"$project": {"problemId": 1, "target": 1, "repository": 1}},
        ])
        .collation(problems::catalog_collation())
        .await?;
    while let Some(problem) = candidates.try_next().await? {
        let result = tokio::time::timeout(RECEIPT_TIMEOUT, recover_problem(app, &problem)).await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::error!(event = "first_solution_recovery_failed", code = error.1)
            }
            Err(_) => tracing::warn!(event = "first_solution_recovery_timeout"),
        }
    }
    Ok(())
}

async fn recover_problem(app: &App, problem: &Document) -> Result<()> {
    let registration = Registration::read(problem)?;
    if let Some(first) = canonical_first_solution(app, problem, &registration).await? {
        registration
            .save_first_solution(app, problem, &first)
            .await?;
    }
    Ok(())
}

async fn canonical_first_solution(
    app: &App,
    problem: &Document,
    registration: &Registration,
) -> Result<Option<receipt::FirstSolution>> {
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
    let records = app.store.db.collection(store::PROOF_RECORDS);
    registration
        .first_solution(&access, slug, inbox, &base, true, Some(&records))
        .await
        .map_err(merge_check_error)
}

// The reviewer can request a fresh comparison but cannot choose an author, receipt or merge.
pub(super) async fn reconcile(
    State(app): State<App>,
    headers: HeaderMap,
    Path(identifier): Path<String>,
    body: Bytes,
) -> Result<Json<Value>> {
    auth::publisher(&app, &headers, Method::POST, &permissions::REVIEW_PROOFS).await?;
    if !body.is_empty() {
        return Err(invalid("unexpected_reconciliation_body"));
    }
    let filter = ready_problem_filter(&identifier).ok_or_else(|| invalid("invalid_problem_id"))?;
    let problem = app
        .store
        .problems()
        .await?
        .find_one(filter)
        .collation(identifier_collation())
        .await?
        .ok_or(MISSING)?;
    reconcile_observed(&app, &problem).await.map(Json)
}

pub(super) async fn reconcile_observed(app: &App, problem: &Document) -> Result<Value> {
    let registration = Registration::read(problem)?;
    let first = tokio::time::timeout(
        RECEIPT_TIMEOUT,
        canonical_first_solution(app, problem, &registration),
    )
    .await;
    let first = match first {
        Ok(Ok(Some(first))) => first,
        Ok(Ok(None)) => {
            honors_projection::request_rebuild(app);
            return Err(CHANGED);
        }
        Ok(Err(error)) => return Err(error),
        Err(_) => {
            return Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                VERIFICATION_TIMED_OUT,
            ))
        }
    };
    let previous = problem
        .get("acceptedSolution")
        .map(|value| value.as_document().ok_or(CHANGED))
        .transpose()?;
    registration
        .store_first_solution(app, problem, &first, previous)
        .await?;
    honors_projection::request_rebuild(app);
    Ok(json!({
        "problemId": registration.problem_id, "pullRequestNumber": first.number.to_string(),
        "githubId": first.owner, "mergeSha": first.merge
    }))
}

impl receipt::Attempt<'_> {
    pub(super) async fn record_landing(
        &self,
        app: &App,
        problem: &Document,
        access: &provisioning::ProofAccess<'_>,
        evidence: &receipt::MergeEvidence,
        citation: &Document,
        merge: String,
    ) -> Result<LandedProof> {
        if !problem.contains_key("acceptedSolution")
            && ProofVerdict::parse(citation.get_str("verdict").map_err(|_| CHANGED)?).is_some()
        {
            let record = async {
                let previous = if evidence.base == self.registration.baseline_sha {
                    None
                } else {
                    let inbox = app.store.proof_attempts().await?;
                    let records = app.store.db.collection(store::PROOF_RECORDS);
                    self.registration
                        .first_solution(
                            access,
                            self.slug,
                            inbox,
                            &evidence.base,
                            true,
                            Some(&records),
                        )
                        .await
                        .map_err(merge_check_error)?
                };
                let first = match previous {
                    Some(first) => first,
                    None => receipt::FirstSolution {
                        owner: stored_id(
                            citation.get_document("author").map_err(|_| CHANGED)?,
                            "githubId",
                        )?,
                        number: evidence.number,
                        head: evidence.head.clone(),
                        merge: merge.clone(),
                    },
                };
                self.registration
                    .save_first_solution(app, problem, &first)
                    .await
            };
            // The merge has already landed. A transient projection failure is recoverable
            // from protected history without replaying the merge or misreporting its outcome.
            if let Err(error) = record.await {
                tracing::error!(event = "first_solution_save_failed", code = error.1);
            }
        }
        Ok(LandedProof {
            merge_commit_sha: merge,
        })
    }
}
