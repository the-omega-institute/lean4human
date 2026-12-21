//! Decisions for paper review tickets, capacity and account credit.
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) const REDUNDANT_SEATS: i32 = 1;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) const REFEREES_REQUIRED: i32 = 1;

/// Reject timestamps whose two-hour deadline cannot be stored in a BSON date.
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r is Some <==> issued_ms as int + 7_200_000 <= i64::MAX,
    r matches Some(deadline) ==> deadline == issued_ms as int + 7_200_000,
))]
pub(crate) fn expires_at(issued_ms: i64) -> Option<i64> {
    issued_ms.checked_add(7_200_000)
}

/// Reclaiming a legacy invitation occupies a seat without introducing a debit.
#[cfg_attr(verus_keep_ghost, verus_spec(terms => ensures
    terms.0 == (claimed == Some(true)),
    terms.1 == (if penalty == Some(1i32) { 1u8 } else { 0u8 }),
))]
pub(crate) fn ticket_terms(claimed: Option<bool>, penalty: Option<i32>) -> (bool, u8) {
    (
        matches!(claimed, Some(true)),
        if matches!(penalty, Some(1)) { 1 } else { 0 },
    )
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) const DISPATCH_PAGE_SIZE: i64 = 20;

/// An empty source still supplied a measurement. Only a double outage hides the summary.
#[cfg_attr(verus_keep_ghost, verus_spec(show => ensures show == (recent || workload)))]
pub(crate) fn review_activity_available(recent: bool, workload: bool) -> bool {
    recent || workload
}

/// One-based pages over the current deadline order. MongoDB's skip is signed.
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r is Some <==> page > 0,
    r matches Some(skip) ==> skip == (page as int - 1) * 20 && skip >= 0,
))]
pub(crate) fn dispatch_offset(page: u32) -> Option<i64> {
    if page == 0 {
        return None;
    }
    Some((page as i64 - 1) * DISPATCH_PAGE_SIZE)
}

/// A partial or oversized lease page cannot identify every requested session.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (if online <= offset { rows == 0 }
           else if online - offset > 20 { rows == 20 }
           else { rows == online - offset }),
))]
pub(crate) fn complete_presence_page(online: u64, offset: u64, rows: usize) -> bool {
    let remaining = online.saturating_sub(offset);
    rows as u64 == remaining.min(DISPATCH_PAGE_SIZE as u64)
}

/// The DB filters eligible rows before random sampling. Recompute their capacity
/// from the stored inputs for the reservation that the actor will actually use.
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (if adjudicating { 2int } else { threshold as int - approvals as int + 1 }) - claimed as int,
))]
pub(crate) fn remaining(adjudicating: bool, threshold: i32, approvals: i32, claimed: i32) -> i64 {
    let required = if adjudicating {
        REFEREES_REQUIRED as i64
    } else {
        (threshold as i64) - (approvals as i64)
    };
    required + (REDUNDANT_SEATS as i64) - (claimed as i64)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r <==> reserved as int + 1 <= available as int,
))]
pub(crate) fn can_reserve(available: usize, reserved: usize) -> bool {
    reserved < available
}

/// Some(n) removes this exact expired ticket and adds n to the timeout count.
/// A missing ticket, including one already removed, produces no update.
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r is Some <==> (deadline matches Some(d) && d <= now),
    r == Some(1i64) <==> (marked && (deadline matches Some(d) && d <= now)),
    r == Some(0i64) <==> (!marked && (deadline matches Some(d) && d <= now)),
))]
pub(crate) fn collect_timeout(deadline: Option<i64>, marked: bool, now: i64) -> Option<i64> {
    match deadline {
        Some(d) if d <= now => Some(if marked { 1 } else { 0 }),
        _ => None,
    }
}

/// A report retires other live tickets only when it closes the current phase.
#[cfg_attr(verus_keep_ghost, verus_spec(revoked => ensures
    revoked <==> closes && !submitted && now < deadline,
    revoked ==> now < deadline && !submitted,
))]
pub(crate) fn revoked_by_report(closes: bool, submitted: bool, deadline: i64, now: i64) -> bool {
    closes && !submitted && now < deadline
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum TicketState {
    Active,
    Submitted,
    Revoked,
    Expired,
}

/// All inputs refer to the same authenticated account, round and ticket.
/// An archived timeout and a still-present overdue ticket have the same outcome.
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r is None <==> !submitted && !revoked && !expired && !active,
    (r matches Some(TicketState::Submitted)) <==> submitted,
    (r matches Some(TicketState::Revoked)) <==> !submitted && revoked,
    (r matches Some(TicketState::Expired)) <==> !submitted && !revoked && expired,
    (r matches Some(TicketState::Active)) <==> !submitted && !revoked && !expired && active,
))]
pub(crate) fn ticket_state(
    submitted: bool,
    revoked: bool,
    expired: bool,
    active: bool,
) -> Option<TicketState> {
    if submitted {
        Some(TicketState::Submitted)
    } else if revoked {
        Some(TicketState::Revoked)
    } else if expired {
        Some(TicketState::Expired)
    } else if active {
        Some(TicketState::Active)
    } else {
        None
    }
}

