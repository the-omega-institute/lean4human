//! Deployment decisions after the JSON and environment values have been parsed.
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
