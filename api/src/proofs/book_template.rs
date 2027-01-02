//! Admit the managed engineering update from the official prover template.
use super::{
    bounded, graphql, json, policy, provider_response, sha, ProofAccess, Verification, MAIN_REF,
    MAX_JSON, PROOF_WORKFLOW, PUBLISH_WORKFLOW, SOURCE, TARGET_REGISTRY,
};
use crate::provisioning::{git_blob_oid, github, workspace_registry, TARGET_LEAN};
use reqwest::{Method, StatusCode};
use serde_json::Value;
use std::collections::{btree_map::Entry as CacheEntry, BTreeMap, BTreeSet};

const INVALID: &str = "invalid_managed_template_update";
const OFFICIAL_REQUEST_LIMIT: u8 = 24;
const OFFICIAL_REQUEST_LIMIT_EXCEEDED: &str = "managed_template_source_request_limit_exceeded";
const MANIFEST: &str = "template-manifest.json";
pub(super) const SIX_HOUR_TEMPLATE: &str = "6207b30837c04b8cf1555313618c19a2f1a37f23";
const WORKFLOW_VERIFIER: &str = "lean/engineering/paper_workflows.py";
pub(super) const FILEMAP: &str = ".chrono-harness/FILEMAP.json";
const VIZ_HUB_TEST: &str = "tools/tests/viz_server_hub.mjs";
pub(super) const MANAGED: &[&str] = &[
    MANIFEST,
    "template.toml",
    "docs/CHANGELOG.md",
    ".github/workflows/ci.yml",
    "tools/ci/plan.py",
    "tools/tests/test_ci_transport.py",
    ".chrono-harness/config-linux-x86_64.json",
    ".chrono-harness/config-macos-aarch64.json",
    ".chrono-harness/judges-linux-x86_64.json",
    ".chrono-harness/judges-macos-aarch64.json",
    ".config/mise/conf.d/chrono-harness.toml",
    ".github/actions/harness-tools/action.yml",
];
// Managed paths in the Books v2.0.8 publication release. The official Prover
// snapshots must still identify every blob and any Prover-specific overlay.
const PUBLICATION_MANAGED: &[&str] = &[
    MANIFEST,
    "template.toml",
    "docs/CHANGELOG.md",
    ".github/workflows/ci.yml",
    FILEMAP,
    ".chrono-harness/USAGE.md",
    ".chrono-harness/config-linux-x86_64.json",
    ".chrono-harness/config-macos-aarch64.json",
    ".chrono-harness/judges-linux-x86_64.json",
    ".chrono-harness/judges-macos-aarch64.json",
    ".chrono-harness/verification/publication_boundary.rs",
    ".config/mise/conf.d/chrono-harness.toml",
    "tools/ci/harness_accept.py",
    "tools/node/viz-server.mjs",
    "tools/tests/test_harness.py",
    "tools/tests/test_template.py",
    "tools/tests/test_verification.py",
    VIZ_HUB_TEST,
];

// verus-boundary 7e83a298923033c01c2f6f5da6b33799fa446e7170319c5a3add6ddd7203b9a9 Reads GitHub first-parent pages and immutable Git objects within spend_official_request, then verifies the selected delta.
pub(super) async fn resolve(
    access: &ProofAccess<'_>,
    checker: policy::Checker,
    base: &Value,
    head: &Value,
    filemaps: Option<(&[u8], &[u8])>,
) -> Verification<String> {
    let (before, after) = (entries(base)?, entries(head)?);
    let (old_manifest, new_manifest) = (manifest_oid(&before)?, manifest_oid(&after)?);
    let publication = matches!(checker, policy::Checker::Publication);

    // The manifest is only an index. Prover overlays can change without
    // changing it. Publication checks each side against one official tree.
    let fields = r#"oid tree{oid} file(path:"template-manifest.json"){object{__typename oid}}"#;
    let mut page = "oid".to_owned();
    const PAGE_DEPTH: usize = 8;
    for _ in 0..PAGE_DEPTH {
        page = format!("{fields} parents(first:1){{nodes{{{page}}}}}");
    }
    let (owner, repo) = SOURCE
        .split_once('/')
        .expect("registered template repository");
    let query = format!(
        r#"query($rev:String!){{repository(owner:"{owner}",name:"{repo}"){{object(expression:$rev){{... on Commit{{{page}}}}}}}}}"#
    );
    let prefix = format!("repos/{SOURCE}");
    let mut revision = MAIN_REF.to_owned();
    let mut seen = BTreeSet::new();
    let mut release: Option<(String, String)> = None;
    let mut trees = BTreeMap::new();
    let mut blobs = BTreeMap::new();
    let mut remaining = OFFICIAL_REQUEST_LIMIT;
    loop {
        remaining =
            policy::spend_official_request(remaining).ok_or(OFFICIAL_REQUEST_LIMIT_EXCEEDED)?;
        let request = access.request(Method::POST, "graphql").json(&json!({
            "query":query, "variables":{"rev":revision}
        }));
        let response: Value = graphql(
            request,
            "managedTemplateRevisions",
            |body: &Value| {
                body.get("errors")
                    .map(|errors| errors.as_array().map_or(&[][..], Vec::as_slice))
            },
            INVALID,
        )
        .await?;
        let mut commit = &response["data"]["repository"]["object"];
        if revision != MAIN_REF && commit["oid"] != revision {
            return Err(INVALID);
        }
        for _ in 0..PAGE_DEPTH {
            let parents = commit.get("parents").ok_or(INVALID)?;
            let oid = commit["oid"].as_str().filter(|s| sha(s)).ok_or(INVALID)?;
            if !seen.insert(oid.to_owned()) {
                return Err(INVALID);
            }
            let manifest = match &commit["file"] {
                Value::Null if commit.get("file").is_some() => None,
                file if file["object"]["__typename"] == "Blob" => Some(
                    file["object"]["oid"]
                        .as_str()
                        .filter(|s| sha(s))
                        .ok_or(INVALID)?,
                ),
                _ => return Err(INVALID),
            };
            let check_head = release.is_none() && manifest == Some(new_manifest);
            let check_base = manifest == Some(old_manifest);
            if !publication && check_base && release.is_none() && !check_head {
                return Err(INVALID);
            }
            if check_head || (check_base && release.is_some()) {
                let tree_id = commit["tree"]["oid"]
                    .as_str()
                    .filter(|s| sha(s))
                    .ok_or(INVALID)?;
                let tree = match trees.entry(tree_id.to_owned()) {
                    CacheEntry::Occupied(cached) => cached.into_mut(),
                    CacheEntry::Vacant(slot) => {
                        remaining = policy::spend_official_request(remaining)
                            .ok_or(OFFICIAL_REQUEST_LIMIT_EXCEEDED)?;
                        let tree: Value = json(access.request(
                            Method::GET,
                            &format!("{prefix}/git/trees/{tree_id}?recursive=1"),
                        ))
                        .await?;
                        if tree["sha"] != tree_id {
                            return Err(INVALID);
                        }
                        slot.insert(tree)
                    }
                };
                let official = entries(tree)?;
                if manifest_oid(&official)? != manifest.ok_or(INVALID)? {
                    return Err(INVALID);
                }
                let filemap = if let Some(entry) = official
                    .get(FILEMAP)
                    .filter(|entry| publication && regular_file(entry))
                {
                    let blob = match blobs.entry(entry.oid.to_owned()) {
                        CacheEntry::Occupied(cached) => cached.into_mut(),
                        CacheEntry::Vacant(slot) => {
                            remaining = policy::spend_official_request(remaining)
                                .ok_or(OFFICIAL_REQUEST_LIMIT_EXCEEDED)?;
                            let response = provider_response(
                                access.raw(&format!("{prefix}/git/blobs/{}", entry.oid)),
                                StatusCode::OK,
                                INVALID,
                            )
                            .await?;
                            slot.insert(bounded(response, MAX_JSON).await?)
                        }
                    };
                    Some(blob.as_slice())
                } else {
                    None
                };
                // OriginalEvent uses the manifest-identified delta, including its
                // existing allowance for untouched local overrides. Verify still
                // binds any verifier repair to both workflows on the release tree.
                let matches = |installed, filemap| {
                    !publication || publication_snapshot_matches(installed, &official, filemap)
                };
                if check_head && matches(&after, filemap.zip(filemaps.map(|(_, new)| new))) {
                    release = Some((oid.to_owned(), tree_id.to_owned()));
                }
                if let Some((release_oid, release_tree_id)) = &release {
                    if check_base && matches(&before, filemap.zip(filemaps.map(|(old, _)| old))) {
                        let release_tree = trees.get(release_tree_id).ok_or(INVALID)?;
                        verify(
                            checker,
                            base,
                            head,
                            &trees[tree_id],
                            release_tree,
                            publication,
                        )?;
                        return Ok(release_oid.to_owned());
                    }
                }
            }
            let [parent] = parents["nodes"].as_array().ok_or(INVALID)?.as_slice() else {
                return Err(INVALID);
            };
            commit = parent;
        }
        if commit.get("parents").is_some() {
            return Err(INVALID);
        }
        let next = commit["oid"].as_str().filter(|s| sha(s)).ok_or(INVALID)?;
        if seen.contains(next) {
            return Err(INVALID);
        }
        revision = next.to_owned();
    }
}

