use super::*;

struct CorrectionWorkspace {
    workspace: Workspace,
    old_entry: Value,
    manuscript: Vec<u8>,
    preparation: Vec<u8>,
    head_manuscript: Vec<u8>,
    head_preparation: Vec<u8>,
}

// verus-boundary 6b71d3bdd6aa7a6afe36de4f75ae9b2b8cd620d5d3e7d5dfd5f4a04bf6e9d7da Collects the pinned registry, target, original manuscript and branch head from GitHub for the correction check.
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
    let (target, input, head_manuscript, head_preparation) = tokio::try_join!(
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
    require(
        target == lean.as_bytes() && input == lean.as_bytes(),
        FailureCode::TargetPropositionMismatch,
    )?;
    Ok(CorrectionWorkspace {
        workspace,
        old_entry,
        manuscript: template,
        preparation: publication_readme(old).into_bytes(),
        head_manuscript,
        head_preparation,
    })
}

impl CorrectionWorkspace {
    // verus-boundary 6f7235bd2941af774c77b44c8b8aa66d66f247a0e3703e7cffe836898c8f3a19 Compares serialized registry and manuscript bytes and passes the observations to original_workspace.
    fn original(&self, old: &Frozen) -> bool {
        crate::repository_policy::original_workspace(
            self.workspace.registry["targets"][TARGET_ID] == self.old_entry,
            self.head_manuscript == publication_manuscript(old, &self.manuscript),
            self.head_preparation == self.preparation,
        )
    }
}

// verus-boundary 96c974de432f320fda06e3d99716b9c8397ad34e68762ecb9612cc7218937a81 Loads the live workspace and applies correction_admissible before accepting a manuscript-only change.
pub(in crate::provisioning) async fn check_source_correction(
    reader: &ReadSession<'_>,
    repo: &Repository,
    verified: &VerifiedRepository,
    old: &Frozen,
    corrected: &Frozen,
) -> Result<(), Failure> {
    let current = correction_workspace(reader, repo, verified, old).await?;
    require(
        crate::repository_policy::correction_admissible(
            current.original(old),
            current.head_manuscript != publication_manuscript(corrected, &current.manuscript),
            lean_file(old) == lean_file(corrected),
        ),
        WORKSPACE,
    )
}

// verus-boundary f949295cde752a7737c02e25912f4c9ac31e9a73748fdb8b844f3c096d22a270 Commits corrected documents and reads GitHub ancestry, signed author, files and registration before persisting their revision.
pub(in crate::provisioning) async fn apply_source_correction(
    session: &Session<'_>,
    repo: &Repository,
    verified: &VerifiedRepository,
    old: &Frozen,
    corrected: &Frozen,
    digest: &str,
) -> Result<String, Failure> {
    let reader = &session.reader;
    let lean = lean_file(old);
    require(
        lean == lean_file(corrected),
        FailureCode::TargetPropositionMismatch,
    )?;
    let mut current = correction_workspace(reader, repo, verified, old).await?;
    let manuscript = publication_manuscript(corrected, &current.manuscript);
    let preparation = publication_readme(corrected);
    let message = format!("Correct Lean4Human frozen manuscript ({digest})");

    let created = if current.original(old) {
        let commit = session
            .commit_review_files(
                repo,
                &repo.default_branch,
                &current.workspace.head,
                vec![
                    addition(MANUSCRIPT, &manuscript),
                    addition(PUBLICATION_README, preparation.as_bytes()),
                ],
                &message,
            )
            .await?;
        current = correction_workspace(reader, repo, verified, old).await?;
        Some(commit)
    } else {
        None
    };
    require(
        current.head_manuscript == manuscript && current.head_preparation == preparation.as_bytes(),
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
    let (original, revision, descends, current_contains_source, revised_preparation, expected) = tokio::try_join!(
        repository_json(reader, repo, &original_path),
        repository_json(reader, repo, &revision_path),
        ancestor(reader, repo, previous, &source),
        ancestor(reader, repo, &source, &current.workspace.head),
        file(reader, repo, PUBLICATION_README, &source),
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
            && revision["commit"]["message"] == message
            && revision["commit"]["verification"]["verified"] == true
            && revision["author"]["type"] == "Bot"
            && revision["author"]["id"] == actor
            && revision["parents"]
                .as_array()
                .is_some_and(|parents| parents.len() == 1)
            && revision["files"].as_array().is_some_and(|files| {
                files.len() == 2
                    && files.iter().all(|file| file["status"] == "modified")
                    && [MANUSCRIPT, PUBLICATION_README]
                        .iter()
                        .all(|path| files.iter().any(|file| file["filename"] == *path))
            }),
        WORKSPACE,
    )?;
    let entry = &mut current.workspace.registry["targets"][TARGET_ID];
    if *entry != expected {
        require(*entry == current.old_entry, WORKSPACE)?;
        *entry = expected;
        commit_registration(session, repo, current.workspace, &lean).await?;
    }
    Ok(source)
}
