#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
//! Release decisions over facts supplied by Git, the Actions API and staging.
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == ((bytes.len() == 40 || bytes.len() == 64) &&
    forall|i:int| 0 <= i < bytes.len() ==> (48 <= #[trigger] bytes@[i] <= 57 || 97 <= bytes@[i] <= 102))))]
pub fn git_oid(bytes: &[u8]) -> bool {
    if bytes.len() != 40 && bytes.len() != 64 {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(invariant
        i <= bytes.len(), bytes.len() == 40 || bytes.len() == 64,
        forall|j:int| 0 <= j < i ==> (48 <= #[trigger] bytes@[j] <= 57 || 97 <= bytes@[j] <= 102),
        decreases bytes.len() - i))]
    while i < bytes.len() {
        if !((48..=57).contains(&bytes[i]) || (97..=102).contains(&bytes[i])) {
            return false;
        }
        i += 1;
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub enum Destination {
    ProductionPr,
    Manual,
    Checks,
    Staging,
    Production,
    Invalid,
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    push && integration_branch ==> (r is Checks),
    !(push && integration_branch) ==> ((r is ProductionPr) == (main_pr && configured)),
    !(push && integration_branch) && !(main_pr && configured) ==> (
        !(push && configured || dispatch && same_app && scoped_org) ==> (
            (r is Manual) == dispatch && (r is Checks) == !dispatch)),
    !(push && integration_branch) && !(main_pr && configured) && (push && configured || dispatch && same_app && scoped_org) ==> (
        (r is Staging) == (complete && dev_branch && (push || stage_org)) &&
        (r is Production) == (complete && !(dev_branch && (push || stage_org)) && main_branch && (push || prod_org)) &&
        (r is Invalid) == (!complete || (!(dev_branch && (push || stage_org)) && !(main_branch && (push || prod_org)))))
))]
pub fn destination(
    main_pr: bool,
    push: bool,
    dispatch: bool,
    configured: bool,
    same_app: bool,
    scoped_org: bool,
    complete: bool,
    integration_branch: bool,
    dev_branch: bool,
    main_branch: bool,
    stage_org: bool,
    prod_org: bool,
) -> Destination {
    use Destination::*;
    if push && integration_branch {
        Checks
    } else if main_pr && configured {
        ProductionPr
    } else if !(push && configured || dispatch && same_app && scoped_org) {
        if dispatch {
            Manual
        } else {
            Checks
        }
    } else if !complete {
        Invalid
    } else if dev_branch && (push || stage_org) {
        Staging
    } else if main_branch && (push || prod_org) {
        Production
    } else {
        Invalid
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub enum ReleaseMode {
    Batch,
    Single,
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    (r matches Some(ReleaseMode::Batch)) == (main && base_repo && head_repo && revisions && batch),
    (r matches Some(ReleaseMode::Single)) == (main && base_repo && head_repo && revisions && !batch && hotfix),
    r.is_none() == (!(main && base_repo && head_repo && revisions) || (!batch && !hotfix))
))]
pub fn release_mode(
    main: bool,
    base_repo: bool,
    head_repo: bool,
    revisions: bool,
    batch: bool,
    hotfix: bool,
) -> Option<ReleaseMode> {
    if !main || !base_repo || !head_repo || !revisions {
        None
    } else if batch {
        Some(ReleaseMode::Batch)
    } else if hotfix {
        Some(ReleaseMode::Single)
    } else {
        None
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (merged && candidate && repository && main)))]
pub fn merged_candidate(merged: bool, candidate: bool, repository: bool, main: bool) -> bool {
    merged && candidate && repository && main
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (receipt && live && dev)))]
pub fn staging_artifact(receipt: bool, live: bool, dev: bool) -> bool {
    receipt && live && dev
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok ==
    (id && sha && repository && workflow && (push || dispatch) && dev && completed && success)))]
pub fn staging_run(
    id: bool,
    sha: bool,
    repository: bool,
    workflow: bool,
    push: bool,
    dispatch: bool,
    dev: bool,
    completed: bool,
    success: bool,
) -> bool {
    id && sha && repository && workflow && (push || dispatch) && dev && completed && success
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (equal_tree || ancestor && !web && !api && !spec)))]
pub fn release_inputs_match(
    equal_tree: bool,
    ancestor: bool,
    web: bool,
    api: bool,
    spec: bool,
) -> bool {
    equal_tree || ancestor && !web && !api && !spec
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (exit == 0 && same_tree)))]
pub fn includes_hotfix(exit: i32, same_tree: bool) -> bool {
    exit == 0 && same_tree
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok ==
    (repository && run && attempt && sha && tree && prod && stage && distinct)))]
pub fn receipt_identity(
    repository: bool,
    run: bool,
    attempt: bool,
    sha: bool,
    tree: bool,
    prod: bool,
    stage: bool,
    distinct: bool,
) -> bool {
    repository && run && attempt && sha && tree && prod && stage && distinct
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (array && (null_cursor || string_cursor))))]
pub fn public_threads(array: bool, null_cursor: bool, string_cursor: bool) -> bool {
    array && (null_cursor || string_cursor)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (https && origin_only)))]
pub fn staging_origin(https: bool, origin_only: bool) -> bool {
    https && origin_only
}

/// A captured source commit identifies the batch. A single release checks the staged delta separately.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == ((mode is Single) || frozen_head)))]
pub fn eligible_source(mode: ReleaseMode, frozen_head: bool) -> bool {
    matches!(mode, ReleaseMode::Single) || frozen_head
}

/// The first parent supplies the comparison base. The event identifies the second parent.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (base_oid && event_head)))]
pub fn pr_merge_parents(base_oid: bool, event_head: bool) -> bool {
    base_oid && event_head
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (name && layout && theme && namespace)))]
pub fn staging_config(name: bool, layout: bool, theme: bool, namespace: bool) -> bool {
    name && layout && theme && namespace
}
