//! Submit the reviewed native paper artifacts from the publisher installation.
use super::*;
use crate::publishing::SourceReview;
use reqwest::Method;

struct ReviewPaths {
    id: String,
    proposal: String,
    audit: String,
    target: String,
}

impl ReviewPaths {
    fn new(id: &str) -> Result<Self, Failure> {
        require(component(id), ADMISSION)?;
        Ok(Self {
            id: id.to_owned(),
            proposal: format!("lean/preparation/{id}/proposal.json"),
            audit: format!("lean/preparation/{id}/audit.json"),
            target: format!("lean/targets/{id}/Target.lean"),
        })
    }
}

// The first proof arrives after admission. Its two supported paths must be
// registered in the base tree before the contributor creates any Lean files.
fn review_filemap(original: &[u8], paths: &ReviewPaths) -> Result<Option<String>, Failure> {
    let file_rows = register_paths(original, &[&paths.proposal, &paths.audit])?;
    let text = match file_rows.as_deref() {
        Some(updated) => updated,
        None => std::str::from_utf8(original).map_err(|_| WORKSPACE)?,
    };
    let fields: std::collections::BTreeMap<String, &RawValue> =
        serde_json::from_str(text).map_err(|_| WORKSPACE)?;
    let array = fields.get("reserved_files").map(|raw| raw.get());
    let existing: Vec<Value> =
        serde_json::from_str(array.unwrap_or("[]")).map_err(|_| WORKSPACE)?;
    let mut missing = Vec::new();
    let id = &paths.id;
    for selector in [
        json!({"path": format!("lean/proofs/{id}/Solution.lean")}),
        json!({"directory": format!("lean/proofs/{id}/Modules"), "suffix": ".lean"}),
    ] {
        let row = json!({
            "selector": selector, "owner": "verification", "surface": "product", "cost": "unmeasured",
            "verification": {"role": "data", "roots": []},
            "edges": [{"kind": "runtime-input", "to": format!("file:{PROOF_WORKFLOW}")}],
        });
        let mut matches = existing
            .iter()
            .filter(|entry| entry["selector"] == selector);
        match matches.next() {
            None => missing.push(row.to_string()),
            Some(entry) => require(*entry == row && matches.next().is_none(), WORKSPACE)?,
        }
    }
    if missing.is_empty() {
        return Ok(file_rows);
    }
    let mut updated = text.to_owned();
    let additions = missing.join(",\n    ");
    // Insert into the original JSON so other template-owned entries keep their bytes.
    if let Some(array) = array {
        let end = array.as_ptr() as usize - text.as_ptr() as usize + array.len() - 1;
        let comma = if existing.is_empty() { "" } else { "," };
        updated.insert_str(end, &format!("{comma}\n    {additions}\n  "));
    } else {
        let start = text.find('{').ok_or(WORKSPACE)? + 1;
        updated.insert_str(
            start,
            &format!("\n  \"reserved_files\": [\n    {additions}\n  ],"),
        );
    }
    Ok(Some(updated))
}

fn bytes(value: &Value) -> Result<Vec<u8>, Failure> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|_| ADMISSION)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(in crate::provisioning) fn source_review_branch(
    review: &SourceReview,
) -> Result<String, Failure> {
    Ok(format!(
        "feat/source-review-{}",
        sha256(&bytes(&review.audit)?)
    ))
}

pub(super) async fn verify_site_pull(
    reader: &ReadSession<'_>,
    repo: &Repository,
    pull: &Value,
    review: &SourceReview,
) -> Result<(), Failure> {
    let source = public_json(reader, repo, &format!("commits/{}", review.source_revision)).await?;
    let actor = positive(&source["author"]["id"])?;
    require(
        source["sha"] == review.source_revision
            && source["author"]["type"] == "Bot"
            && source["commit"]["verification"]["verified"] == true
            && pull["head"]["repo"]["id"] == repo.id
            && pull["head"]["ref"] == source_review_branch(review)?
            && pull["base"]["repo"]["id"] == repo.id
            && pull["base"]["ref"] == repo.default_branch
            && pull["user"]["type"] == "Bot"
            && pull["user"]["id"] == actor
            && (pull["merged"] != true
                || (pull["merged_by"]["type"] == "Bot" && pull["merged_by"]["id"] == actor)),
        ADMISSION,
    )
}