// verus-boundary 5686e27405c05732e5acac62a6f631f5b286f7695b630564259a9a74ae1725d8 Parses both managed JSON manifests and passes each normalized file change to manifest_entry.
pub(super) fn manifest_delta(
    original: &[u8],
    candidate: &[u8],
    publication: bool,
) -> Verification<(String, String)> {
    let fields = |bytes: &[u8]| -> Verification<Value> {
        let document: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        if document["schema"] != "trureturing-books.template-manifest.v1"
            || document["template"] != "trureturing-books-template"
            || !document["files"].is_object()
        {
            return Err(INVALID);
        }
        Ok(document)
    };
    let before = fields(original)?;
    let after = fields(candidate)?;
    let old = before["files"].as_object().ok_or(INVALID)?;
    let new = after["files"].as_object().ok_or(INVALID)?;
    let managed = if publication {
        PUBLICATION_MANAGED
    } else {
        MANAGED
    };
    if old.keys().chain(new.keys()).any(|path| {
        !policy::manifest_entry(
            old.get(path) == new.get(path),
            managed.contains(&path.as_str()),
        )
    }) {
        return Err(INVALID);
    }
    let version = |v: &Value| {
        v["version"]
            .as_str()
            .filter(|version| !version.is_empty())
            .map(str::to_owned)
            .ok_or(INVALID)
    };
    Ok((version(&before)?, version(&after)?))
}

// verus-boundary 7e72466faba3bac9136e41fc7d1c63a91f2ca6aa2ad9d6d1feb5e3347f000b88 Splits the actual template.toml section into preserved byte spans and applies version_line to each version assignment.
pub(super) fn version_edit(
    original: &[u8],
    candidate: &[u8],
    before: &str,
    after: &str,
) -> Verification<()> {
    if before == after {
        return if original == candidate {
            Ok(())
        } else {
            Err(INVALID)
        };
    }
    // The managed release file has a single version assignment in [template].
    // Keep every other setting, managed path and comment byte-for-byte.
    let text = std::str::from_utf8(original).map_err(|_| INVALID)?;
    let (prefix, template) = text.split_once("[template]\n").ok_or(INVALID)?;
    let old = format!("version = \"{before}\"");
    let new = format!("version = \"{after}\"");
    let mut changed = false;
    let mut section = true;
    let mut expected = format!("{prefix}[template]\n");
    for line in template.split_inclusive('\n') {
        let content = line.trim_end_matches('\n');
        if content.starts_with('[') {
            section = false;
        }
        match policy::version_line(section, content == old, changed) {
            policy::VersionLine::Duplicate => return Err(INVALID),
            policy::VersionLine::Replace => {
                changed = true;
                expected.push_str(&new);
                expected.push_str(&line[content.len()..]);
            }
            policy::VersionLine::Preserve => expected.push_str(line),
        }
    }
    if changed && expected.as_bytes() == candidate {
        Ok(())
    } else {
        Err(INVALID)
    }
}

#[derive(PartialEq, Eq)]
struct Entry<'a> {
    kind: &'a str,
    mode: &'a str,
    oid: &'a str,
}

type Entries<'a> = BTreeMap<&'a str, Entry<'a>>;

