//! Permission to revise, withdraw or return a frozen inventory.
//! Authentication, source digest matching and MongoDB compare-and-set are caller obligations.
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Clone, Copy)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Phase {
    Pending,
    Adjudicating,
    ChangesRequested,
    Blocked,
    Returned,
    Withdrawn,
    Verified,
    Materializing,
    Completed,
    Other,
}

/// These are the live candidates that can be retired by a rival's decision.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (phase is Pending || phase is Adjudicating || phase is ChangesRequested)
))]
pub(crate) fn archive_candidate(phase: Phase) -> bool {
    matches!(
        phase,
        Phase::Pending | Phase::Adjudicating | Phase::ChangesRequested
    )
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == ((versioned && (phase is Pending || phase is Adjudicating ||
                         phase is ChangesRequested || phase is Blocked)) ||
          (owner && (phase is ChangesRequested || phase is Blocked ||
                     phase is Returned || phase is Withdrawn))),
))]
pub(crate) fn may_revise(phase: Phase, versioned: bool, owner: bool) -> bool {
    match phase {
        Phase::Pending | Phase::Adjudicating => versioned,
        Phase::ChangesRequested | Phase::Blocked => versioned || owner,
        Phase::Returned | Phase::Withdrawn => owner,
        _ => false,
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum RevisionSlot {
    Continue,
    New,
    Closed,
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    (r is Closed) == (selected && active),
    (r is New) == (selected && !active),
    (r is Continue) == !selected,
))]
pub(crate) fn revision_slot(selected: bool, active: bool) -> RevisionSlot {
    match (selected, active) {
        (true, true) => RevisionSlot::Closed,
        (true, false) => RevisionSlot::New,
        (false, _) => RevisionSlot::Continue,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (!selecting && (phase is Pending || phase is Adjudicating ||
                         (phase is Verified && !versioned))),
))]
pub(crate) fn withdrawable(phase: Phase, versioned: bool, selecting: bool) -> bool {
    !selecting
        && (matches!(phase, Phase::Pending | Phase::Adjudicating)
            || (matches!(phase, Phase::Verified) && !versioned))
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Moderation {
    Return,
    Pause,
    Replay,
    Reject,
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    (r is Pause) == (phase is Materializing && !pause_requested),
    (r is Replay) == ((phase is Returned || (phase is Materializing && pause_requested)) && same_reason),
    (r is Return) == (phase is Pending || phase is Adjudicating || phase is ChangesRequested ||
                       phase is Blocked || phase is Verified || phase is Completed),
    (r is Reject) == (phase is Other || phase is Withdrawn ||
                       ((phase is Returned || (phase is Materializing && pause_requested)) && !same_reason)),
))]
pub(crate) fn moderation(phase: Phase, pause_requested: bool, same_reason: bool) -> Moderation {
    match phase {
        Phase::Materializing if !pause_requested => Moderation::Pause,
        Phase::Materializing | Phase::Returned => {
            if same_reason {
                Moderation::Replay
            } else {
                Moderation::Reject
            }
        }
        Phase::Pending
        | Phase::Adjudicating
        | Phase::ChangesRequested
        | Phase::Blocked
        | Phase::Verified
        | Phase::Completed => Moderation::Return,
        _ => Moderation::Reject,
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Cause {
    Quality,
    Abuse,
    Other,
}

#[derive(Clone, Copy)]
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Restriction {
    Downgrade,
    Ban,
    Other,
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    (r == Some(1i32)) == ((cause is Quality || cause is Abuse) && restriction is Downgrade),
    (r == Some(2i32)) == (cause is Abuse && restriction is Ban),
    r is Some ==> (r == Some(1i32) || r == Some(2i32)),
))]
pub(crate) fn sanction(cause: Cause, restriction: Restriction) -> Option<i32> {
    match (cause, restriction) {
        (Cause::Quality | Cause::Abuse, Restriction::Downgrade) => Some(1),
        (Cause::Abuse, Restriction::Ban) => Some(2),
        _ => None,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (cause is Quality && restriction is Downgrade && target_is_report && 2 <= count <= 16),
))]
pub(crate) fn quality_evidence_scope(
    cause: Cause,
    restriction: Restriction,
    target_is_report: bool,
    count: usize,
) -> bool {
    matches!(
        (cause, restriction),
        (Cause::Quality, Restriction::Downgrade)
    ) && target_is_report
        && (2..=16).contains(&count)
}

/// The counts are distinct values from the resolved, stored reports. The caller
/// resolves every reference and counts only scientific reports from the target account.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (has_target && eligible == count && distinct_papers == count &&
        distinct_sources == count && distinct_reports == count),
))]
pub(crate) fn quality_evidence_complete(
    count: usize,
    has_target: bool,
    eligible: usize,
    distinct_papers: usize,
    distinct_sources: usize,
    distinct_reports: usize,
) -> bool {
    has_target
        && eligible == count
        && distinct_papers == count
        && distinct_sources == count
        && distinct_reports == count
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (same_account && !material_only && digest_matches && valid_locator && valid_finding),
))]
pub(crate) fn quality_evidence_item(
    same_account: bool,
    material_only: bool,
    digest_matches: bool,
    valid_locator: bool,
    valid_finding: bool,
) -> bool {
    same_account && !material_only && digest_matches && valid_locator && valid_finding
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Appeal {
    Restored,
    Upheld,
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    (r.0 is Restored) == restore,
    (r.0 is Upheld) == !restore,
    r.1 == (r.0 is Upheld),
))]
pub(crate) fn resolve_appeal(restore: bool) -> (Appeal, bool) {
    if restore {
        (Appeal::Restored, false)
    } else {
        (Appeal::Upheld, true)
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) struct NewReview {
    pub threshold: i32,
    pub approvals: i32,
    pub objections: i32,
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r is Some <==> threshold >= 1,
    r matches Some(s) ==> s.threshold == threshold && 0 == s.approvals &&
        0 == s.objections && s.approvals < s.threshold,
))]
pub(crate) fn new_review(threshold: i32) -> Option<NewReview> {
    if threshold > 0 {
        Some(NewReview {
            threshold,
            approvals: 0,
            objections: 0,
        })
    } else {
        None
    }
}
