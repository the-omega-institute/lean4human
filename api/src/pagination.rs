#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Keep the visible prefix. Its last index is a cursor only if there is another row.
#[cfg_attr(verus_keep_ghost, verus_spec(cursor =>
    ensures
        old(rows)@.len() <= limit ==> rows@ == old(rows)@ && cursor.is_none(),
        old(rows)@.len() > limit ==> rows@ == old(rows)@.take(limit as int),
        limit == 0 ==> cursor.is_none(),
        old(rows)@.len() > limit && limit > 0 ==> cursor == Some((limit - 1) as usize),
        cursor matches Some(i) ==> i < rows@.len() && i + 1 == rows@.len(),
))]
pub fn retain_page<T>(rows: &mut Vec<T>, limit: usize) -> Option<usize> {
    if rows.len() <= limit {
        return None;
    }
    rows.truncate(limit);
    limit.checked_sub(1)
}
