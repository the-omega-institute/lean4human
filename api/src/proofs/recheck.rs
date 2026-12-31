//! A participant may submit the original proof attempt for normal inbox processing.
//! Reading a request never contacts GitHub, grants review access or changes the lease.
use super::*;
use crate::github::Binding;
use axum::http::{Method, Uri};
use recheck_policy as decision;

pub(crate) const PATH: &str = "/api/v1/problems/{problemId}/proof-attempts/{run}/{attempt}/recheck";
const COOLDOWN_MS: i64 = 60_000;
const COOLDOWN: ApiError = ApiError(StatusCode::TOO_MANY_REQUESTS, "proof_recheck_cooldown");
const UNAVAILABLE: ApiError =
    ApiError(StatusCode::SERVICE_UNAVAILABLE, "proof_recheck_unavailable");
const CHANGED_BINDING: ApiError = ApiError(StatusCode::CONFLICT, "github_binding_changed");
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "proof_attempt_mismatch");
const INVALID: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_proof_recheck");

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProofRecheck {
    problem_id: String,
    #[schema(pattern = "^[1-9][0-9]{0,19}$")]
    run_id: String,
    #[schema(minimum = 1)]
    run_attempt: i64,
    #[schema(inline)]
    status: decision::Status,
}

struct Participant {
    principal: Document,
    binding: Binding,
    github_id: u64,
}

impl Participant {
    // verus-boundary ea8499fe58760d0ec13c0d20f8989e434bcd9f1aaac05f0bc5eadd1f14b0cb8d Resolves a signed NyxID person to the MongoDB GitHub binding and decodes the numeric ID with decimal.
    async fn identify(app: &App, headers: &HeaderMap) -> Result<Self> {
        let (issuer, subject) = auth::proof_participant(app, headers, DENIED).await?;
        let principal = doc! {"issuer": issuer, "subject": subject};
        let binding = app
            .store
            .durable_collection("githubIdentities")
            .clone_with_type::<Binding>()
            .find_one(principal.clone())
            .projection(doc! {"_id": 1, "githubId": 1})
            .await?
            .ok_or(ApiError(StatusCode::FORBIDDEN, "github_binding_required"))?;
        let github_id = binding
            .github_id
            .parse()
            .ok()
            .filter(|_| decimal(&binding.github_id))
            .ok_or(DENIED)?;
        Ok(Self {
            principal,
            binding,
            github_id,
        })
    }

    // verus-boundary cadcc76b5d9f48832d765ffbc94cab0e734e0e19295f38fe2284a937a0d1f665 Encodes the issuer, subject, GitHub ID and binding object ID in a MongoDB equality predicate.
    fn current(&self) -> Document {
        let mut filter = self.principal.clone();
        filter.extend(doc! {"_id": self.binding.id, "githubId": &self.binding.github_id});
        filter
    }

    // verus-boundary 23c844509ef46a75e689c322eb45ba284c3290085921222117449ad3631b0396 Reads the binding by exact identity from MongoDB after other I/O.
    async fn confirm(&self, app: &App) -> Result<()> {
        app.store
            .durable_collection("githubIdentities")
            .find_one(self.current())
            .projection(doc! {"_id": 1})
            .await?
            .ok_or(CHANGED_BINDING)?;
        Ok(())
    }

    // The binding is shared by every replica. Use MongoDB time for both comparison
    // and update. Failed lookups also consume this slot, including unknown runs.
    // verus-boundary 8f525d263ee1cfa0c855627cc856bd1b3b8fb68ad0ab4a71f62fe4d47941d7a7 Acquires the binding cooldown with a conditional MongoDB server-time update and checks the returned match count.
    async fn reserve(&self, app: &App) -> Result<()> {
        let mut filter = self.current();
        filter.insert(
            "$or",
            vec![
                doc! {"proofRecheckAfter": {"$exists": false}},
                doc! {"$expr": {"$lte": ["$proofRecheckAfter", "$$NOW"]}},
            ],
        );
        let update = vec![doc! {"$set": {"proofRecheckAfter": {"$add": ["$$NOW", COOLDOWN_MS]}}}];
        let result = app
            .store
            .durable_collection("githubIdentities")
            .update_one(filter, update)
            .await?;
        if result.matched_count == 0 {
            self.confirm(app).await?;
            return Err(COOLDOWN);
        }
        Ok(())
    }

