//! Submit the reviewed native paper artifacts from the publisher installation.
use super::*;
use crate::publishing::SourceReview;
use reqwest::Method;

const PROPOSAL: &str = "lean/preparation/proposition/proposal.json";
const AUDIT: &str = "lean/preparation/proposition/audit.json";

// The first proof arrives after admission. Its two supported paths must be
// registered in the base tree before the contributor creates any Lean files.
// verus-boundary 71f2871b4b8f116a98aa9f2aebe9f7b96e960741c778fde949ab2ecc31782dbf Edits the template's raw JSON without reserializing unrelated entries and registers the two reserved proof paths.
fn review_filemap(original: &[u8]) -> Result<Option<String>, Failure> {
    let file_rows = register_paths(original, &[PROPOSAL, AUDIT])?;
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
    for selector in [
        json!({"path": format!("lean/proofs/{TARGET_ID}/Solution.lean")}),
        json!({"directory": format!("lean/proofs/{TARGET_ID}/Modules"), "suffix": ".lean"}),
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

// verus-boundary dad199bfe897a7baa1a9f5e064b897e22973a189e9a16c6382891b209caabde1 Serializes pretty JSON plus its trailing line ending for the immutable review digest.
fn bytes(value: &Value) -> Result<Vec<u8>, Failure> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|_| ADMISSION)?;
    bytes.push(b'\n');
    Ok(bytes)
}

// verus-boundary 6eb9534505df9cc5efbcb179363ac49755ac72bb90450402ecf81d1fcd78189f Constructs the Git branch name from the digest of serialized review audit bytes.
pub(in crate::provisioning) fn source_review_branch(
    review: &SourceReview,
) -> Result<String, Failure> {
    Ok(format!(
        "feat/source-review-{}",
        sha256(&bytes(&review.audit)?)
    ))
}

// verus-boundary 60e9b4f50076a2322a91ee404d9cae469184bb2daf879b542d76e822299269e9 Reads the signed source commit and submits GitHub identity and branch observations to site_review_pull.
pub(super) async fn verify_site_pull(
    reader: &ReadSession<'_>,
    repo: &Repository,
    pull: &Value,
    review: &SourceReview,
) -> Result<(), Failure> {
    let source =
        repository_json(reader, repo, &format!("commits/{}", review.source_revision)).await?;
    let actor = positive(&source["author"]["id"])?;
    require(
        crate::repository_policy::site_review_pull(crate::repository_policy::SiteReviewPull {
            commit: source["sha"] == review.source_revision,
            signed_bot: source["author"]["type"] == "Bot",
            verified: source["commit"]["verification"]["verified"] == true,
            head_repository: pull["head"]["repo"]["id"] == repo.id,
            head_ref: pull["head"]["ref"] == source_review_branch(review)?,
            base_repository: pull["base"]["repo"]["id"] == repo.id,
            base_ref: pull["base"]["ref"] == repo.default_branch,
            pull_bot: pull["user"]["type"] == "Bot",
            same_author: pull["user"]["id"] == actor,
            merged: pull["merged"] == true,
            merge_bot: pull["merged_by"]["type"] == "Bot",
            same_merger: pull["merged_by"]["id"] == actor,
        }),
        ADMISSION,
    )
}

// verus-boundary b64ec7e3a03a7be4bf47292e05be7dbee1b726ab825b4b625e01e51ca958b39b Decodes the GitHub lookup response, projecting HTTP 404 to a missing object.
async fn optional(request: RequestBuilder) -> Result<Option<Value>, Failure> {
    let response = send(request, READ).await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    decode(response, StatusCode::OK, READ).await.map(Some)
}

// verus-boundary bcefc26150b96e6f51cb8d0c141a7f028c2efbaa135de0608d4027932f40949e Decodes a GitHub creation response using the target-initialization failure code.
async fn create(request: RequestBuilder) -> Result<Value, Failure> {
    read(
        request,
        StatusCode::CREATED,
        FailureCode::TargetInitializationUnconfirmed,
    )
    .await
}

