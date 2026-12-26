//! A signed participant requests an official overlay. Only the topic App writes
//! the pinned branch. The existing maintenance job remains the merge authority.
use super::*;
use axum::http::Uri;
use policy::TemplateStatus;

pub(crate) const PATH: &str = "/api/v1/problems/{problemId}/template-upgrade";
const REQUESTS: &str = "topicTemplateUpgrades";
const UNAVAILABLE: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "template_upgrade_unavailable",
);
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "template_upgrade_changed");
const FORBIDDEN: ApiError = ApiError(
    StatusCode::FORBIDDEN,
    "proof_author_or_write_access_required",
);

#[derive(Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TemplateUpgrade {
    problem_id: String,
    #[schema(inline)]
    status: TemplateStatus,
    base_sha: String,
    template_sha: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    head_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pull_request_number: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    merge_commit_sha: Option<String>,
}

#[derive(Deserialize)]
struct Pull {
    #[serde(flatten)]
    current: CanonicalPull,
    merged_at: Option<String>,
}

// verus-boundary 8bf048d145ecf04c73a45c08863442a5c89fcba87b12b71e1da6041f77a17482 Rehydrates the GitHub principal only from the current MongoDB binding and decodes its numeric account ID.
async fn author(app: &App, filter: Document) -> Result<(ObjectId, PullAuthor)> {
    let row = app
        .store
        .durable_collection("githubIdentities")
        .find_one(filter)
        .projection(doc! {"githubId":1,"login":1})
        .await?
        .ok_or(FORBIDDEN)?;
    let id = stored_id(&row, "githubId")?
        .parse()
        .map_err(|_| FORBIDDEN)?;
    Ok((
        row.get_object_id("_id").map_err(|_| FORBIDDEN)?,
        PullAuthor {
            id,
            login: row.get_str("login").ok().map(str::to_owned),
            kind: None,
        },
    ))
}

// verus-boundary 87d2f3a569272aa6e0692d00a9bc1560c84cb5d027e4f35ff4ae772a133afd96 Looks up the exact durable head authorization for the merge path and rechecks any GitHub binding after external I/O.
pub(super) async fn requester(
    app: &App,
    registration: &Registration,
    base: &str,
    revision: &str,
    head: &str,
) -> Verification<Option<PullAuthor>> {
    let row = app
        .store
        .durable_collection(REQUESTS)
        .find_one(
            doc! {"_id":&registration.problem_id, "registration":registration.proof_filter(),
            "baseSha":base, "templateSha":revision, "headSha":head},
        )
        .await
        .map_err(|_| OWNER_UNVERIFIED)?
        .ok_or(INVALID_UPGRADE)?;
    if !row.contains_key("bindingId") {
        return Ok(None);
    }
    let identity = doc! {"_id":row.get_object_id("bindingId").map_err(|_| INVALID_UPGRADE)?,
    "githubId": row.get_str("githubId").map_err(|_| INVALID_UPGRADE)?};
    author(app, identity)
        .await
        .map(|(_, person)| Some(person))
        .map_err(|_| OWNER_UNVERIFIED)
}

struct Topic<'a> {
    app: &'a App,
    registration: Registration,
    slug: String,
    repository: u64,
    access: ProofAccess<'a>,
    main: String,
    revision: String,
}