    // verus-boundary 626944f126187173f06046cfc35f49a0605f33fcaa2b6de4b91f7a4e8a5b85d2 Acquires installation read access and maps the GitHub verification result and retryable errors to HTTP responses.
    async fn workflow(&self, app: &App, attempt: &receipt::Attempt<'_>) -> Result<u64> {
        let access = app
            .problem_provisioner
            .proof_access(&attempt.registration.installation_id, attempt.repository)
            .await
            .map_err(|_| UNAVAILABLE)?;
        attempt
            .recheck_workflow(&access, self.github_id)
            .await
            .map_err(|reason| match reason {
                "proof_recheck_not_author" => ApiError(StatusCode::FORBIDDEN, reason),
                _ if receipt::retryable(reason) => UNAVAILABLE,
                _ => CONFLICT,
            })
    }
}

// verus-boundary 9bd0f430658c05e54478a14e2687531f0b77ea248e9e0acc8a26b41ff5637e03 Builds the MongoDB predicate for the frozen registration, exact primary key and live or archived evidence.
fn live_attempt(attempt: &receipt::Attempt<'_>) -> Document {
    let mut filter = attempt.inbox_binding();
    filter.extend(doc! {
        "_id": attempt.key(),
        "$or": [
            {"$expr": {"$gt": ["$expiresAt", "$$NOW"]}},
            {"verifiedReceipt": {"$exists": true}},
        ]
    });
    filter
}

// verus-boundary 006b85aff3523b943544a9b801ed7cd608f3a0089ec54301fa9576f961e5c64d Projects inbox markers, outcome and scheduling fields without loading the receipt archive.
fn projection() -> Document {
    doc! {"receiptDueAt": 1, "receiptStatus": 1, "receiptPublished": 1,
    "receiptClaims": 1, "verifiedReceipt.citation.runId": 1,
    "recheckGithubId": 1, "recheckBindingId": 1}
}

// verus-boundary 8a2ba39b47fa4bb74a4688fe21efe58ccc09b58c4c96ffef97f0de22a6983fef Checks the GitHub attempt and MongoDB registration, applies enqueue and wakes the worker only after record_request succeeds.
async fn submit(
    app: &App,
    participant: &Participant,
    attempt: &receipt::Attempt<'_>,
    inbox: &Collection<Document>,
) -> Result<Document> {
    participant.reserve(app).await?;
    let workflow =
        tokio::time::timeout(Duration::from_secs(20), participant.workflow(app, attempt))
            .await
            .map_err(|_| UNAVAILABLE)??;
    participant.confirm(app).await?;
    // A target can be withdrawn during the upstream reads. Bind the write to
    // the same ready repository and frozen registration as the normal worker.
    let problem = ready_repository(app, attempt.repository)
        .await?
        .ok_or(CONFLICT)?;
    let current = Registration::read(&problem)?;
    if current.problem_id != attempt.registration.problem_id
        || current.proof_filter() != attempt.registration.proof_filter()
        || registered_repository_url(&problem)?
            .path()
            .trim_start_matches('/')
            != attempt.slug
    {
        return Err(CONFLICT);
    }

    // Webhook redelivery has a different retry policy. Store the snapshot first,
    // then atomically record the participant request with any new due time.
    store_attempt(app, attempt, workflow, false).await?;
    let mut filter = live_attempt(attempt);
    filter.insert("workflowId", workflow.to_string());
    filter.insert(
        "$and",
        vec![doc! {"$or": [
            {"recheckGithubId": {"$exists": false}},
            {"recheckGithubId": &participant.binding.github_id},
        ]}],
    );
    let saved = inbox
        .find_one(filter.clone())
        .projection(projection())
        .await?
        .ok_or(CONFLICT)?;
    let claims = match saved.get("receiptClaims") {
        None => 0,
        Some(Bson::Int32(count)) => *count,
        _ => return Err(CONFLICT),
    };
    let enqueue = decision::enqueue(
        saved.contains_key("receiptDueAt"),
        saved.contains_key("verifiedReceipt")
            || saved.get_bool("receiptPublished").ok() == Some(true),
        saved.contains_key("recheckGithubId"),
        claims,
        RECEIPT_MAX_CLAIMS,
        saved.get_str("receiptStatus").ok() == Some("unverified"),
        !saved.contains_key("receiptStatus"),
    );
    // Authorize at dispatch after the asynchronous provider and inbox reads.
    // A later unlink revokes subsequent reads, without undoing an accepted job.
    participant.confirm(app).await?;
    let row = record_request(inbox, filter, &saved, &participant.binding, enqueue).await?;
    if enqueue {
        app.proof_wakeup.notify_one();
    }
    Ok(row)
}