// verus-boundary 7c8f08aed46dbd48df64409fc15fb62e620ef05043469a104017154063f3a9fe Reads the attempt's workflow jobs and applies successful_job to the required maintenance steps.
async fn maintenance_checked(
    reader: &ReadSession<'_>,
    repo: &Repository,
    head: &str,
    branch: &str,
) -> Result<bool, Failure> {
    let runs = provider_json(
        reader
            .target_read(repo, "actions/workflows/paper-proof.yml/runs")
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
    if run["status"] != "completed" || run["conclusion"] == "skipped" {
        return Ok(false);
    }
    require(run["conclusion"] == "success", ADMISSION)?;
    let id = positive(&run["id"])?;
    let attempt = positive(&run["run_attempt"])?;
    let jobs = repository_json(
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

// verus-boundary bb19e574db05b54c4e66792233021c89d9dab027d407c33bf636e3d6a9cdaaea Reconciles Git refs, review files, PR head and jobs before posting a guarded site-review merge.
pub(in crate::provisioning) async fn deliver_source_review(
    session: &Session<'_>,
    reader: &ReadSession<'_>,
    repo: &Repository,
    workspace: &Workspace,
    review: &SourceReview,
) -> Result<(), Failure> {
    require(supports_site_review(&workspace.registry), ADMISSION)?;
    let row = &workspace.registry["targets"][TARGET_ID];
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
            && workspace.registry["environment"] == proposal["environment"]
            && row["kind"] == proposal["kind"]
            && proposal["repository"] == repo.full_name
            && proposal["target_id"] == TARGET_ID
            && proposal["target"]["target_digest"] == review.target_digest
            && proposal["review_scope"]["reviewer"] == review.reviewer
            && audit["reviewer_operation"] == review.reviewer
            && audit["disposition"] == "supported"
            && audit["proposal_digest"] == sha256(&proposal_bytes),
        ADMISSION,
    )?;
    require(
        file(reader, repo, TARGET_LEAN, &workspace.head).await?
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
    let branch_head = if ancestor(reader, repo, &head, base).await? {
        let commit = provider_json(reader.target_read(repo, &format!("commits/{head}"))).await?;
        require(commit["sha"] == head, WORKSPACE)?;
        let tree = git_tree(reader, repo, commit_sha(&commit["commit"]["tree"]["sha"])?).await?;
        require(
            !tree.regular_file(PROPOSAL)? && !tree.regular_file(AUDIT)?,
            ADMISSION,
        )?;
        let mut changes = vec![
            addition(PROPOSAL, &proposal_bytes),
            addition(AUDIT, &audit_bytes),
        ];
        if tree.regular_file(FILEMAP)? {
            let original = file(reader, repo, FILEMAP, &head).await?;
            if let Some(updated) = review_filemap(&original)? {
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
            .await?
    } else {
        head
    };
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
                "draft": true,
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
    if head != branch_head {
        return Ok(());
    }
    let (stored_proposal, stored_audit, stored_target, manifest, files) = tokio::try_join!(
        file(reader, repo, PROPOSAL, head),
        file(reader, repo, AUDIT, head),
        file(reader, repo, TARGET_LEAN, head),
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
                matches!(
                    f["filename"].as_str(),
                    Some(PROPOSAL | AUDIT | FILEMAP | REGISTRY)
                ) && matches!(f["status"].as_str(), Some("added" | "modified"))
            }),
        ADMISSION,
    )?;
    let changed = |path: &str| files.iter().any(|f| f["filename"] == path);
    require(changed(PROPOSAL) && changed(AUDIT), ADMISSION)?;
    let original_map = optional(
        reader
            .target_read(repo, &format!("contents/{FILEMAP}"))
            .query(&[("ref", base)]),
    )
    .await?;
    if let Some(record) = original_map {
        let original = file_bytes(&record, FILEMAP)?;
        let expected = review_filemap(&original)?;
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
    let target = &mut ready["targets"][TARGET_ID];
    target["state"] = json!("ready");
    target["review"] = proposal["review_scope"].clone();
    target["review"]["evidence"] = json!({
        "owner_pull_request": number,
        "proposal_sha256": sha256(&proposal_bytes),
        "audit_sha256": sha256(&audit_bytes),
    });
    let current: Value = serde_json::from_slice(&manifest).map_err(|_| ADMISSION)?;
    let bound_head;
    let updated;
    let (pull, head) = if current == workspace.registry {
        bound_head = session
            .commit_review_files(
                repo,
                &branch,
                head,
                vec![addition(REGISTRY, &bytes(&ready)?)],
                "Bind the source review to its admission PR",
            )
            .await?;
        // The Git ref can advance before GitHub updates the pull request that
        // supplies the head for the ready_for_review event.
        updated = provider_json(request(Method::GET, &path)).await?;
        if commit_sha(&updated["head"]["sha"])? != bound_head {
            return Ok(());
        }
        verify_site_pull(reader, repo, &updated, review).await?;
        require(
            updated["state"] == "open" && updated["base"]["sha"] == *base,
            ADMISSION,
        )?;
        (&updated, bound_head.as_str())
    } else {
        require(current == ready && changed(REGISTRY), ADMISSION)?;
        (&pull, head)
    };
    let checker = workspace.registry["harness_revision"]
        .as_str()
        .and_then(paper_policy)
        .ok_or(ADMISSION)?;
    require(
        sha256(&file(reader, repo, PROOF_WORKFLOW, base).await?) == checker.proof_digest,
        ADMISSION,
    )?;
    if pull["draft"].as_bool().ok_or(ADMISSION)? {
        let node = pull["node_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(ADMISSION)?;
        session.ready_source_review(&token, node, head).await?;
        return Ok(());
    }
    if !maintenance_checked(reader, repo, head, &branch).await? {
        return Ok(());
    }
    session.protect_review_merge(repo, base).await?;
    let request = request(Method::PUT, &format!("{path}/merge"))
        .json(&json!({"sha":head,"merge_method":"merge"}));
    let response = send(request, FailureCode::TargetInitializationUnconfirmed).await?;
    let diagnostic = ResponseDiagnostics::new(ADMISSION, &response);
    let merged: Value = decode(response, StatusCode::OK, ADMISSION).await?;
    if merged["merged"] != true || !merged["sha"].as_str().is_some_and(valid_sha) {
        diagnostic.log(StatusCode::OK, None, "merge_unconfirmed", None);
        return Err(ADMISSION.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_review_reservations_avoid_rewriting_the_registry() {
        let mut map: Value = serde_json::from_str(
            &review_filemap(br#"{"schema_version":2,"status":"active","files":[]}"#)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        for mut row in std::mem::take(map["files"].as_array_mut().unwrap()) {
            let fields = row.as_object_mut().unwrap();
            let path = fields.remove("path").unwrap();
            fields.insert("selector".to_owned(), json!({"path":path}));
            map["reserved_files"].as_array_mut().unwrap().push(row);
        }
        assert!(review_filemap(&serde_json::to_vec(&map).unwrap())
            .unwrap()
            .is_none());
        let mut ambiguous = map.clone();
        let duplicate = ambiguous["reserved_files"][2].clone();
        ambiguous["reserved_files"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(review_filemap(&serde_json::to_vec(&ambiguous).unwrap()).is_err());
        map["reserved_files"][2]["edges"] = json!([]);
        assert!(review_filemap(&serde_json::to_vec(&map).unwrap()).is_err());
    }

    #[test]
    fn admission_registers_proof_paths_once_and_preserves_existing_rows() {
        let map = br#"{"schema_version":2,"status":"active","files":[],"custom":1.00}"#;
        let first = review_filemap(map).unwrap().unwrap();
        assert!(first.contains(r#""custom":1.00"#));
        let mut parsed: Value = serde_json::from_str(&first).unwrap();
        let rows = parsed["reserved_files"].as_array_mut().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0]["selector"],
            json!({"path":"lean/proofs/proposition/Solution.lean"})
        );
        assert_eq!(
            rows[1]["selector"],
            json!({"directory":"lean/proofs/proposition/Modules","suffix":".lean"})
        );
        for row in rows.iter() {
            assert_eq!(row["verification"], json!({"role":"data","roots":[]}));
            assert_eq!(
                row["edges"][0]["to"],
                "file:.github/workflows/paper-proof.yml"
            );
        }
        assert!(review_filemap(first.as_bytes()).unwrap().is_none());

        let solution = rows.remove(0);
        let other = json!({"selector":{"path":"other-file"},"owner":"other"});
        rows.push(other.clone());
        let restored = review_filemap(&serde_json::to_vec(&parsed).unwrap())
            .unwrap()
            .unwrap();
        let restored: Value = serde_json::from_str(&restored).unwrap();
        assert_eq!(restored["reserved_files"][1], other);
        assert_eq!(restored["reserved_files"][2], solution);

        parsed["reserved_files"][0]["owner"] = json!("different-owner");
        assert!(review_filemap(&serde_json::to_vec(&parsed).unwrap()).is_err());
    }
}
