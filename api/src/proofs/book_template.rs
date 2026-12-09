//! Admit the managed engineering update from the official prover template.
use super::policy;
use super::{
    graphql, json, sha, ProofAccess, Verification, ORIGINAL_EVENT_CHECKER, PROOF_WORKFLOW,
    PUBLISH_WORKFLOW,
};
use reqwest::Method;
use serde_json::Value;
use std::collections::BTreeMap;

const INVALID: &str = "invalid_managed_template_update";
const MANIFEST: &str = "template-manifest.json";
const WORKFLOW_VERIFIER: &str = "lean/engineering/paper_workflows.py";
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

// The topic's installed manifests name the input and output even for two
// releases that share a version number. Follow only actual default-branch
// snapshots. Each page continues from an immutable first parent.
// verus-boundary f169b0f613a8553e5d437cf98f08c45032027ea4cccf0067258274742ad9f386 Follows GitHub GraphQL first-parent pages and compares the installed manifest blob IDs to official release trees.
pub(super) async fn revisions(
    access: &ProofAccess<'_>,
    base: &Value,
    head: &Value,
) -> Verification<(String, String)> {
    let object = |tree| -> Verification<String> {
        entries(tree)?
            .get(MANIFEST)
            .filter(|entry| entry.kind == "blob" && entry.mode == "100644")
            .map(|entry| entry.oid.to_owned())
            .ok_or(INVALID)
    };
    let before = object(base)?;
    let after = object(head)?;
    let fields = r#"oid file(path:"template-manifest.json"){object{oid}}"#;
    let mut page = "oid".to_owned();
    for _ in 0..8 {
        page = format!("{fields} parents(first:1){{nodes{{{page}}}}}");
    }
    let query = format!("query($rev:String!){{repository(owner:\"the-omega-institute\",name:\"lean4human-prover-template\"){{object(expression:$rev){{... on Commit{{{page}}}}}}}}}");
    let mut revision = "refs/heads/main".to_owned();
    let mut release = None;
    loop {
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
        while let Some(parents) = commit.get("parents") {
            let oid = commit["oid"].as_str().filter(|s| sha(s)).ok_or(INVALID)?;
            let manifest = commit["file"]["object"]["oid"].as_str();
            if manifest == Some(before.as_str()) {
                let after_oid = if before == after {
                    oid.to_owned()
                } else {
                    release.ok_or(INVALID)?
                };
                return Ok((oid.to_owned(), after_oid));
            }
            if release.is_none() && manifest == Some(after.as_str()) {
                release = Some(oid.to_owned());
            }
            commit = parents["nodes"].get(0).ok_or(INVALID)?;
        }
        let next = commit["oid"].as_str().filter(|s| sha(s)).ok_or(INVALID)?;
        if next == revision {
            return Err(INVALID);
        }
        revision = next.to_owned();
    }
}

// verus-boundary 599dcf603fa51aee22f781be06fbd94b1597d5c376a5b4d9b5f5ed5256cf4930 Parses both managed JSON manifests and passes each normalized file change to manifest_entry.
pub(super) fn manifest_delta(original: &[u8], candidate: &[u8]) -> Verification<(String, String)> {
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
    if old.keys().chain(new.keys()).any(|path| {
        !policy::manifest_entry(
            old.get(path) == new.get(path),
            MANAGED.contains(&path.as_str()),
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

// verus-boundary 999ac1a04eebbef07e8f12d2c0a00117990fe7d9223f534fd793c9f04efbd79e Reads the four GitHub trees and evaluates managed_file and managed_release against their blob, mode, workflow and release facts.
pub(super) fn verify(
    checker: &str,
    topic_base: &Value,
    candidate: &Value,
    template_base: &Value,
    template_release: &Value,
) -> Verification<()> {
    if checker != ORIGINAL_EVENT_CHECKER {
        return Err(INVALID);
    }
    let base = entries(topic_base)?;
    let head = entries(candidate)?;
    let before = entries(template_base)?;
    let release = entries(template_release)?;

    // This release updates existing files. Compare the complete topic trees so the
    // GitHub compare endpoint's 300-file limit cannot hide a mixed contribution.
    if base.keys().ne(head.keys()) {
        return Err(INVALID);
    }
    let mut changed = false;
    for (path, original) in &base {
        let updated = &head[path];
        if original == updated {
            continue;
        }
        if original.kind == "tree" && updated.kind == "tree" && original.mode == updated.mode {
            continue;
        }
        // Topics upgraded to the new fork workflow can still carry its previous
        // verifier. Bind its replacement to the release and both installed workflows.
        let verifier = *path == WORKFLOW_VERIFIER;
        let source_matches = if verifier {
            [PROOF_WORKFLOW, PUBLISH_WORKFLOW].iter().all(|workflow| {
                head.get(workflow).is_some_and(|entry| {
                    entry.kind == "blob"
                        && entry.mode == "100644"
                        && release.get(workflow) == Some(entry)
                })
            }) && updated.mode == "100644"
        } else {
            MANAGED.contains(path) && before.get(path) == Some(original)
        };
        if !policy::managed_file(
            source_matches,
            original.kind == "blob",
            updated.kind == "blob",
            original.mode == updated.mode,
            matches!(updated.mode, "100644" | "100755"),
            release.get(path) == Some(updated),
        ) {
            return Err(INVALID);
        }
        changed = true;
    }
    // A partially applied template release would register CI files the topic does not run.
    if !policy::managed_release(
        changed,
        MANAGED.iter().all(|path| {
            before.get(path) == release.get(path)
                || (release.contains_key(path) && head.get(path) == release.get(path))
        }),
    ) {
        return Err(INVALID);
    }
    Ok(())
}