// verus-boundary b2acc4ae3c68075bda274bf8637090a979743e42368e39306ae3e8db056674af Resolves the configured template repository's main commit and binds it to the requested revision.
async fn official_pin(
    access: &ProofAccess<'_>,
    requested: &str,
) -> Verification<github::TemplatePin> {
    let pin = access
        .official_template()
        .await
        .map_err(|_| "topic_workflow_unavailable")?;
    if requested != pin.commit_sha || !sha(requested) {
        return Err("official_template_revision_changed");
    }
    Ok(pin)
}

// verus-boundary e3e42dbd884c57bb89d4039f321410a3457370fa5b931c57768005e157a21454 Resolves the configured template repository and its current main before reading only immutable Git trees and blobs.
pub(super) async fn latest(
    access: &ProofAccess<'_>,
    slug: &str,
    base: &str,
    head: &str,
    requested: &str,
    expected_checker: Option<&str>,
) -> Verification<&'static str> {
    let pin = official_pin(access, requested).await?;
    let source = format!("repositories/{}", pin.id);
    let topic = format!("repos/{slug}");
    let tree = |prefix: &str, rev: &str| {
        json::<Value>(access.request(
            Method::GET,
            &format!("{prefix}/git/trees/{rev}?recursive=1"),
        ))
    };
    let (before, after, official) = tokio::try_join!(
        tree(&topic, base),
        tree(&topic, head),
        tree(&source, &pin.tree_sha)
    )?;
    if official["sha"] != pin.tree_sha {
        return Err(INVALID);
    }
    latest_tree(&before, &after, &official)?;
    let (registry, original, candidate, proof, publish, filemap, mapped) = tokio::try_join!(
        super::raw_file(access, &source, super::TARGET_REGISTRY, requested),
        super::raw_file(access, &topic, super::TARGET_REGISTRY, base),
        super::raw_file(access, &topic, super::TARGET_REGISTRY, head),
        super::raw_file(access, &source, PROOF_WORKFLOW, requested),
        super::raw_file(access, &source, PUBLISH_WORKFLOW, requested),
        super::raw_file(access, &source, FILEMAP, requested),
        super::raw_file(access, &topic, FILEMAP, head),
    )?;
    let next = latest_registry(
        slug,
        &registry,
        &original,
        &candidate,
        &filemap,
        &mapped,
        expected_checker,
    )?;
    check_workflows(next, &proof, &publish)?;
    Ok(next)
}

// verus-boundary 50651e4a5dc5b26a8131627aa3b279ac9fea87f0013ce02f9ec82fee6e607479 Hashes both official workflow files and checks their digests against the registry's known Mathesis checker.
fn check_workflows(checker: &str, proof: &[u8], publish: &[u8]) -> Verification<()> {
    let policy = super::paper_policy(checker).ok_or(INVALID)?;
    if super::hash(proof) != policy.proof_digest || super::hash(publish) != policy.publish_digest {
        return Err(INVALID);
    }
    Ok(())
}

// verus-boundary 0ac1e91e59fd2a5f9d656f8fbf37a6082f5dfe06d3ea7dc537354a1eb9426580 Classifies topic-owned Git paths for the producer and the official_file policy.
fn owns(path: &str) -> bool {
    matches!(
        path,
        "README.md"
            | "PROJECT.md"
            | "site.toml"
            | "LICENSE"
            | "problem.json"
            | "paper/note.tex"
            | ".chrono-harness/template-answers.yml"
            | "lean/engineering/.chrono-harness/template-answers.yml"
    ) || [
        "lean/targets/",
        "lean/proofs/",
        "lean/preparation/",
        "lean/environment/",
    ]
    .iter()
    .any(|folder| path.starts_with(folder))
}

const REQUIRED: [&str; 4] = [PROOF_WORKFLOW, PUBLISH_WORKFLOW, TARGET_REGISTRY, FILEMAP];

// verus-boundary 037786b94dc399e194b2c5187b0ca9953092a36a77c9c1218fdc873b09477ab5 Compares Git objects and modes for every path in the three complete trees. Only the registry and projected FILEMAP are decoded separately.
pub(super) fn latest_tree(base: &Value, candidate: &Value, release: &Value) -> Verification<()> {
    latest_entries(
        &required_entries(base)?,
        &required_entries(candidate)?,
        &required_entries(release)?,
    )
}

// verus-boundary 76e4f8868470e4ccdab05b159c1e2ef40a63d7bc19c83750e4892551039769d1 Decodes the recursive Git tree and finds the four mandatory non-executable release files.
fn required_entries(tree: &Value) -> Verification<Entries<'_>> {
    let parsed = entries(tree)?;
    for path in REQUIRED {
        if !parsed.get(path).is_some_and(regular_file) {
            return Err(INVALID);
        }
    }
    Ok(parsed)
}

// verus-boundary 781fcd2a47564ede5527fe3b2c45d502102ae3a9165018293f0fc0e6937b4cf4 Passes each leaf's Git type, mode and object identity to official_file and rejects an unchanged maintenance PR.
fn latest_entries(
    before: &Entries<'_>,
    after: &Entries<'_>,
    official: &Entries<'_>,
) -> Verification<()> {
    // Only leaf objects are compared. Git tree OIDs change with their children.
    let mut changed = false;
    for &path in before.keys().chain(official.keys()).chain(after.keys()) {
        let leaf = |entry: &&Entry<'_>| entry.kind != "tree";
        let old = before.get(path).filter(leaf);
        let new = after.get(path).filter(leaf);
        let source = official.get(path).filter(leaf);
        if !policy::official_file(
            matches!(path, super::TARGET_REGISTRY | FILEMAP),
            owns(path),
            source.is_some(),
            new == old,
            new == source,
        ) {
            return Err(INVALID);
        }
        changed |= new != old;
    }
    if !changed {
        return Err(INVALID);
    }
    Ok(())
}

struct Projection {
    checker: &'static str,
    registry: Value,
    registry_changed: bool,
    filemap: String,
}

