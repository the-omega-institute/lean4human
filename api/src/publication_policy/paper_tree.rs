//! Limits and decisions for private paper revisions.
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (requested && !paused),
))]
pub(crate) fn tree_access(paused: bool, requested: bool) -> bool {
    requested && !paused
}

/// The default list retains history. Exact round lookup is meaningful only
/// after resolving the current revision, independently of any page cursor.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result == Some(false) <==> view.is_none() && !round,
    result == Some(true) <==> view == Some(true) && returned && !(round && cursor),
    result.is_none() <==> (view.is_none() && round) || view == Some(false) ||
        (view == Some(true) && (!returned || (round && cursor))),
))]
pub(crate) fn revision_view(
    view: Option<bool>,
    returned: bool,
    round: bool,
    cursor: bool,
) -> Option<bool> {
    match view {
        None if !round => Some(false),
        Some(true) if returned && !(round && cursor) => Some(true),
        _ => None,
    }
}

/// Only a draft may legitimately have no review seal.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result == Some(false) <==> !frozen,
    result == Some(true) <==> frozen && sealed,
    result.is_none() <==> frozen && !sealed,
))]
pub(crate) fn receipt(frozen: bool, sealed: bool) -> Option<bool> {
    if !frozen {
        Some(false)
    } else if sealed {
        Some(true)
    } else {
        None
    }
}

/// A later setting cannot elect a pending child or discard its original quorum.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result.is_some() == (decided && clear && original > 0 && approvals == original && required > 0),
    result == Some(true) <==> decided && clear && original > 0 && approvals == original && 0 < required <= approvals,
))]
pub(crate) fn child_approval(
    decided: bool,
    clear: bool,
    original: i32,
    approvals: i32,
    required: i32,
) -> Option<bool> {
    if !decided || !clear || original <= 0 || approvals != original || required <= 0 {
        return None;
    }
    Some(approvals >= required)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!root && same_round && previous < revision && approval == Some(false)),
))]
pub(crate) fn supplement(
    root: bool,
    same_round: bool,
    previous: i64,
    revision: i64,
    approval: Option<bool>,
) -> bool {
    !root && same_round && previous < revision && approval == Some(false)
}

