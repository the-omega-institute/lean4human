use super::*;

struct CorrectionWorkspace {
    workspace: Workspace,
    old_entry: Value,
    manuscript: Vec<u8>,
    preparation: Vec<u8>,
    head_manuscript: Vec<u8>,
    head_preparation: Vec<u8>,
    head_target: Vec<u8>,
    head_input: Vec<u8>,
}

// verus-boundary 62eafbaae8f847a54fe9a46f79e8be5fed40762e35aa4d7cca274d0da362d29d Collects the pinned registry, target, original manuscript and branch head from GitHub for the correction check.
async fn correction_workspace(
    reader: &ReadSession<'_>,
    repo: &Repository,
    verified: &VerifiedRepository,
    old: &Frozen,
) -> Result<CorrectionWorkspace, Failure> {
    let source = verified
        .publication_commit_sha
        .as_deref()
        .ok_or(WORKSPACE)?;
    let lean = lean_file(old);
    let (head, (base, answers), template, old_entry) = tokio::try_join!(
        reader.initial_commit(repo),
        workspace_base(reader, repo, verified),
        file(reader, repo, MANUSCRIPT, &verified.initial_commit_sha),
        registered_entry(reader, repo, verified, source, old, &lean),
    )?;
    let workspace =
        read_initialized(reader, repo, verified, head.sha, source, &base, &answers).await?;
    let (head_target, head_input, head_manuscript, head_preparation) = tokio::try_join!(
        file(reader, repo, TARGET_LEAN, &workspace.head),
        file(reader, repo, PUBLICATION_LEAN, &workspace.head),
        file(reader, repo, MANUSCRIPT, &workspace.head),
        file(reader, repo, PUBLICATION_README, &workspace.head),
    )?;
    require(
        crate::repository_policy::correction_target(
            workspace.registry["targets"]
                .as_object()
                .map_or(0, |rows| rows.len()),
            workspace.registry["targets"][TARGET_ID]["state"] == "preparing",
            workspace
                .registry
                .get("primary")
                .is_none_or(|primary| primary == TARGET_ID),
            supports_site_review(&workspace.registry),
        ),
        WORKSPACE,
    )?;
    Ok(CorrectionWorkspace {
        workspace,
        old_entry,
        manuscript: template,
        preparation: publication_readme(old).into_bytes(),
        head_manuscript,
        head_preparation,
        head_target,
        head_input,
    })
}

impl CorrectionWorkspace {
    // verus-boundary 15f1f1846b13fae2240a6c21e63b7c7f346670cfe0930f086a0de01ffec0c137 Compares serialized registry and manuscript bytes and passes the observations to original_workspace.
    fn original(&self, old: &Frozen) -> bool {
        crate::repository_policy::original_workspace(
            self.workspace.registry["targets"][TARGET_ID] == self.old_entry,
            self.matches_files(
                &publication_manuscript(old, &self.manuscript),
                &self.preparation,
                &lean_file(old),
            ),
        )
    }

    // verus-boundary 33ef3026d3d7dea13ae66791285fcdd8163338738b6fb2a96dc4ae2635451530 Passes the pinned GitHub file comparisons to correction_files.
    fn matches_files(&self, manuscript: &[u8], preparation: &[u8], lean: &str) -> bool {
        crate::repository_policy::correction_files(
            self.head_manuscript == manuscript,
            self.head_preparation == preparation,
            self.head_target == lean.as_bytes(),
            self.head_input == lean.as_bytes(),
        )
    }
}

// verus-boundary a3879e46a54da68bc29cdeb6d7b0776910b1a42e078fab4e106f66fa667e9a3c Checks that the preparing registration and files match the pinned publication before a write is reserved.
pub(in crate::provisioning) async fn check_source_correction(
    reader: &ReadSession<'_>,
    repo: &Repository,
    verified: &VerifiedRepository,
    old: &Frozen,
    review: Option<&crate::publishing::SourceReview>,
) -> Result<Option<FailedReviewEvidence>, Failure> {
    let current = correction_workspace(reader, repo, verified, old).await?;
    require(current.original(old), WORKSPACE)?;
    match review {
        Some(review) => source_review::failed_review(reader, repo, &current.workspace, review)
            .await
            .map(Some),
        None => Ok(None),
    }
}