// verus-boundary 2d2bca70b4b6f667613fa7fbb7dc0f4f9bd456e913bca634cd8319df9688e698 Compares the candidate registry and FILEMAP with the exact topic projection.
pub(super) fn latest_registry(
    slug: &str,
    registry: &[u8],
    original: &[u8],
    candidate: &[u8],
    filemap: &[u8],
    mapped: &[u8],
    expected_checker: Option<&str>,
) -> Verification<&'static str> {
    let projected = project(slug, registry, original, filemap, expected_checker)?;
    let installed: Value = serde_json::from_slice(candidate).map_err(|_| INVALID)?;
    if installed != projected.registry || projected.filemap.as_bytes() != mapped {
        return Err(INVALID);
    }
    Ok(projected.checker)
}

// verus-boundary bf3969c2fa51b727c5b9b6915ba994a83bfafcef578491e99a96135f6a9bd196 Decodes the official and topic registries and projects the official FILEMAP reservations onto the admitted target ID.
fn project(
    slug: &str,
    registry: &[u8],
    original: &[u8],
    filemap: &[u8],
    expected_checker: Option<&str>,
) -> Verification<Projection> {
    let mut expected: Value = serde_json::from_slice(original).map_err(|_| INVALID)?;
    let official = workspace_registry(registry, SOURCE, "main").map_err(|_| INVALID)?;
    let next = official["harness_revision"]
        .as_str()
        .and_then(super::paper_policy)
        .ok_or(INVALID)?;
    if official.get("primary").is_some()
        || official["targets"] != json!({})
        || official["allow_solution_updates"] != true
        || official["auto_merge"] != false
        || expected["repository"] != slug
        || expected["branch"] != "main"
        || expected["schema"] != official["schema"]
        || expected["environment"] != official["environment"]
        || expected_checker.is_some_and(|old| expected["harness_revision"] != old)
        || expected["harness_revision"]
            .as_str()
            .and_then(super::paper_policy)
            .is_none()
    {
        return Err(INVALID);
    }
    let registry_changed =
        expected["harness_revision"] != next.checker || expected["allow_solution_updates"] != true;
    expected["harness_revision"] = json!(next.checker);
    expected["allow_solution_updates"] = json!(true);
    let targets = expected["targets"]
        .as_object()
        .filter(|targets| targets.len() == 1)
        .ok_or(INVALID)?;
    let id = targets.keys().next().ok_or(INVALID)?;
    if id.is_empty()
        || !id
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
    {
        return Err(INVALID);
    }
    let mut expected_map = std::str::from_utf8(filemap)
        .map_err(|_| INVALID)?
        .to_owned();
    for group in ["preparation", "targets", "proofs"] {
        expected_map = expected_map.replace(
            &format!("lean/{group}/proposition/"),
            &format!("lean/{group}/{id}/"),
        );
    }
    Ok(Projection {
        checker: next.checker,
        registry: expected,
        registry_changed,
        filemap: expected_map,
    })
}

// verus-boundary e0826be2735a361d28b10534382dad326aa20d2526f54c51e6eb96037ffdd3d9 Renders the official FILEMAP bytes with the same canonical publication rows as provisioning.
pub(super) fn publication_filemap(official: &[u8], installed: &[u8]) -> bool {
    crate::provisioning::register_publication(official, true)
        .map(|rendered| rendered.as_ref().map_or(official, |text| text.as_bytes()) == installed)
        .unwrap_or(false)
}

// verus-boundary cfe1e55b8aaff36f2cccba7fe7b9d77e7876a0e3d41403d400c9dfdd0646b090 Decodes GitHub tree JSON into a BTreeMap, validating blob OIDs and rejecting duplicate paths or truncated trees.
fn entries(tree: &Value) -> Verification<Entries<'_>> {
    if tree["truncated"] != false {
        return Err(INVALID);
    }
    let mut result = BTreeMap::new();
    for entry in tree["tree"].as_array().ok_or(INVALID)? {
        let path = entry["path"].as_str().ok_or(INVALID)?;
        let kind = entry["type"].as_str().ok_or(INVALID)?;
        let mode = entry["mode"].as_str().ok_or(INVALID)?;
        let oid = entry["sha"].as_str().filter(|s| sha(s)).ok_or(INVALID)?;
        if result.insert(path, Entry { kind, mode, oid }).is_some() {
            return Err(INVALID);
        }
    }
    Ok(result)
}

// verus-boundary 9ed8228160c60fab9ae7f503d3f410a8da402e0b798efc55af7b385f03e111f2 Normalizes the manifest entry from a validated Git tree.
fn manifest_oid<'a>(tree: &Entries<'a>) -> Verification<&'a str> {
    tree.get(MANIFEST)
        .filter(|entry| regular_file(entry))
        .map(|entry| entry.oid)
        .ok_or(INVALID)
}

// verus-boundary 7791514cebbcf9907de70aa82ebc3554e4dd14532953faa9999351ebe7f52977 Decodes the Git tree entry type and mode for a non-executable file.
fn regular_file(entry: &Entry<'_>) -> bool {
    entry.kind == "blob" && entry.mode == "100644"
}

// verus-boundary 1d10fc327f5140477f1edb19d6dd05bb75d8434b312f4e77a8acd4e27bfff4a1 Compares the Publication managed Git entries and projected FILEMAP against a single official tree.
fn publication_snapshot_matches(
    installed: &Entries<'_>,
    official: &Entries<'_>,
    filemap: Option<(&[u8], &[u8])>,
) -> bool {
    let filemap_ok = filemap.is_some_and(|(source, topic)| {
        installed.get(FILEMAP).is_some_and(regular_file) && publication_filemap(source, topic)
    });
    let paths_match = PUBLICATION_MANAGED
        .iter()
        .copied()
        .filter(|path| *path != FILEMAP)
        .all(|path| {
            installed.get(path) == official.get(path)
                && official.get(path).is_none_or(|entry| {
                    entry.kind == "blob" && matches!(entry.mode, "100644" | "100755")
                })
        });
    policy::managed_snapshot(paths_match, filemap_ok)
}