impl<'a> Topic<'a> {
    // verus-boundary 8078ebf6ceb6a5f64c852fb2dac179b980e02d263f2fa21e5ea6e9b3d0f09289 Reconciles the durable ready problem with the deployment repository and reads both live GitHub main heads.
    async fn load(app: &'a App, identifier: &str) -> Result<Self> {
        let filter =
            ready_problem_filter(identifier).ok_or_else(|| invalid("invalid_problem_id"))?;
        let row = app
            .store
            .problems_with_decisions()
            .find_one(filter)
            .collation(identifier_collation())
            .await?
            .ok_or(MISSING)?;
        let registration = Registration::read(&row)?;
        let repository = registration
            .repository_id
            .parse()
            .map_err(|_| BAD_REGISTRY)?;
        let slug = format!("{}/{identifier}", github::repository_owner());
        if registered_repository_url(&row)?
            .path()
            .trim_start_matches('/')
            != slug
        {
            return Err(BAD_REGISTRY);
        }
        let access = app
            .problem_provisioner
            .proof_access(&registration.installation_id, repository)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let (main, pin) = tokio::try_join!(
            async {
                protected_main(&access, &slug, repository)
                    .await
                    .map_err(merge_check_error)
            },
            async { access.official_template().await.map_err(|_| UNAVAILABLE) }
        )?;
        if !sha(&pin.commit_sha) || main.len() != 40 || pin.commit_sha.len() != 40 {
            return Err(BAD_REGISTRY);
        }
        Ok(Self {
            app,
            registration,
            slug,
            repository,
            access,
            main,
            revision: pin.commit_sha,
        })
    }

    // verus-boundary efa8e150ac76e3e99ab77b1e639a13d9ec099bb2c00ddacd28ccffba4e39c4ce Checks the live first-parent history and current GitHub rights before storing an optional maintainer binding.
    async fn authorize(&self, principal: Document) -> Result<Document> {
        let owner = self
            .registration
            .repository_owner(
                &self.access,
                &self.slug,
                self.app.store.proof_attempts().await?,
                &self.main,
                true,
            )
            .await
            .map_err(merge_check_error)?;
        let mut fields = Document::new();
        if let Some(owner) = owner {
            let (binding, person) = author(self.app, principal).await?;
            let allowed = person
                .can_update(&self.access, &self.slug, &owner)
                .await
                .map_err(merge_check_error)?;
            if !policy::portal_maintenance(true, allowed) {
                return Err(FORBIDDEN);
            }
            fields.insert("bindingId", binding);
            fields.insert("githubId", person.id.to_string());
        }
        Ok(fields)
    }

    // verus-boundary e2ee78e582a82fc2ec58447221ab5c6bb7d0c5ae330f3a45c8798b16f65418fc Reads every PR state for the exact topic ref, rejecting ambiguous responses before checking the canonical PR coordinates.
    async fn pull(&self, branch: &str) -> Result<Option<Pull>> {
        let mut found: Vec<Pull> = json(
            self.access
                .request(Method::GET, &format!("repos/{}/pulls", self.slug))
                .query(&[
                    ("head", format!("{}:{branch}", github::repository_owner())),
                    ("base", "main".into()),
                    ("state", "all".into()),
                ]),
        )
        .await
        .map_err(|_| UNAVAILABLE)?;
        if found.len() > 1 {
            return Err(CONFLICT);
        }
        Ok(found.pop())
    }