// verus-boundary b9a2322e35fafddc8445873153eead3cb138e90c7e07461a526f3775f15d86f6 Commits corrected documents and reads GitHub ancestry, signed author, files and registration before persisting their revision.
pub(in crate::provisioning) async fn apply_source_correction(
    session: &Session<'_>,
    repo: &Repository,
    verified: &VerifiedRepository,
    old: &Frozen,
    corrected: &Frozen,
    digest: &str,
) -> Result<String, Failure> {
    let reader = &session.reader;
    let lean = lean_file(corrected);
    let mut current = correction_workspace(reader, repo, verified, old).await?;
    let manuscript = publication_manuscript(corrected, &current.manuscript);
    let preparation = publication_readme(corrected);
    let message = format!("Correct Lean4Human frozen manuscript ({digest})");
    let mut files = vec![
        (MANUSCRIPT, manuscript.as_slice()),
        (PUBLICATION_README, preparation.as_bytes()),
    ];
    if crate::repository_policy::target_replaced(lean_file(old).as_bytes(), lean.as_bytes()) {
        files.extend([
            (PUBLICATION_LEAN, lean.as_bytes()),
            (TARGET_LEAN, lean.as_bytes()),
        ]);
    }

    let created = if current.original(old) {
        let commit = session
            .commit_review_files(
                repo,
                &repo.default_branch,
                &current.workspace.head,
                files
                    .iter()
                    .map(|(path, bytes)| addition(path, bytes))
                    .collect(),
                &message,
            )
            .await?;
        current = correction_workspace(reader, repo, verified, old).await?;
        Some(commit)
    } else {
        None
    };
    require(
        current.matches_files(&manuscript, preparation.as_bytes(), &lean),
        WORKSPACE,
    )?;

    // A lost response can leave main beyond the source commit. Find the actual
    // manuscript change on that history and check the App's immutable commit.
    let previous = &current.workspace.publication_commit;
    let source = match created {
        Some(sha) => sha,
        None => {
            let history = provider_json(reader.target_read(repo, "commits").query(&[
                ("sha", current.workspace.head.as_str()),
                ("path", MANUSCRIPT),
                ("per_page", "1"),
            ]))
            .await?;
            let latest = history
                .as_array()
                .and_then(|rows| rows.first())
                .ok_or(WORKSPACE)?;
            commit_sha(&latest["sha"])?.to_owned()
        }
    };
    let original_path = format!("commits/{previous}");
    let revision_path = format!("commits/{source}");
    let (
        original,
        revision,
        descends,
        current_contains_source,
        revised_preparation,
        revised_input,
        expected,
    ) = tokio::try_join!(
        repository_json(reader, repo, &original_path),
        repository_json(reader, repo, &revision_path),
        ancestor(reader, repo, previous, &source),
        ancestor(reader, repo, &source, &current.workspace.head),
        file(reader, repo, PUBLICATION_README, &source),
        file(reader, repo, PUBLICATION_LEAN, &source),
        registered_entry(reader, repo, verified, &source, corrected, &lean),
    )?;
    let actor = positive(&original["author"]["id"])?;
    require(
        source != *previous
            && original["sha"] == *previous
            && revision["sha"] == source
            && descends
            && current_contains_source
            && revised_preparation == preparation.as_bytes()
            && revised_input == lean.as_bytes()
            && revision["commit"]["message"] == message
            && revision["commit"]["verification"]["verified"] == true
            && revision["author"]["type"] == "Bot"
            && revision["author"]["id"] == actor
            && revision["parents"]
                .as_array()
                .is_some_and(|parents| parents.len() == 1)
            && revision["files"].as_array().is_some_and(|changes| {
                changes.len() == files.len()
                    && changes.iter().all(|file| file["status"] == "modified")
                    && files
                        .iter()
                        .all(|(path, _)| changes.iter().any(|file| file["filename"] == *path))
            }),
        WORKSPACE,
    )?;
    let entry = &mut current.workspace.registry["targets"][TARGET_ID];
    if *entry != expected {
        require(*entry == current.old_entry, WORKSPACE)?;
        *entry = expected;
        let registered = commit_registration(session, repo, current.workspace, &lean).await?;
        let (head_manuscript, head_preparation, head_input) = tokio::try_join!(
            file(reader, repo, MANUSCRIPT, &registered.head),
            file(reader, repo, PUBLICATION_README, &registered.head),
            file(reader, repo, PUBLICATION_LEAN, &registered.head),
        )?;
        require(
            crate::repository_policy::correction_files(
                head_manuscript == manuscript,
                head_preparation == preparation.as_bytes(),
                true, // commit_registration checked the canonical target at this head.
                head_input == lean.as_bytes(),
            ),
            WORKSPACE,
        )?;
    }
    Ok(source)
}