// verus-boundary 3fb4bf8dc069895308397a985a6d3c854249d177f3a69246367d67ae638fc0a3 Compares both installed workflows and changed Git entries to the official tree and passes mode, source and completeness facts to managed_file and managed_release.
pub(super) fn verify(
    checker: policy::Checker,
    topic_base: &Value,
    candidate: &Value,
    template_base: &Value,
    template_release: &Value,
    filemap_matches: bool,
) -> Verification<()> {
    if !policy::managed_template_checker(checker) {
        return Err(INVALID);
    }
    let publication = matches!(checker, policy::Checker::Publication);
    let managed = match checker {
        policy::Checker::Publication => PUBLICATION_MANAGED,
        // SixHourProof installs the verifier accompanying the two pinned workflows.
        policy::Checker::SixHourProof => &[],
        _ => MANAGED,
    };
    let base = entries(topic_base)?;
    let head = entries(candidate)?;
    let before = entries(template_base)?;
    let release = entries(template_release)?;
    let projected_filemap_matches = filemap_matches
        && base
            .get(TARGET_LEAN)
            .is_some_and(|entry| entry.kind == "blob" && entry.mode == "100644");

    // Compare the complete trees so the compare endpoint's file limit cannot
    // hide a mixed contribution. The Publication release adds one registered test.
    let mut changed = false;
    for (path, added) in &head {
        if !base.contains_key(path) {
            if !policy::managed_file_addition(
                publication,
                *path == VIZ_HUB_TEST,
                !before.contains_key(path),
                added.kind == "blob" && added.mode == "100644",
                release.get(path) == Some(added),
            ) {
                return Err(INVALID);
            }
            changed = true;
        }
    }
    for (path, original) in &base {
        let updated = head.get(path).ok_or(INVALID)?;
        if original == updated {
            continue;
        }
        if original.kind == "tree" && updated.kind == "tree" && original.mode == updated.mode {
            continue;
        }
        // Topics upgraded to the new fork workflow can still carry its previous
        // verifier. Bind its replacement to the release and both installed workflows.
        let verifier = !publication && *path == WORKFLOW_VERIFIER;
        let projected_filemap = publication && *path == FILEMAP;
        let source_matches = if verifier {
            [PROOF_WORKFLOW, PUBLISH_WORKFLOW].iter().all(|workflow| {
                head.get(workflow).is_some_and(|entry| {
                    entry.kind == "blob"
                        && entry.mode == "100644"
                        && release.get(workflow) == Some(entry)
                })
            }) && updated.mode == "100644"
        } else if projected_filemap {
            projected_filemap_matches
                && [before.get(path), release.get(path)]
                    .into_iter()
                    .all(|entry| {
                        entry.is_some_and(|entry| entry.kind == "blob" && entry.mode == "100644")
                    })
                && updated.mode == "100644"
        } else {
            managed.contains(path) && before.get(path) == Some(original)
        };
        if !policy::managed_file(
            source_matches,
            original.kind == "blob",
            updated.kind == "blob",
            original.mode == updated.mode,
            matches!(updated.mode, "100644" | "100755"),
            if projected_filemap {
                projected_filemap_matches
            } else {
                release.get(path) == Some(updated)
            },
        ) {
            return Err(INVALID);
        }
        changed = true;
    }
    // A partially applied template release would register CI files the topic does not run.
    if !policy::managed_release(
        changed,
        managed.iter().all(|path| {
            before.get(path) == release.get(path)
                || if publication && *path == FILEMAP {
                    projected_filemap_matches && base.get(path) != head.get(path)
                } else {
                    release.contains_key(path) && head.get(path) == release.get(path)
                }
        }),
    ) {
        return Err(INVALID);
    }
    Ok(())
}

// verus-boundary 87e94bea0b9fd05266ce61fbd8d8f9d8326fe5ec3f5faaaeef556a1303689ba1 Reads a recursive Git tree and binds the response to the requested root object.
async fn read_tree(access: &ProofAccess<'_>, prefix: &str, oid: &str) -> Verification<Value> {
    let tree: Value = json(access.request(
        Method::GET,
        &format!("{prefix}/git/trees/{oid}?recursive=1"),
    ))
    .await?;
    if tree["sha"] != oid {
        return Err(INVALID);
    }
    Ok(tree)
}

// Git objects in the template need not exist in the topic repository. Fetch
// the selected text blobs together, then send their bytes inline in one tree.
// verus-boundary b69fef4ba7b9118326e17abf0cb274396445014418b0725c14b86af468060882 Reads official GitHub blobs by OID under the JSON size bound, recovering transformed text via a bounded raw Git read and checking every object ID.
async fn official_blobs<'a>(
    access: &ProofAccess<'_>,
    source: &str,
    ids: BTreeSet<&'a str>,
) -> Verification<BTreeMap<&'a str, String>> {
    let (slug, id) = github::template_source(github::repository_owner());
    let (owner, name) = slug.split_once('/').ok_or(INVALID)?;
    let mut query = format!(r#"query{{repository(owner:"{owner}",name:"{name}"){{fullDatabaseId "#);
    for oid in &ids {
        query.push_str(&format!(
            r#"b{oid}:object(oid:"{oid}"){{...on Blob{{oid text isTruncated}}}} "#
        ));
    }
    query.push_str("}}");
    let response: Value = graphql(
        access
            .request(Method::POST, "graphql")
            .json(&json!({"query":query})),
        "officialTemplateBlobs",
        |body: &Value| {
            body.get("errors")
                .map(|errors| errors.as_array().map_or(&[][..], Vec::as_slice))
        },
        INVALID,
    )
    .await?;
    let repo = &response["data"]["repository"];
    if repo["fullDatabaseId"]
        .as_str()
        .and_then(|value| value.parse::<u64>().ok())
        != Some(id)
    {
        return Err(INVALID);
    }
    let mut result = BTreeMap::new();
    let mut remaining_reads = 4;
    let mut remaining_bytes = MAX_JSON;
    for oid in ids {
        let blob = &repo[format!("b{oid}")];
        if blob["oid"] != oid || blob["isTruncated"] != false {
            return Err(INVALID);
        }
        let text = blob["text"].as_str().ok_or(INVALID)?;
        let exact = if git_blob_oid(text.as_bytes()) == oid {
            text.to_owned()
        } else {
            // GraphQL text may differ from Git bytes even without truncation.
            // Never create a tree from the transformed representation.
            remaining_reads = policy::spend_official_request(remaining_reads)
                .ok_or(OFFICIAL_REQUEST_LIMIT_EXCEEDED)?;
            let response = provider_response(
                access.raw(&format!("{source}/git/blobs/{oid}")),
                StatusCode::OK,
                INVALID,
            )
            .await?;
            let raw = bounded(response, remaining_bytes).await?;
            if git_blob_oid(&raw) != oid {
                return Err(INVALID);
            }
            remaining_bytes -= raw.len();
            String::from_utf8(raw).map_err(|_| INVALID)?
        };
        result.insert(oid, exact);
    }
    Ok(result)
}

