//! Admit the managed engineering update from the official prover template.
use super::{sha, Verification, ORIGINAL_EVENT_CHECKER};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) const BEFORE: &str = "3cf80e7bfc990570f067e9d801b69caa2633dd6a";
pub(super) const RELEASE: &str = "505f5af4d5c6f373a805823ed5472d852ace9469";
const INVALID: &str = "invalid_managed_template_update";

pub(super) const MANAGED: &[&str] = &[
    ".github/workflows/ci.yml",
    "tools/ci/plan.py",
    "tools/tests/test_ci_transport.py",
    "template-manifest.json",
];

#[derive(PartialEq, Eq)]
struct Entry<'a> {
    kind: &'a str,
    mode: &'a str,
    oid: &'a str,
}

type Entries<'a> = BTreeMap<&'a str, Entry<'a>>;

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
        if !MANAGED.contains(path)
            || original.kind != "blob"
            || updated.kind != "blob"
            || original.mode != updated.mode
            || !matches!(updated.mode, "100644" | "100755")
            || before.get(path) != Some(original)
            || release.get(path) != Some(updated)
        {
            return Err(INVALID);
        }
        changed = true;
    }
    // A partially applied template release would register CI files the topic does not run.
    if !changed
        || !MANAGED
            .iter()
            .all(|path| head.contains_key(path) && head.get(path) == release.get(path))
    {
        return Err(INVALID);
    }
    Ok(())
}
