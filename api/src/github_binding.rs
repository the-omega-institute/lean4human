#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[derive(Clone, Copy)]
pub enum Callback<'a> {
    Exchange(&'a str),
    Cancelled,
    Failed,
}

/// The caller has already consumed a state belonging to the browser session.
/// A provider error and a code together are inconsistent.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    (result is Exchange) == (provider_denial.is_none() &&
        (code matches Some(c) && 0 < c.len() <= 2048)),
    (result is Cancelled) == (provider_denial == Some(true) && code.is_none()),
    result matches Callback::Exchange(sent) ==> code matches Some(original) && sent@ == original@,
))]
pub fn callback<'a>(provider_denial: Option<bool>, code: Option<&'a str>) -> Callback<'a> {
    match (provider_denial, code) {
        (None, Some(c)) if c.len() > 0 && c.len() <= 2048 => Callback::Exchange(c),
        (Some(true), None) => Callback::Cancelled,
        _ => Callback::Failed,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (id > 0 && 0 < login.len() <= 255 && forall|i:int|
        0 <= i < login.len() ==> ({
            let b = #[trigger] login@[i];
            48 <= b <= 57 || 65 <= b <= 90 || 97 <= b <= 122 || b == 45 || b == 95
        })),
))]
pub fn verified_identity(id: u64, login: &[u8]) -> bool {
    if id == 0 || login.is_empty() || login.len() > 255 {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant i <= login.len(), forall|j:int| 0 <= j < i ==> ({
            let b = #[trigger] login@[j];
            48 <= b <= 57 || 65 <= b <= 90 || 97 <= b <= 122 || b == 45 || b == 95
        }),
        decreases login.len() - i,
    ))]
    while i < login.len() {
        let b = login[i];
        if !((b >= 97 && b <= 122)
            || (b >= 65 && b <= 90)
            || (b >= 48 && b <= 57)
            || b == 45
            || b == 95)
        {
            return false;
        }
        i += 1;
    }
    true
}