/// The old report stays on its original round. Only its account exclusion and
/// certified count cross the boundary to a new round, never its earned credit.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result.is_some() == (inherited + local <= usize::MAX && inherited < threshold),
    result matches Some((n, credit)) ==> n == inherited + local && credit == (inherited == 0),
))]
pub(crate) fn prior_support(
    inherited: usize,
    local: usize,
    threshold: usize,
) -> Option<(usize, bool)> {
    if inherited >= threshold {
        return None;
    }
    Some((inherited.checked_add(local)?, inherited == 0))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (major > 0 || minor > 10 || (minor == 10 && patch >= 3)),
))]
pub(crate) fn watcher_reviews_trees(major: u32, minor: u32, patch: u32) -> bool {
    major > 0 || minor > 10 || (minor == 10 && patch >= 3)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (0 < size && size <= 100000000 && revision > 0 && authorized && valid_digest),
))]
pub(crate) fn pdf_upload(size: u64, revision: i64, authorized: bool, valid_digest: bool) -> bool {
    size > 0 && size <= 100_000_000 && revision > 0 && authorized && valid_digest
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!(content && pdf) && (!frozen || content || pdf)),
))]
pub(crate) fn original(content: bool, pdf: bool, frozen: bool) -> bool {
    !(content && pdf) && (!frozen || content || pdf)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (public && same_owner && (matches_source || !has_source)),
))]
pub(crate) fn pdf_edition(
    public: bool,
    same_owner: bool,
    has_source: bool,
    matches_source: bool,
) -> bool {
    public && same_owner && (!has_source || matches_source)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (declared == actual && is_pdf && same_digest),
))]
pub(crate) fn pdf_object(declared: u64, actual: u64, is_pdf: bool, same_digest: bool) -> bool {
    declared == actual && is_pdf && same_digest
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (site != 0 && site == bound && files != 0 && files != site),
))]
pub(crate) fn pdf_organization(site: u128, bound: u128, files: u128) -> bool {
    site != 0 && site == bound && files != 0 && files != site
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (count <= 32768 && bytes <= 33554432),
))]
pub(crate) fn graph_fits(count: i64, bytes: i64) -> bool {
    count <= 32768 && bytes <= 33554432
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (count > 0 && count <= 128),
))]
pub(crate) fn batch_size(count: usize) -> bool {
    count > 0 && count <= 128
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (bytes <= 65536),
))]
pub(crate) fn point_size(bytes: usize) -> bool {
    bytes <= 65536
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (count <= 512 && bytes <= 1048576),
))]
pub(crate) fn leaf_fits(count: usize, bytes: usize) -> bool {
    count <= 512 && bytes <= 1048576
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (first > 0 && first <= last && parent_first <= first && last <= parent_last),
))]
pub(crate) fn in_range(first: u32, last: u32, parent_first: u32, parent_last: u32) -> bool {
    first > 0 && first <= last && parent_first <= first && last <= parent_last
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (start < end && end <= length && character_boundaries && whole_formula),
))]
pub(crate) fn location_span(
    start: usize,
    end: usize,
    length: usize,
    character_boundaries: bool,
    whole_formula: bool,
) -> bool {
    start < end && end <= length && character_boundaries && whole_formula
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (page > 0 && page <= pages && all_rectangles_valid),
))]
pub(crate) fn page_location(page: u64, pages: u64, all_rectangles_valid: bool) -> bool {
    page > 0 && page <= pages && all_rectangles_valid
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (rfc || (arxiv && version > 0)),
))]
pub(crate) fn fixed_edition(rfc: bool, arxiv: bool, version: u32) -> bool {
    rfc || (arxiv && version > 0)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (unique && ready && (receipt || source) && (text || pdf)),
))]
pub(crate) fn show_location(
    unique: bool,
    ready: bool,
    receipt: bool,
    source: bool,
    text: bool,
    pdf: bool,
) -> bool {
    unique && ready && (receipt || source) && (text || pdf)
}

/// Traverse from the designated root only. Accept each node once, then require
/// an exact count so even a disconnected cycle cannot escape validation.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (first_visit && depth <= 32 && fanout <= 256),
))]
pub(crate) fn visit(first_visit: bool, depth: usize, fanout: usize) -> bool {
    first_visit && fanout <= 256 && depth <= 32
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (declared > 0 && declared == visited && declared <= 2048),
))]
pub(crate) fn complete(declared: usize, visited: usize) -> bool {
    declared > 0 && declared <= 2048 && declared == visited
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (text || source || points || children),
))]
pub(crate) fn has_material(text: bool, source: bool, points: bool, children: bool) -> bool {
    text || source || points || children
}

/// A parent reviews the boundaries between children even if its pages match a leaf.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (has_source && child_count == 0),
))]
pub(crate) fn external_leaf(has_source: bool, child_count: usize) -> bool {
    has_source && child_count == 0
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r is Some <==> expected == current && 0 <= current < i64::MAX,
    r matches Some(next) ==> next == current + 1,
))]
pub(crate) fn next_revision(expected: i64, current: i64) -> Option<i64> {
    if expected != current || current < 0 {
        None
    } else {
        current.checked_add(1)
    }
}

/// Public root corrections have their own election. They cannot supplement votes.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (root && public && !supplement),
))]
pub(crate) fn revision_request(root: bool, public: bool, supplement: bool) -> bool {
    root && public && !supplement
}

/// Current visibility includes every pin. The submitter need not own the parent.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (current && same_work && same_url && same_hash && changed && follows_tree),
))]
pub(crate) fn revision_material(
    current: bool,
    same_work: bool,
    same_url: bool,
    same_hash: bool,
    changed: bool,
    follows_tree: bool,
) -> bool {
    current && same_work && same_url && same_hash && changed && follows_tree
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!specified || matches_parent),
))]
pub(crate) fn revision_replay(specified: bool, matches_parent: bool) -> bool {
    !specified || matches_parent
}