#[derive(Debug, PartialEq)]
pub(super) enum Plan {
    Current,
    Available,
    Commit(String),
}

// verus-boundary a5d3bf11d779fcd94579d2b96227a3ec8e21e6297965d56ace768d64787fb203 Projects fixed Git objects and only with an installation verifies the written tree before creating one single-parent commit.
pub(super) async fn prepare(
    access: &ProofAccess<'_>,
    installation: Option<&str>,
    target: (&str, &str),
    slug: &str,
    base: &str,
    requested: &str,
) -> Verification<Plan> {
    if !sha(base) || base.len() != 40 {
        return Err(INVALID);
    }
    let pin = official_pin(access, requested).await?;
    let topic = format!("repos/{slug}");
    let source = format!("repositories/{}", pin.id);
    let commit: Value =
        json(access.request(Method::GET, &format!("{topic}/git/commits/{base}"))).await?;
    if commit["sha"] != base {
        return Err(INVALID);
    }
    let root = commit["tree"]["sha"]
        .as_str()
        .filter(|s| sha(s))
        .ok_or(INVALID)?;
    let (before, official, original) = tokio::try_join!(
        read_tree(access, &topic, root),
        read_tree(access, &source, &pin.tree_sha),
        super::raw_file(access, &topic, TARGET_REGISTRY, base),
    )?;
    let (old, release) = (required_entries(&before)?, required_entries(&official)?);
    if git_blob_oid(&original) != old[TARGET_REGISTRY].oid {
        return Err(INVALID);
    }
    let mut files = BTreeMap::new();
    for (&path, entry) in &release {
        if entry.kind == "tree"
            || owns(path)
            || (!REQUIRED.contains(&path) && old.get(path) == Some(entry))
        {
            continue;
        }
        if entry.kind != "blob" || !matches!(entry.mode, "100644" | "100755" | "120000") {
            return Err(INVALID);
        }
        files.insert(path, entry);
    }
    if files.len() > 100 {
        return Err(OFFICIAL_REQUEST_LIMIT_EXCEEDED);
    }
    let blobs = official_blobs(
        access,
        &source,
        files.values().map(|entry| entry.oid).collect(),
    )
    .await?;
    let bytes = |path: &str| blobs[release[path].oid].as_bytes();
    let projected = project(
        slug,
        bytes(TARGET_REGISTRY),
        &original,
        bytes(FILEMAP),
        None,
    )?;
    let entry = &projected.registry["targets"][target.0];
    if !super::paper_policy(projected.checker)
        .and_then(|p| p.migration)
        .is_some_and(|next| {
            policy::template_target(
                entry["state"] == "ready",
                entry["target_digest"] == target.1,
                next,
            )
        })
    {
        return Err(INVALID);
    }
    check_workflows(
        projected.checker,
        bytes(PROOF_WORKFLOW),
        bytes(PUBLISH_WORKFLOW),
    )?;
    let registry = if projected.registry_changed {
        serde_json::to_string_pretty(&projected.registry).map_err(|_| INVALID)? + "\n"
    } else {
        String::from_utf8(original).map_err(|_| INVALID)?
    };
    let registry_oid = git_blob_oid(registry.as_bytes());
    let filemap_oid = git_blob_oid(projected.filemap.as_bytes());
    let mut changes = Vec::new();
    let mut total = 0;
    for (path, entry) in files {
        let (oid, content) = match path {
            TARGET_REGISTRY => (registry_oid.as_str(), &registry),
            FILEMAP => (filemap_oid.as_str(), &projected.filemap),
            _ => (entry.oid, &blobs[entry.oid]),
        };
        if old
            .get(path)
            .is_some_and(|old| old.mode == entry.mode && old.oid == oid)
        {
            continue;
        }
        if !policy::chunk_fits(total, content.len(), MAX_JSON) {
            return Err("github_response_too_large");
        }
        total += content.len();
        changes.push(json!({"path":path,"mode":entry.mode,"type":"blob","content":content}));
    }
    if changes.is_empty() {
        return Ok(Plan::Current);
    }
    let Some(installation) = installation else {
        return Ok(Plan::Available);
    };
    let writer = access
        .template_writer(installation)
        .await
        .map_err(|_| "template_write_unavailable")?;
    let mut body = json!({"base_tree":root});
    body["tree"] = Value::Array(changes);
    let create = writer
        .request(Method::POST, &format!("{topic}/git/trees"))
        .json(&body);
    let tree: Value = super::json_body(
        provider_response(create, StatusCode::CREATED, "template_write_unavailable").await?,
    )
    .await?;
    let tree_sha = tree["sha"].as_str().filter(|s| sha(s)).ok_or(INVALID)?;
    let after = read_tree(access, &topic, tree_sha).await?;
    let installed = required_entries(&after)?;
    latest_entries(&old, &installed, &release)?;
    if installed[TARGET_REGISTRY].oid != registry_oid || installed[FILEMAP].oid != filemap_oid {
        return Err(INVALID);
    }
    let create = writer
        .request(Method::POST, &format!("{topic}/git/commits"))
        .json(&json!({
            "message":format!("chore(template): apply official template {requested}"),
            "tree":tree_sha, "parents":[base]
        }));
    let created: Value = super::json_body(
        provider_response(create, StatusCode::CREATED, "template_write_unavailable").await?,
    )
    .await?;
    if created["tree"]["sha"] != tree_sha
        || !matches!(created["parents"].as_array().map(Vec::as_slice), Some([parent]) if parent["sha"] == base)
    {
        return Err(INVALID);
    }
    let head = created["sha"]
        .as_str()
        .filter(|s| s.len() == 40 && sha(s) && *s != base)
        .ok_or(INVALID)?;
    Ok(Plan::Commit(head.to_owned()))
}