    // verus-boundary 74f1033334b13a8049f210b59712008a1b50269f64c9b58a13255121b71ea2a7 Binds the GitHub PR to the recorded App commit and verifies a landed merge against the archived maintenance receipt.
    async fn observe(&self, out: &mut TemplateUpgrade, pull: Pull, branch: &str) -> Result<()> {
        let canonical = pull.current;
        let p = canonical.pull;
        if !policy::template_pull(
            transfer::app_pull(&canonical.user, branch),
            p.base.repo.id == self.repository && p.head.repo.id == self.repository,
            out.head_sha.as_deref() == Some(p.head.sha.as_str()),
            p.base.branch == "main",
            p.head.branch == branch,
            p.number,
        ) {
            return Err(CONFLICT);
        }
        out.pull_request_number = Some(p.number);
        let merged = pull.merged_at.is_some() || canonical.merged == Some(true);
        let mut filter = self.registration.proof_filter();
        filter.extend(doc! {"problemId":&out.problem_id,
        "verifiedReceipt.citation.verdict":POLICY_UPGRADE,
        "verifiedReceipt.citation.officialTemplateRevision":&out.template_sha,
        "verifiedReceipt.citation.receiptEvidence.bookTemplateRevision":&out.template_sha,
        "verifiedReceipt.citation.receiptEvidence.workflowRevision":&out.base_sha,
        "verifiedReceipt.citation.proofSha":&p.head.sha,
        "verifiedReceipt.citation.pullRequestNumber":p.number.to_string()});
        let verified = if merged {
            if p.base.sha != out.base_sha {
                return Err(CONFLICT);
            }
            let commit = canonical
                .merge_commit_sha
                .filter(|s| sha(s))
                .ok_or(CONFLICT)?;
            filter.extend(doc! {"mergeStatus":"success","mergeCommitSha":&commit});
            let confirmed = self
                .app
                .store
                .proof_attempts()
                .await?
                .find_one(filter.clone())
                .projection(doc! {"_id":1})
                .await?
                .is_some();
            if confirmed {
                out.merge_commit_sha = Some(commit);
            }
            confirmed
        } else {
            false
        };
        out.status = policy::template_status(
            merged,
            verified,
            canonical.state.as_deref() == Some("closed"),
            self.main == out.base_sha
                && self.revision == out.template_sha
                && p.base.sha == out.base_sha,
            false,
        );
        if out.status == TemplateStatus::Pending {
            filter.remove("mergeCommitSha");
            filter.insert("mergeStatus", doc! {"$exists":true,"$ne":"success"});
            if self
                .app
                .store
                .proof_attempts()
                .await?
                .find_one(filter)
                .projection(doc! {"_id":1})
                .await?
                .is_some()
            {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    "template_upgrade_merge_failed",
                ));
            }
        }
        Ok(())
    }

    // verus-boundary d14e8fdf83f667f9a17bb6351de470c1f674acf40a8a6efdcb3d4c52e6284752 Creates a deterministic topic ref without force, reconciles uncertain writes by exact SHA, and sends one maintenance PR through the installation.
    async fn publish(&self, out: &mut TemplateUpgrade, branch: &str) -> Result<()> {
        let head = out.head_sha.as_deref().ok_or(CONFLICT)?;
        let prefix = format!("repos/{}", self.slug);
        let writer = self
            .access
            .template_writer(&self.registration.installation_id)
            .await
            .map_err(|_| UNAVAILABLE)?;
        let reference = format!("refs/heads/{branch}");
        let create = writer
            .request(Method::POST, &format!("{prefix}/git/refs"))
            .json(&json!({"ref":reference,"sha":head}));
        let actual: Value =
            match provider_response(create, StatusCode::CREATED, "template_branch_unconfirmed")
                .await
            {
                Ok(response) => json_body(response).await.map_err(|_| UNAVAILABLE)?,
                Err(_) => json(
                    self.access
                        .request(Method::GET, &format!("{prefix}/git/ref/heads/{branch}")),
                )
                .await
                .map_err(|_| UNAVAILABLE)?,
            };
        if actual["ref"] != reference
            || actual["object"]["type"] != "commit"
            || actual["object"]["sha"] != head
        {
            return Err(CONFLICT);
        }
        let create=writer.request(Method::POST,&format!("{prefix}/pulls")).json(&json!({
            "base":"main","head":branch,"title":"chore(template): adopt the official topic template",
            "body":format!("The portal prepared the official template `{}` on `{}`. This maintenance PR preserves the admitted target and existing contributions.", self.revision,self.main)
        }));
        let result =
            match provider_response(create, StatusCode::CREATED, "template_pull_unconfirmed").await
            {
                Ok(response) => json_body(response).await.map_err(|_| UNAVAILABLE)?,
                Err(_) => self.pull(branch).await?.ok_or(UNAVAILABLE)?,
            };
        self.observe(out, result, branch).await
    }
}

