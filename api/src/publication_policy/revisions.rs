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
pub(crate) enum AutoReviewAction {
    Ignore,
    Warn,
    SevenDays,
    ThirtyDays,
    Ban,
}

#[cfg_attr(verus_keep_ghost, verus_spec(action => ensures
    (action is Ignore) == (used || restricted),
    (action is Warn) == (!used && !restricted && !has_warning),
    (action is SevenDays) == (!used && !restricted && has_warning && prior == 0),
    (action is ThirtyDays) == (!used && !restricted && has_warning && prior == 1),
    (action is Ban) == (!used && !restricted && has_warning && prior >= 2),
))]
pub(crate) fn auto_review_action(
    used: bool,
    restricted: bool,
    has_warning: bool,
    prior: usize,
) -> AutoReviewAction {
    match (used || restricted, has_warning, prior) {
        (true, _, _) => AutoReviewAction::Ignore,
        (false, false, _) => AutoReviewAction::Warn,
        (_, _, 0) => AutoReviewAction::SevenDays,
        (_, _, 1) => AutoReviewAction::ThirtyDays,
        _ => AutoReviewAction::Ban,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(deadline => ensures
    deadline is Some <==> now as int + (if long { 2_592_000_000int } else { 604_800_000int }) <= i64::MAX,
    deadline matches Some(at) ==> at as int == now as int + (if long { 2_592_000_000int } else { 604_800_000int }),
))]
pub(crate) fn auto_review_deadline(now: i64, long: bool) -> Option<i64> {
    now.checked_add(if long { 2_592_000_000 } else { 604_800_000 })
}

#[cfg_attr(verus_keep_ghost, verus_spec(effective => ensures
    effective == (active && (until is None || (until matches Some(t) && now < t))),
))]
pub(crate) fn effective_restriction(active: bool, until: Option<i64>, now: i64) -> bool {
    active
        && match until {
            Some(end) => now < end,
            None => true,
        }
}

/// Only observations from after the last effective restriction may count towards
/// a fresh pair. Restoration ends a restriction early, including a permanent one.
#[cfg_attr(verus_keep_ghost, verus_spec(suppressed => ensures
    suppressed == ((until is None || (until matches Some(end) && observed < end)) &&
        (restored is None || (restored matches Some(end) && observed < end))),
))]
pub(crate) fn prior_restriction_suppresses(
    observed: i64,
    until: Option<i64>,
    restored: Option<i64>,
) -> bool {
    effective_restriction(true, until, observed) && effective_restriction(true, restored, observed)
}

#[cfg_attr(verus_keep_ghost, verus_spec(used => ensures used == (same_paper || same_source || same_report)))]
pub(crate) fn repeated_contradiction(
    same_paper: bool,
    same_source: bool,
    same_report: bool,
) -> bool {
    same_paper || same_source || same_report
}

#[cfg(verus_keep_ghost)]
verus! {
    // One entry for each account transition in MongoDB write order. The storage
    // adapter supplies repeat/suppression from immutable identities and times,
    // and restores an individual previously imposed case at most once.
    #[derive(Clone, Copy)]
    enum ReviewTransition {
        Restore,
        Observe { repeated: bool, suppressed: bool },
    }

    fn escalation_history(events: &[ReviewTransition]) -> (state: (usize, usize, bool, bool))
        ensures
            2 * state.1 as int + (if state.2 { 1int } else { 0int }) <= state.0,
            state.3 ==> state.0 >= 6,
    {
        let mut i = 0;
        let mut fresh = 0usize;
        let mut upheld = 0usize;
        let mut warning = false;
        let mut banned_once = false;
        while i < events.len()
            invariant
                0 <= fresh <= i <= events.len(),
                2 * upheld as int + (if warning { 1int } else { 0int }) <= fresh,
                banned_once ==> fresh >= 6,
            decreases events.len() - i,
        {
            match events[i] {
                ReviewTransition::Restore => { if upheld > 0 { upheld -= 1; } }
                ReviewTransition::Observe { repeated, suppressed } => {
                    let action = auto_review_action(repeated, suppressed, warning, upheld);
                    match action {
                        AutoReviewAction::Ignore => {},
                        AutoReviewAction::Warn => { warning = true; fresh += 1; }
                        AutoReviewAction::SevenDays | AutoReviewAction::ThirtyDays | AutoReviewAction::Ban => {
                            if matches!(action, AutoReviewAction::Ban) {
                                assert(upheld >= 2 && warning && fresh >= 5);
                                banned_once = true;
                            }
                            warning = false;
                            upheld += 1;
                            fresh += 1;
                        }
                    }
                }
            }
            i += 1;
        }
        (fresh, upheld, warning, banned_once)
    }

    // Six distinct accepted papers suffice; observations within either penalty
    // window are ignored, and the first instant of expiry permits a fresh warning.
    fn six_paper_ladder_witness() {
        let first = auto_review_action(false, false, false, 0);
        assert(first is Warn);
        let second = auto_review_action(false, false, matches!(first, AutoReviewAction::Warn), 0);
        assert(second is SevenDays);
        let seven = auto_review_deadline(0, false).unwrap();
        let early = prior_restriction_suppresses(seven - 1, Some(seven), None);
        let suppressed = auto_review_action(false, early, false, 1);
        assert(suppressed is Ignore);
        let third = auto_review_action(false, prior_restriction_suppresses(seven, Some(seven), None), false, 1);
        assert(third is Warn);
        let fourth = auto_review_action(false, false, matches!(third, AutoReviewAction::Warn), 1);
        assert(fourth is ThirtyDays);
        let thirty = auto_review_deadline(seven, true).unwrap();
        let fifth = auto_review_action(false, prior_restriction_suppresses(thirty, Some(thirty), None), false, 2);
        assert(fifth is Warn);
        let sixth = auto_review_action(false, false, matches!(fifth, AutoReviewAction::Warn), 2);
        assert(sixth is Ban);
        let recovered = prior_restriction_suppresses(thirty + 1, None, Some(thirty + 1));
        let replay = auto_review_action(true, recovered, false, 2);
        assert(!recovered && replay is Ignore);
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