#[cfg(test)]
mod preparation_tests {
    use super::*;
    use crate::provisioning::{
        tests::github_at, POLYMORPHIC_PAPER_CHECKER, PUBLICATION_CHECKER, SOLUTION_PAPER_CHECKER,
    };
    use axum::{body::Bytes, http::Uri, response::IntoResponse, Json, Router};
    use std::sync::{Arc, Mutex};

    const TOPIC: &str = "lean4human/topic";
    const PIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OFFICIAL: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const BASE: &str = "cccccccccccccccccccccccccccccccccccccccc";
    const ORIGINAL: &str = "dddddddddddddddddddddddddddddddddddddddd";
    const TREE: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    const HEAD: &str = "ffffffffffffffffffffffffffffffffffffffff";
    const PROOF: &str = include_str!("../../tests/fixtures/mathesis/solution-paper-proof.yml");
    const PUBLISH: &str = include_str!("../../tests/fixtures/mathesis/solution-paper-publish.yml");

    fn polymorphic_workflows() -> (String, String) {
        (
            PROOF.replace(SOLUTION_PAPER_CHECKER, POLYMORPHIC_PAPER_CHECKER),
            PUBLISH.replace(SOLUTION_PAPER_CHECKER, POLYMORPHIC_PAPER_CHECKER),
        )
    }