async fn optional(request: RequestBuilder) -> Result<Option<Value>, Failure> {
    let response = request.send().await.map_err(|_| READ)?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    decode(response, StatusCode::OK, READ).await.map(Some)
}

async fn create(request: RequestBuilder) -> Result<Value, Failure> {
    let response = request
        .send()
        .await
        .map_err(|_| FailureCode::TargetInitializationUnconfirmed)?;
    decode(
        response,
        StatusCode::CREATED,
        FailureCode::TargetInitializationUnconfirmed,
    )
    .await
}

async fn maintenance_checked(
    reader: &ReadSession<'_>,
    repo: &Repository,
    head: &str,
    branch: &str,
) -> Result<bool, Failure> {
    let runs = provider_json(
        reader
            .public_repository_read(repo, "actions/workflows/paper-proof.yml/runs")
            .query(&[
                ("head_sha", head),
                ("branch", branch),
                ("event", "pull_request_target"),
                ("per_page", "1"),
            ]),
    )
    .await?;
    let Some(run) = runs["workflow_runs"].as_array().ok_or(ADMISSION)?.first() else {
        return Ok(false);
    };
    require(
        run["repository"]["id"] == repo.id
            && run["head_repository"]["id"] == repo.id
            && run["path"] == PROOF_WORKFLOW
            && run["head_sha"] == head
            && run["head_branch"] == branch
            && run["event"] == "pull_request_target",
        ADMISSION,
    )?;
    if run["status"] != "completed" {
        return Ok(false);
    }
    require(run["conclusion"] == "success", ADMISSION)?;
    let id = positive(&run["id"])?;
    let attempt = positive(&run["run_attempt"])?;
    let jobs = public_json(
        reader,
        repo,
        &format!("actions/runs/{id}/attempts/{attempt}/jobs?per_page=100"),
    )
    .await?;
    require(
        successful_job(
            &jobs,
            "Paper contribution checks",
            &[
                "Read candidate Git objects and select the target",
                "Extract target statements for maintenance validation",
                "Preserve actual inputs and receipts",
                "Publish the result for this proof revision",
            ],
        ),
        ADMISSION,
    )?;
    Ok(true)
}