// verus-boundary 13f3e14306a051d0dd00dadf8fef8e3304a1ebcaf07dfffff8c792ba4c3ccd74 Encodes the observed binding or its absence and the scheduling inputs in a conditional MongoDB update using the enqueue decision.
async fn record_request(
    inbox: &Collection<Document>,
    mut filter: Document,
    saved: &Document,
    binding: &Binding,
    enqueue: bool,
) -> Result<Document> {
    // Relinking the same GitHub account creates a new binding. Even a write
    // attaching to an existing lease must not replace a newer replica's request.
    let observed = |key: &str| {
        saved
            .get(key)
            .cloned()
            .unwrap_or_else(|| Bson::Document(doc! {"$exists": false}))
    };
    filter.insert("recheckBindingId", observed("recheckBindingId"));
    let mut fields = doc! {"recheckGithubId": &binding.github_id, "recheckBindingId": binding.id};
    if enqueue {
        // Compare every scheduling input again at the write, including the
        // exact claim count. A concurrently acquired lease wins.
        for key in [
            "receiptDueAt",
            "receiptClaims",
            "receiptStatus",
            "verifiedReceipt",
            "receiptPublished",
            "recheckGithubId",
        ] {
            filter.insert(key, observed(key));
        }
        fields.insert("receiptDueAt", DateTime::now());
    }
    inbox
        .find_one_and_update(filter, doc! {"$set": fields})
        .projection(projection())
        .return_document(ReturnDocument::After)
        .await?
        .ok_or(CONFLICT)
}

// verus-boundary 19002a9722dd8a0144b2bf23e58e7f7488a1d1743aee2e14d52d4a9ba4e22db9 Maps Axum input through command and request, reads the bound MongoDB receipt and encodes status and accepted in HTTP.
pub(super) async fn handle(
    State(app): State<App>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Path((identifier, run, attempt)): Path<(String, String, String)>,
    body: Bytes,
) -> Result<(StatusCode, Json<ProofRecheck>)> {
    let participant = Participant::identify(&app, &headers).await?;
    if !decision::command(
        body.is_empty(),
        uri.query().is_none(),
        decimal(&run),
        decimal(&attempt),
    ) {
        return Err(INVALID);
    }
    let number = attempt.parse::<i64>().map_err(|_| INVALID)?;
    let run_id = run.parse::<u64>().map_err(|_| INVALID)?;
    let problem = ready_attempt_problem(&app, &identifier, run_id, number).await?;
    let registration = Registration::read(&problem)?;
    let url = registered_repository_url(&problem)?;
    let attempt = receipt::Attempt {
        registration: &registration,
        slug: url.path().trim_start_matches('/'),
        repository: registration
            .repository_id
            .parse()
            .map_err(|_| BAD_REGISTRY)?,
        run: run_id,
        attempt: number,
    };
    let inbox = app.store.proof_attempts().await?;
    let mut filter = live_attempt(&attempt);
    filter.extend(doc! {"recheckGithubId": &participant.binding.github_id,
    "recheckBindingId": participant.binding.id});
    let saved = inbox.find_one(filter).projection(projection()).await?;
    let post = method == Method::POST;
    let row = match decision::request(post, saved.is_some()) {
        decision::Request::Missing => return Err(MISSING),
        decision::Request::Read => {
            participant.confirm(&app).await?;
            saved.ok_or(MISSING)?
        }
        decision::Request::Verify => Box::pin(submit(&app, &participant, &attempt, inbox)).await?,
    };
    let verdict = row.get_str("receiptStatus").ok();
    let status = decision::status(
        row.get_bool("receiptPublished").ok() == Some(true),
        verdict == Some("proved"),
        verdict == Some("disproved"),
        row.get_datetime("receiptDueAt").is_ok(),
    );
    let code = if decision::accepted(post, &status) {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    Ok((
        code,
        Json(ProofRecheck {
            problem_id: registration.problem_id,
            run_id: run,
            run_attempt: number,
            status,
        }),
    ))
}

#[cfg(test)]
#[path = "../../tests/proof_recheck.rs"]
mod tests;