    #[test]
    fn paper_workflows_must_both_match_the_registered_revision() {
        let (proof, publish) = polymorphic_workflows();
        let old = SOLUTION_PAPER_CHECKER;
        let new = POLYMORPHIC_PAPER_CHECKER;
        for pin in [old, new, "unknown"] {
            for (proof_pin, proof) in [(old, PROOF), (new, proof.as_str())] {
                for (publish_pin, publish) in [(old, PUBLISH), (new, publish.as_str())] {
                    assert_eq!(
                        check_workflows(pin, proof.as_bytes(), publish.as_bytes()).is_ok(),
                        pin == proof_pin && pin == publish_pin,
                        "{pin} {proof_pin} {publish_pin}"
                    );
                }
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Update,
        PreviousPaper,
        Current,
        Environment,
        Downgrade,
        UnknownField,
        WrongWorkflow,
        WrongPin,
        Truncated,
        ReadError,
        CorruptRaw,
        TooManyFiles,
        WriteError,
        CommitError,
        Mixed,
        WrongMap,
        TwoParents,
    }

    #[tokio::test]
    async fn prepare_only_returns_a_verified_single_parent_and_never_writes_if_current() {
        use Case::*;
        let (proof, publish) = polymorphic_workflows();
        for case in [
            Update,
            PreviousPaper,
            Current,
            Environment,
            Downgrade,
            UnknownField,
            WrongWorkflow,
            WrongPin,
            Truncated,
            ReadError,
            CorruptRaw,
            TooManyFiles,
            WriteError,
            CommitError,
            Mixed,
            WrongMap,
            TwoParents,
        ] {
            let sample: Value = serde_json::from_str(include_str!(
                "../../tests/fixtures/mathesis/template-contract.json"
            ))
            .unwrap();
            let mut official = sample["registry"].clone();
            let mut original = official.clone();
            original["repository"] = json!(TOPIC);
            original["targets"] = json!({"frozen":{"target_digest":"unchanged","state":"ready"}});
            if case == PreviousPaper {
                original["harness_revision"] = json!(SOLUTION_PAPER_CHECKER);
            } else if case != Current {
                original["harness_revision"] = json!(PUBLICATION_CHECKER);
            }
            if case == Environment {
                original["environment"]["lean_toolchain"] = json!("leanprover/lean4:v4.34.0");
            }
            let (proof, publish) = match case {
                Downgrade => {
                    official["harness_revision"] = json!(PUBLICATION_CHECKER);
                    (
                        include_str!("../../tests/fixtures/mathesis/publication-paper-proof.yml"),
                        include_str!("../../tests/fixtures/mathesis/publication-paper-publish.yml"),
                    )
                }
                UnknownField => {
                    official["extension"] = json!(true);
                    (proof.as_str(), publish.as_str())
                }
                WrongWorkflow => ("modified", publish.as_str()),
                _ => (proof.as_str(), publish.as_str()),
            };
            let source_map = "lean/proofs/proposition/Solution.lean";
            let installed_map = "lean/proofs/frozen/Solution.lean";
            let blob = |path: &str, mode: &str, text: &str| {
                json!({
                    "path":path,"type":"blob","mode":mode,"sha":git_blob_oid(text.as_bytes()), "size":text.len()
                })
            };
            let mut files = vec![
                (TARGET_REGISTRY.to_string(), official.to_string()),
                (FILEMAP.to_string(), source_map.to_string()),
                (PROOF_WORKFLOW.to_string(), proof.to_string()),
                (PUBLISH_WORKFLOW.to_string(), publish.to_string()),
            ];
            let count = if case == TooManyFiles { 97 } else { 47 };
            files.extend((0..count).map(|i| {
                // Comparable to the larger original topic's 1.32 MB update.
                let padding = if case == Update && i > 0 { 28_000 } else { 0 };
                (
                    format!("tools/{i}"),
                    format!("#!tool {i}{}", "x".repeat(padding)),
                )
            }));
            let mut template = Vec::new();
            let mut before = vec![
                blob("paper/note.tex", "100644", "manuscript"),
                blob("extra", "120000", "link"),
            ];
            let mut response = json!({"fullDatabaseId":"1479728351"});
            for (path, text) in &files {
                let mode = if path.starts_with("tools/") {
                    "100755"
                } else {
                    "100644"
                };
                template.push(blob(path, mode, text));
                let old = match path.as_str() {
                    TARGET_REGISTRY => original.to_string(),
                    FILEMAP if case == Current => installed_map.to_owned(),
                    _ if case == Current => text.clone(),
                    _ => "old".into(),
                };
                if path != "tools/1" || case == Current {
                    before.push(blob(path, mode, &old));
                }
                let oid = git_blob_oid(text.as_bytes());
                response[format!("b{oid}")] = json!({"oid":oid,"isTruncated":false,
                    "text":if path=="tools/0" { "altered" } else { text }});
            }
            template.push(blob("paper/note.tex", "100644", "example"));
            let saved = Arc::new(Mutex::new((before, Vec::<String>::new())));
            let server_state = saved.clone();
            let provider = Router::new().fallback(move |method:Method, uri:Uri, body:Bytes| {
                let state = server_state.clone();
                let original = original.clone();
                let response = response.clone();
                let template = template.clone();
                async move {
                    let path = uri.path();
                    let body:Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let mut state = state.lock().unwrap();
                    state.1.push(format!("{method} {path}"));
                    let created = |v| (StatusCode::CREATED, Json(v)).into_response();
                    let value = match path {
                        "/app/installations/20/access_tokens" => return created(json!({"token":"fixture"})),
                        "/repos/the-omega-institute/lean4human-prover-template" =>
                            json!({"id":1479728351, "full_name":SOURCE, "private":false, "default_branch":"main",
                                "is_template":true, "owner":{"id":1,"login":"the-omega-institute"}}),
                        "/repositories/1479728351/commits/refs%2Fheads%2Fmain" =>
                            json!({"sha":PIN,"parents":[],"commit":{"tree":{"sha":OFFICIAL}}}),
                        p if p == format!("/repositories/1479728351/git/trees/{OFFICIAL}") =>
                            json!({"sha":OFFICIAL,"truncated":case==Truncated,"tree":template}),
                        p if p == format!("/repos/{TOPIC}/git/commits/{BASE}") =>
                            json!({"sha":BASE,"tree":{"sha":ORIGINAL}}),
                        p if p == format!("/repos/{TOPIC}/git/trees/{ORIGINAL}") =>
                            json!({"sha":ORIGINAL,"truncated":false,"tree":state.0}),
                        "/repos/lean4human/topic/contents/lean/targets.json" => {
                            assert_eq!(uri.query(),Some(format!("ref={BASE}").as_str()));
                            return original.to_string().into_response();
                        }
                        "/graphql" if case==ReadError => json!({"errors":[{"message":"failed"}]}),
                        "/graphql" => {
                            let query = body["query"].as_str().unwrap();
                            assert_eq!(query.matches("object(oid:").count(),if case==Current {4} else {51});
                            json!({"data":{"repository":response}})
                        }
                        p if p == format!("/repositories/1479728351/git/blobs/{}",git_blob_oid(b"#!tool 0")) =>
                            return if case==CorruptRaw { "wrong" } else { "#!tool 0" }.into_response(),
                        "/repos/lean4human/topic/git/trees" => {
                            assert_eq!(body["base_tree"],ORIGINAL);
                            let changes = body["tree"].as_array().unwrap();
                            assert_eq!(changes.len(),51);
                            for file in changes {
                                let path = file["path"].as_str().unwrap();
                                let bytes = file["content"].as_str().unwrap();
                                if path==TARGET_REGISTRY {
                                    let mut expected = original.clone();
                                    expected["harness_revision"]=json!(POLYMORPHIC_PAPER_CHECKER);
                                    assert_eq!(serde_json::from_str::<Value>(bytes).unwrap(),expected);
                                }
                                if path==FILEMAP { assert_eq!(bytes,installed_map); }
                                if path=="tools/0" { assert_eq!(bytes,"#!tool 0"); }
                                let changed=blob(path,file["mode"].as_str().unwrap(),bytes);
                                if let Some(row) = state.0.iter_mut().find(|row| row["path"] == path) {
                                    *row=changed;
                                } else {
                                    state.0.push(changed);
                                }
                            }
                            if case==WriteError { return StatusCode::BAD_GATEWAY.into_response(); }
                            return created(json!({"sha":TREE}));
                        }
                        p if p == format!("/repos/{TOPIC}/git/trees/{TREE}") => {
                            if case==Mixed { state.0[0]["mode"]=json!("100755"); }
                            if case==WrongMap { state.0[3]["sha"]=json!(BASE); }
                            json!({"sha":TREE,"truncated":false,"tree":state.0})
                        }
                        "/repos/lean4human/topic/git/commits" => {
                            assert_eq!(body["parents"],json!([BASE]));
                            assert_eq!(body["tree"],TREE);
                            if case==CommitError { return StatusCode::BAD_GATEWAY.into_response(); }
                            let mut parents = vec![json!({"sha":BASE})];
                            if case==TwoParents { parents.push(json!({"sha":HEAD})); }
                            return created(json!({"sha":HEAD,"parents":parents,"tree":{"sha":TREE}}));
                        }
                        _ => panic!("unexpected {method} {uri}"),
                    };
                    Json(value).into_response()
                }
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let github = github_at(
                format!("http://{}/", listener.local_addr().unwrap())
                    .parse()
                    .unwrap(),
            );
            let server = tokio::spawn(async move { axum::serve(listener, provider).await });
            let access = github.proof_access("20", 42).await.unwrap();
            let revision = if case == WrongPin { HEAD } else { PIN };
            let result = prepare(
                &access,
                Some("20"),
                ("frozen", "unchanged"),
                TOPIC,
                BASE,
                revision,
            )
            .await;
            server.abort();
            let _ = server.await;
            let state = saved.lock().unwrap();
            let calls = &state.1;
            match case {
                Update | PreviousPaper => {
                    assert_eq!(result, Ok(Plan::Commit(HEAD.into())), "{calls:?}")
                }
                Current => assert_eq!(result, Ok(Plan::Current), "{calls:?}"),
                WrongPin => assert_eq!(result, Err("official_template_revision_changed")),
                TooManyFiles => assert_eq!(result, Err(OFFICIAL_REQUEST_LIMIT_EXCEEDED)),
                WriteError | CommitError => {
                    assert_eq!(result, Err("github_temporarily_unavailable"))
                }
                _ => assert_eq!(result, Err(INVALID), "{case:?}: {calls:?}"),
            }
            let writes = calls
                .iter()
                .filter(|call| call.starts_with("POST /repos/"))
                .count();
            assert_eq!(
                writes,
                match case {
                    Update | PreviousPaper | TwoParents | CommitError => 2,
                    Mixed | WrongMap | WriteError => 1,
                    _ => 0,
                },
                "{case:?}"
            );
            if writes == 0 {
                assert_eq!(
                    calls
                        .iter()
                        .filter(|c| c.ends_with("/access_tokens"))
                        .count(),
                    1,
                    "{case:?} must never request a writer"
                );
            }
            assert!(calls.len() <= 13, "{calls:?}");
        }
    }
}