pub(in crate::provisioning) async fn deliver_source_review(
    session: &Session<'_>,
    repo: &Repository,
    workspace: &Workspace,
    review: &SourceReview,
) -> Result<(), Failure> {
    require(supports_site_review(&workspace.registry), ADMISSION)?;
    let id = review.proposal["target_id"].as_str().ok_or(ADMISSION)?;
    let paths = ReviewPaths::new(id)?;
    let row = &workspace.registry["targets"][id];
    if row["state"] == "ready" {
        return Ok(());
    }
    let proposal = &review.proposal;
    let audit = &review.audit;
    let proposal_bytes = bytes(proposal)?;
    let audit_bytes = bytes(audit)?;
    require(
        row["state"] == "preparing"
            && row["target_digest"] == review.target_digest
            && row["source"]["revision"] == review.source_revision
            && row["source"] == proposal["source"]
            && ["en", "zh"].into_iter().all(|locale| {
                ["title", "statement"]
                    .into_iter()
                    .all(|key| row["reading"][locale][key] == proposal["reading"][locale][key])
            })
            && workspace.registry["environment"] == proposal["environment"]
            && row["kind"] == proposal["kind"]
            && proposal["repository"] == repo.full_name
            && proposal["target_id"] == id
            && proposal["target"]["target_digest"] == review.target_digest
            && proposal["review_scope"]["reviewer"] == review.reviewer
            && audit["reviewer_operation"] == review.reviewer
            && audit["disposition"] == "supported"
            && audit["proposal_digest"] == sha256(&proposal_bytes),
        ADMISSION,
    )?;
    let reader = &session.reader;
    require(
        file(reader, repo, &paths.target, &workspace.head).await?
            == proposal["target"]["lean"]
                .as_str()
                .ok_or(ADMISSION)?
                .as_bytes(),
        ADMISSION,
    )?;
    let branch = source_review_branch(review)?;
    let base = &workspace.head;
    let token = session.source_review_token(repo).await?;
    let request = |method, path: &str| session.review_request(repo, &token, method, path);
    let ref_path = format!("git/ref/heads/{branch}");
    let head = if let Some(reference) = optional(request(Method::GET, &ref_path)).await? {
        require(
            reference["ref"] == format!("refs/heads/{branch}")
                && reference["object"]["type"] == "commit",
            ADMISSION,
        )?;
        commit_sha(&reference["object"]["sha"])?.to_owned()
    } else {
        create(
            request(Method::POST, "git/refs")
                .json(&json!({"ref":format!("refs/heads/{branch}"),"sha":base})),
        )
        .await?;
        base.clone()
    };
    // A lost ref creation response can leave the branch at an older main commit.
    if ancestor(reader, repo, &head, base).await? {
        let commit = provider_json(reader.target_read(repo, &format!("commits/{head}"))).await?;
        require(commit["sha"] == head, WORKSPACE)?;
        let tree = git_tree(reader, repo, commit_sha(&commit["commit"]["tree"]["sha"])?).await?;
        require(
            !tree.regular_file(&paths.proposal)? && !tree.regular_file(&paths.audit)?,
            ADMISSION,
        )?;
        let mut changes = vec![
            addition(&paths.proposal, &proposal_bytes),
            addition(&paths.audit, &audit_bytes),
        ];
        if tree.regular_file(FILEMAP)? {
            let original = file(reader, repo, FILEMAP, &head).await?;
            if let Some(updated) = review_filemap(&original, &paths)? {
                changes.push(addition(FILEMAP, updated.as_bytes()));
            }
        }
        session
            .commit_review_files(
                repo,
                &branch,
                &head,
                changes,
                "Record the independent source review",
            )
            .await?;
    }
    let pulls = provider_json(request(Method::GET, "pulls").query(&[
        ("state", "all"),
        ("base", repo.default_branch.as_str()),
        ("head", &format!("{}:{branch}", repo.owner.login)),
    ]))
    .await?;
    let rows = pulls.as_array().ok_or(ADMISSION)?;
    let number = match rows.as_slice() {
        [] => {
            let body = format!(
                "Lean4Human received an independent review of the frozen proposition at commit `{}`.\n\nThe proposal and audit bind the source to target digest `{}`. This PR registers those records for Mathesis maintenance validation.",
                review.source_revision, review.target_digest
            );
            let pull = create(request(Method::POST, "pulls").json(&json!({
                "base": repo.default_branch,
                "head": branch,
                "title": "feat(source): admit the reviewed frozen proposition",
                "body": body,
            })))
            .await?;
            positive(&pull["number"])?
        }
        [pull] => positive(&pull["number"])?,
        _ => return Err(ADMISSION.into()),
    };
    let path = format!("pulls/{number}");
    let pull = provider_json(request(Method::GET, &path)).await?;
    verify_site_pull(reader, repo, &pull, review).await?;
    require(
        pull["state"] == "open" && pull["base"]["sha"] == *base,
        ADMISSION,
    )?;
    let head = commit_sha(&pull["head"]["sha"])?;
    let (stored_proposal, stored_audit, stored_target, manifest, files) = tokio::try_join!(
        file(reader, repo, &paths.proposal, head),
        file(reader, repo, &paths.audit, head),
        file(reader, repo, &paths.target, head),
        file(reader, repo, REGISTRY, head),
        provider_json(request(Method::GET, &format!("{path}/files?per_page=100")))
    )?;
    require(
        stored_proposal == proposal_bytes
            && stored_audit == audit_bytes
            && sha256(&stored_target) == review.target_digest,
        ADMISSION,
    )?;
    let files = files.as_array().ok_or(ADMISSION)?;
    require(
        pull["changed_files"] == files.len()
            && files.iter().all(|f| {
                f["filename"].as_str().is_some_and(|path| {
                    [
                        paths.proposal.as_str(),
                        paths.audit.as_str(),
                        FILEMAP,
                        REGISTRY,
                    ]
                    .contains(&path)
                }) && matches!(f["status"].as_str(), Some("added" | "modified"))
            }),
        ADMISSION,
    )?;
    let changed = |path: &str| files.iter().any(|f| f["filename"] == path);
    require(changed(&paths.proposal) && changed(&paths.audit), ADMISSION)?;
    let original_map = optional(
        reader
            .target_read(repo, &format!("contents/{FILEMAP}"))
            .query(&[("ref", base)]),
    )
    .await?;
    if let Some(record) = original_map {
        let original = file_bytes(&record, FILEMAP)?;
        let expected = review_filemap(&original, &paths)?;
        require(changed(FILEMAP) == expected.is_some(), ADMISSION)?;
        if let Some(updated) = expected {
            require(
                file(reader, repo, FILEMAP, head).await? == updated.as_bytes(),
                ADMISSION,
            )?;
        }
    } else {
        require(!changed(FILEMAP), ADMISSION)?;
    }
    let mut ready = workspace.registry.clone();
    let target = &mut ready["targets"][id];
    target["state"] = json!("ready");
    target["review"] = proposal["review_scope"].clone();
    target["review"]["evidence"] = json!({
        "owner_pull_request": number,
        "proposal_sha256": sha256(&proposal_bytes),
        "audit_sha256": sha256(&audit_bytes),
    });
    let current: Value = serde_json::from_slice(&manifest).map_err(|_| ADMISSION)?;
    if current == workspace.registry {
        session
            .commit_review_files(
                repo,
                &branch,
                head,
                vec![addition(REGISTRY, &bytes(&ready)?)],
                "Bind the source review to its admission PR",
            )
            .await?;
        return Ok(());
    }
    require(current == ready && changed(REGISTRY), ADMISSION)?;
    let checker = workspace.registry["harness_revision"]
        .as_str()
        .and_then(paper_policy)
        .ok_or(ADMISSION)?;
    require(
        sha256(&file(reader, repo, PROOF_WORKFLOW, base).await?) == checker.proof_digest,
        ADMISSION,
    )?;
    if !maintenance_checked(reader, repo, head, &branch).await? {
        return Ok(());
    }
    session.protect_review_merge(repo, base).await?;
    let response = request(Method::PUT, &format!("{path}/merge"))
        .json(&json!({"sha":head,"merge_method":"merge"}))
        .send()
        .await
        .map_err(|_| FailureCode::TargetInitializationUnconfirmed)?;
    let merged: Value = decode(response, StatusCode::OK, ADMISSION).await?;
    require(
        merged["merged"] == true && merged["sha"].as_str().is_some_and(valid_sha),
        ADMISSION,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_registers_proof_paths_once_and_preserves_existing_rows() {
        let map = br#"{"schema_version":2,"status":"active","files":[],"custom":1.00}"#;
        let paths = ReviewPaths::new("scaled-site-counts").unwrap();
        let first = review_filemap(map, &paths).unwrap().unwrap();
        assert!(first.contains(r#""custom":1.00"#));
        let mut parsed: Value = serde_json::from_str(&first).unwrap();
        let rows = parsed["reserved_files"].as_array_mut().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0]["selector"],
            json!({"path":"lean/proofs/scaled-site-counts/Solution.lean"})
        );
        assert_eq!(
            rows[1]["selector"],
            json!({"directory":"lean/proofs/scaled-site-counts/Modules","suffix":".lean"})
        );
        for row in rows.iter() {
            assert_eq!(row["verification"], json!({"role":"data","roots":[]}));
            assert_eq!(
                row["edges"][0]["to"],
                "file:.github/workflows/paper-proof.yml"
            );
        }
        assert!(review_filemap(first.as_bytes(), &paths).unwrap().is_none());

        let solution = rows.remove(0);
        let other = json!({"selector":{"path":"other-file"},"owner":"other"});
        rows.push(other.clone());
        let restored = review_filemap(&serde_json::to_vec(&parsed).unwrap(), &paths)
            .unwrap()
            .unwrap();
        let restored: Value = serde_json::from_str(&restored).unwrap();
        assert_eq!(restored["reserved_files"][1], other);
        assert_eq!(restored["reserved_files"][2], solution);

        parsed["reserved_files"][0]["owner"] = json!("different-owner");
        assert!(review_filemap(&serde_json::to_vec(&parsed).unwrap(), &paths).is_err());
    }
}