impl Topic<'_> {
    // verus-boundary a0c6a495610d16b57bd7a27f32b9064237cb6ea0f4f63146eeb37f8ef6eec2db Reconciles the two live heads with the unique topic document. MongoDB grants the generation to one replica using the original ticket and server time.
    async fn request(&self, post: bool, principal: Document) -> Result<TemplateUpgrade> {
        let requests = self.app.store.durable_collection(REQUESTS);
        let id = &self.registration.problem_id;
        let saved = requests
            .find_one(doc! {"_id":id})
            .projection(doc! {
                "registration":1, "ticket":1, "baseSha":1, "templateSha":1, "headSha":1,
                "current":1, "active":{"$gt":["$until","$$NOW"]}
            })
            .await?;
        if !post && saved.is_none() {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "template_upgrade_not_requested",
            ));
        }
        let mut previous = None;
        let mut resume = None;
        if let Some(row) = saved.as_ref() {
            if row.get_document("registration").ok() != Some(&self.registration.proof_filter()) {
                return Err(CONFLICT);
            }
            let ticket = row.get_object_id("ticket").map_err(|_| CONFLICT)?;
            previous = Some(ticket);
            let base = row.get_str("baseSha").map_err(|_| CONFLICT)?;
            let revision = row.get_str("templateSha").map_err(|_| CONFLICT)?;
            let same = base == self.main && revision == self.revision;
            let current = row.get_bool("current").unwrap_or(false);
            let mut out = TemplateUpgrade {
                problem_id: id.clone(),
                base_sha: base.into(),
                template_sha: revision.into(),
                status: policy::template_status(false, false, false, same, current),
                head_sha: row.get_str("headSha").ok().map(str::to_owned),
                pull_request_number: None,
                merge_commit_sha: None,
            };
            if out.head_sha.is_some() && (same || !post || self.main != base) {
                let branch = transfer::portal_branch(revision, base);
                if let Some(pull) = self.pull(&branch).await? {
                    self.observe(&mut out, pull, &branch).await?;
                }
            }
            let has_pull = out.pull_request_number.is_some();
            let awaiting = out.status == TemplateStatus::Pending && has_pull;
            let landed =
                out.merge_commit_sha.as_ref() == Some(&self.main) && revision == self.revision;
            if !policy::prepare_template(post, same, current, has_pull, awaiting, landed) {
                if !has_pull
                    && out.status == TemplateStatus::Pending
                    && !row.get_bool("active").unwrap_or(false)
                {
                    return Err(ApiError(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "template_upgrade_interrupted",
                    ));
                }
                return Ok(out);
            }
            if same {
                resume = out.head_sha;
            }
        }
        let mut fields = self.authorize(principal).await?;
        let ticket = ObjectId::new();
        fields.extend(
            doc! {"_id":id,"registration":self.registration.proof_filter(),
            "repositoryId":self.repository.to_string(),"baseSha":&self.main,
            "templateSha":&self.revision,"ticket":ticket},
        );
        if let Some(head) = &resume {
            fields.insert("headSha", head);
        }
        let mut filter = doc! {"_id":id};
        if let Some(old) = previous {
            filter.extend(doc! {"ticket":old,"$or":[
                {"until":{"$exists":false}},{"$expr":{"$lte":["$until","$$NOW"]}}
            ]});
            filter.insert(
                "headSha",
                saved.as_ref().and_then(|s| s.get_str("headSha").ok()),
            );
            filter.insert(
                "current",
                saved.as_ref().and_then(|s| s.get_bool("current").ok()),
            );
        } else {
            filter.insert("ticket", doc! {"$exists":false});
        }
        let write = requests
            .update_one(
                filter,
                vec![doc! {"$replaceWith":{"$mergeObjects":[
                    {"$literal":fields},{"until":{"$add":["$$NOW",120_000]}}
                ]}}],
            )
            .upsert(previous.is_none())
            .await;
        let claimed = match write {
            Ok(r) => r.matched_count == 1 || r.upserted_id.is_some(),
            Err(e) if crate::store::duplicate_key(&e) => false,
            Err(e) => return Err(e.into()),
        };
        let mut out = TemplateUpgrade {
            problem_id: id.clone(),
            status: TemplateStatus::Pending,
            base_sha: self.main.clone(),
            template_sha: self.revision.clone(),
            head_sha: resume,
            pull_request_number: None,
            merge_commit_sha: None,
        };
        if !claimed {
            let active = requests
                .find_one(
                    doc! {"_id":id,"baseSha":&self.main,"templateSha":&self.revision,
                    "registration":self.registration.proof_filter()},
                )
                .await?
                .ok_or(CONFLICT)?;
            out.head_sha = active.get_str("headSha").ok().map(str::to_owned);
            if active.get_bool("current").unwrap_or(false) {
                out.status = TemplateStatus::Current;
            }
            return Ok(out);
        }
        let claim = doc! {"_id":id,"ticket":ticket};
        let result = self.execute(&requests, &claim, &mut out).await;
        requests
            .update_one(claim, doc! {"$unset":{"until":""}})
            .await?;
        result?;
        Ok(out)
    }

    // verus-boundary a625bf81f1999716d486acedd2a9b3682a50dcc670e034f4180add802a552f01 Saves the verified Git SHA before exposing a branch, then rechecks GitHub's live base and the ready registration before publication.
    async fn execute(
        &self,
        requests: &Collection<Document>,
        claim: &Document,
        out: &mut TemplateUpgrade,
    ) -> Result<()> {
        if out.head_sha.is_none() {
            out.head_sha = book_template::prepare(
                &self.access,
                &self.registration.installation_id,
                (
                    &self.registration.target_id,
                    &self.registration.target_digest,
                ),
                &self.slug,
                &self.main,
                &self.revision,
            )
            .await
            .map_err(|reason| {
                if policy::template_unavailable(reason) {
                    ApiError(StatusCode::SERVICE_UNAVAILABLE, reason)
                } else {
                    merge_check_error(reason)
                }
            })?;
        }
        let value = match &out.head_sha {
            Some(head) => doc! {"headSha":head},
            None => doc! {"current":true},
        };
        let row = requests
            .update_one(claim.clone(), doc! {"$set":value})
            .await?;
        if row.matched_count != 1 {
            return Err(CONFLICT);
        }
        if out.head_sha.is_none() {
            out.status = TemplateStatus::Current;
            return Ok(());
        }
        let problem = ready_repository(self.app, self.repository)
            .await?
            .ok_or(CONFLICT)?;
        let actual = Registration::read(&problem)?;
        if actual.problem_id != out.problem_id
            || actual.proof_filter() != self.registration.proof_filter()
            || problem.contains_key("proofMerge")
            || protected_main(&self.access, &self.slug, self.repository)
                .await
                .map_err(merge_check_error)?
                != self.main
        {
            return Err(CONFLICT);
        }
        let branch = transfer::portal_branch(&self.revision, &self.main);
        if let Some(pull) = self.pull(&branch).await? {
            self.observe(out, pull, &branch).await
        } else {
            self.publish(out, &branch).await
        }
    }
}

// verus-boundary 7f3da24c0b8eecda9ffd5c71d72c1013cc2ebef922ae505814232abcab647a45 Authenticates the signed participant and converts a single canonical Axum request and its reconciliation result to HTTP.
pub(crate) async fn handle(
    State(app): State<App>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Path(identifier): Path<String>,
    body: Bytes,
) -> Result<(StatusCode, Json<TemplateUpgrade>)> {
    let (issuer, subject) = auth::proof_participant(&app, &headers).await?;
    if !body.is_empty() || uri.query().is_some() {
        return Err(invalid("invalid_template_upgrade"));
    }
    let topic = Topic::load(&app, &identifier).await?;
    let post = method == Method::POST;
    let out = Box::pin(topic.request(post, doc! {"issuer":issuer,"subject":subject})).await?;
    let status = if post && out.status == TemplateStatus::Pending {
        StatusCode::ACCEPTED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(out)))
}

#[cfg(test)]
#[path = "../../tests/template_upgrade.rs"]
mod tests;