/// Add the amount awarded at first binding once, independent of round count.
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r is Some <==> earned >= 0 && missed >= 0 && orcid_reward >= 0 &&
        earned as int - missed as int + orcid_reward as int <= i64::MAX,
    r matches Some(balance) ==> balance == earned as int - missed as int + orcid_reward as int,
    earned >= 0 && orcid_reward >= 0 && missed > earned as int + orcid_reward as int
        ==> (r matches Some(balance) && balance < 0),
))]
pub(crate) fn balance(earned: i64, missed: i64, orcid_reward: i32) -> Option<i64> {
    if earned < 0 || missed < 0 || orcid_reward < 0 {
        return None;
    }
    (earned - missed).checked_add(orcid_reward as i64)
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) enum Standing {
    Normal,
    Downgraded,
    Banned,
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) const DEFAULT_BASE: i32 = 1;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) const DEFAULT_CREDITS_PER_SLOT: i32 = 3;
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub(crate) const DEFAULT_CAP: i32 = 20;

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok <==> 0 < base <= cap && credits_per_slot > 0,
))]
pub(crate) fn valid_quota(base: i32, credits_per_slot: i32, cap: i32) -> bool {
    base > 0 && base <= cap && credits_per_slot > 0
}

#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    requires 0 < base <= cap, credits_per_slot > 0,
    ensures
        r == 0 <==> standing is Banned,
        standing is Downgraded ==> r == 1,
        standing is Normal ==> base <= r <= cap,
        standing is Normal ==> r as int == {
            let earned = if credits > 0 { credits as int / credits_per_slot as int } else { 0int };
            if base as int + earned > cap { cap as int } else { base as int + earned }
        },
))]
pub(crate) fn submission_limit(
    standing: Standing,
    credits: i64,
    base: i32,
    credits_per_slot: i32,
    cap: i32,
) -> i32 {
    match standing {
        Standing::Normal => {
            let extra = credits.max(0) / credits_per_slot as i64;
            base + extra.min((cap - base) as i64) as i32
        }
        Standing::Downgraded => 1,
        Standing::Banned => 0,
    }
}

/// Older rounds can occupy higher slot numbers after a quota reduction.
#[cfg_attr(verus_keep_ghost, verus_spec(free =>
    requires limit >= 0,
    ensures free as int == if used >= limit as int { 0int } else { limit as int - used as int },
))]
pub(crate) fn free_slots(limit: i32, used: usize) -> usize {
    (limit as usize).saturating_sub(used)
}

#[cfg(verus_keep_ghost)]
verus! {
    fn orcid_slot_threshold(earned: i64, missed: i64, reward: i32)
        requires earned >= 0, missed >= 0, reward >= 0, earned as int - missed as int == 2,
    {
        let credits = balance(earned, missed, reward).unwrap();
        assert(credits == 2 + reward as int);
        let normal = submission_limit(Standing::Normal, credits, DEFAULT_BASE, DEFAULT_CREDITS_PER_SLOT, DEFAULT_CAP);
        let downgraded = submission_limit(Standing::Downgraded, credits, DEFAULT_BASE, DEFAULT_CREDITS_PER_SLOT, DEFAULT_CAP);
        let banned = submission_limit(Standing::Banned, credits, DEFAULT_BASE, DEFAULT_CREDITS_PER_SLOT, DEFAULT_CAP);
        assert(normal as int == if reward >= 55 { 20int } else { 1 + (2 + reward as int) / 3 });
        assert(downgraded == 1 && banned == 0);
    }

    // The storage adapter applies Some(delta) by matching this ticket's exact id,
    // atomically removing it and incrementing its owner's counter. Its next snapshot
    // therefore contains None for that id. Check composition at arbitrary timestamps.
    fn atomic_timeout_and_replay(deadline: i64, first: i64, retry: i64, marked: bool) -> (result: (Option<i64>, Option<i64>))
        requires deadline <= first,
        ensures result.0 == Some(if marked { 1i64 } else { 0i64 }), result.1.is_none(),
    {
        let change = collect_timeout(Some(deadline), marked, first);
        assert(change == Some(if marked { 1i64 } else { 0i64 }));
        let replay = collect_timeout(None, marked, retry);
        assert(replay is None);
        (change, replay)
    }

    fn early_cancellation_and_replay(deadline: i64, close: i64, later: i64, marked: bool) -> (result: (Option<i64>, Option<i64>))
        requires close < deadline,
        ensures result.0.is_none(), result.1.is_none(),
    {
        let due_at_close = collect_timeout(Some(deadline), marked, close);
        assert(due_at_close is None);
        // The cancellation predicate removes this live ticket.
        let replay = collect_timeout(None, marked, later);
        assert(replay is None);
        (due_at_close, replay)
    }
}
