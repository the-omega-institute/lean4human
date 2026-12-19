//! A nomination reserves a unit without changing the reviewer's standing.
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r >= 0,
    r == 0 <==> credits <= used || used < 0,
    r > 0 ==> r as int == credits as int - used as int,
))]
pub(crate) fn available(credits: i64, used: i64) -> i64 {
    if used < 0 || credits <= used {
        0
    } else {
        credits - used
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (remaining > 0 && active < 3)
))]
pub(crate) fn can_reserve(remaining: i64, active: u64) -> bool {
    remaining > 0 && active < 3
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (different && expires > now && until <= now && fresh)
))]
pub(crate) fn can_claim(different: bool, expires: i64, until: i64, now: i64, fresh: bool) -> bool {
    different && expires > now && until <= now && fresh
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (same && until > now && active)
))]
pub(crate) fn holder(same: bool, until: i64, now: i64, active: bool) -> bool {
    same && until > now && active
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (owner && public_root && exact_source && recused)
))]
pub(crate) fn handoff(owner: bool, public_root: bool, exact_source: bool, recused: bool) -> bool {
    owner && public_root && exact_source && recused
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (authorized && pdf && size > 0 && size <= 12582912)
))]
pub(crate) fn upload(authorized: bool, pdf: bool, size: usize) -> bool {
    authorized && pdf && size > 0 && size <= 12_582_912
}
