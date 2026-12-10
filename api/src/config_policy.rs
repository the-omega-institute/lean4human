//! Deployment decisions after the JSON and environment values have been parsed.
#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok <==> length >= 1 && length <= 80 && !control,
))]
pub fn name(length: usize, control: bool) -> bool {
    (1..=80).contains(&length) && !control
}

#[cfg_attr(verus_keep_ghost, verus_spec(enabled =>
    ensures enabled <==> configured != Some(false),
))]
pub fn assistant(configured: Option<bool>) -> bool {
    configured.unwrap_or(true)
}

/// Only writes to community resources can carry an inline contribution.
#[cfg_attr(verus_keep_ghost, verus_spec(applies => ensures applies == (community && write)))]
pub fn agent_submission_operation(community: bool, write: bool) -> bool {
    community && write
}

pub enum Service {
    Direct,
    Catalog,
    Incomplete,
    Invalid,
}

#[cfg_attr(verus_keep_ghost, verus_spec(mode =>
    ensures
        (mode matches Service::Direct) <==> !slug && !id,
        (mode matches Service::Incomplete) <==> (slug || id) && !(primary && slug && id),
        (mode matches Service::Invalid) <==> primary && slug && id && !(valid_slug && valid_id),
        (mode matches Service::Catalog) <==> primary && slug && id && valid_slug && valid_id,
))]
pub fn service(primary: bool, slug: bool, id: bool, valid_slug: bool, valid_id: bool) -> Service {
    if !slug && !id {
        Service::Direct
    } else if !primary || !slug || !id {
        Service::Incomplete
    } else if !valid_slug || !valid_id {
        Service::Invalid
    } else {
        Service::Catalog
    }
}

/// Both identifiers allow lower-case letters, decimal digits and hyphens.
/// A permission namespace starts with a letter; a catalog slug may start with a digit.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (1 <= bytes.len() <= (if namespace { 64int } else { 128int })
        && (if namespace { 97 <= bytes@[0] <= 122 } else { bytes@[0] != 45 })
        && forall|i: int| 0 <= i < bytes.len() ==>
            (97 <= #[trigger] bytes@[i] <= 122 || 48 <= bytes@[i] <= 57 || bytes@[i] == 45)),
))]
pub fn valid_identifier(bytes: &[u8], namespace: bool) -> bool {
    let limit = if namespace { 64 } else { 128 };
    if bytes.is_empty() || bytes.len() > limit {
        return false;
    }
    let starts_correctly = if namespace {
        (97..=122).contains(&bytes[0])
    } else {
        bytes[0] != 45
    };
    if !starts_correctly {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant i <= bytes.len(), forall|j: int| 0 <= j < i ==>
            (97 <= #[trigger] bytes@[j] <= 122 || 48 <= bytes@[j] <= 57 || bytes@[j] == 45),
        decreases bytes.len() - i,
    ))]
    while i < bytes.len() {
        let byte = bytes[i];
        if !((97..=122).contains(&byte) || (48..=57).contains(&byte) || byte == 45) {
            return false;
        }
        i += 1;
    }
    true
}

/// NyxID accepts anonymous operations, its proxy alone, and its proxy together
/// with exactly one supported delegation header. Every listed scope array must be empty.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (schemes == 0 || (schemes == 1 && proxy)
        || (schemes == 2 && proxy && (delegation || forwarded_bearer))),
))]
pub fn nyxid_security_alternative(
    schemes: usize,
    proxy: bool,
    delegation: bool,
    forwarded_bearer: bool,
) -> bool {
    match schemes {
        0 => true,
        1 => proxy,
        2 => proxy && (delegation || forwarded_bearer),
        _ => false,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(visible => ensures
    visible == (alternatives == 0 || supported > 0),
))]
pub fn discoverable_operation(alternatives: usize, supported: usize) -> bool {
    alternatives == 0 || supported > 0
}
