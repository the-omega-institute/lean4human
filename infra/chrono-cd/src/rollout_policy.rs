//! Decisions for validating a live rollout and migrating replay storage.
#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (value >= 1 && value <= 9_007_199_254_740_991)))]
pub fn positive_safe(value: i64) -> bool {
    (1..=9_007_199_254_740_991).contains(&value)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (found && engine && bounds_match &&
    1 <= minimum <= desired <= maximum && desired <= 9_007_199_254_740_991)))]
pub fn autoscaler_target(
    found: bool,
    engine: bool,
    bounds_match: bool,
    minimum: i64,
    desired: i64,
    maximum: i64,
) -> bool {
    found
        && engine
        && bounds_match
        && minimum >= 1
        && minimum <= desired
        && desired <= maximum
        && positive_safe(desired)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (replicas && scaling && (!scaled || resources))))]
pub fn capacity_matches(replicas: bool, scaling: bool, scaled: bool, resources: bool) -> bool {
    replicas && scaling && (!scaled || resources)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (requested && publisher_present && !publisher_matches)))]
pub fn publisher_conflict(
    requested: bool,
    publisher_present: bool,
    publisher_matches: bool,
) -> bool {
    requested && publisher_present && !publisher_matches
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (!requested || binding_matches)))]
pub fn organization_matches(requested: bool, binding_matches: bool) -> bool {
    !requested || binding_matches
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (present && !verify_only && !same_digest)))]
pub fn inspect_transition(present: bool, verify_only: bool, same_digest: bool) -> bool {
    present && !verify_only && !same_digest
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (label == "legacy-v1" || (absent && known_digest))))]
pub fn legacy_format(label: &str, absent: bool, known_digest: bool) -> bool {
    matches!(label, "legacy-v1") || (absent && known_digest)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (keyed || (present && legacy))))]
pub fn target_supported(present: bool, legacy: bool, keyed: bool) -> bool {
    keyed || (present && legacy)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == ((live_legacy && target_legacy)
    || (!target_legacy && (live_legacy || live_bridge || live_keyed)))))]
pub fn transition_supported(
    live_legacy: bool,
    live_bridge: bool,
    live_keyed: bool,
    target_legacy: bool,
) -> bool {
    (live_legacy && target_legacy) || (!target_legacy && (live_legacy || live_bridge || live_keyed))
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (!target_legacy && (live_legacy || live_bridge))))]
pub fn bridge_required(live_legacy: bool, live_bridge: bool, target_legacy: bool) -> bool {
    !target_legacy && (live_legacy || live_bridge)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (1 <= minimum <= maximum <= 9_007_199_254_740_991)))]
pub fn can_bridge(minimum: i64, maximum: i64) -> bool {
    minimum >= 1 && minimum <= maximum && positive_safe(maximum)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (observed == requested && pods == requested && all_ready)))]
pub fn previous_pods_gone(requested: i64, observed: i64, pods: i64, all_ready: bool) -> bool {
    observed == requested && pods == requested && all_ready
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (if wrote_bridge { 240u64 } else { 480u64 })))]
pub fn rollout_wait_seconds(wrote_bridge: bool) -> u64 {
    if wrote_bridge {
        240
    } else {
        480
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (image && capacity && organization)))]
pub fn service_matches(image: bool, capacity: bool, organization: bool) -> bool {
    image && capacity && organization
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (!verify_only && change_required)))]
pub fn write_allowed(verify_only: bool, change_required: bool) -> bool {
    !verify_only && change_required
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (if value > 9_007_199_254_740_991 || value < -9_007_199_254_740_991 { -1i64 } else { value })))]
pub fn safe_integer(value: i64) -> i64 {
    if (-9_007_199_254_740_991..=9_007_199_254_740_991).contains(&value) {
        value
    } else {
        -1
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (1 <= required <= observed <= 9_007_199_254_740_991)))]
pub fn enough_replicas(observed: i64, required: i64) -> bool {
    required >= 1 && observed >= required && positive_safe(observed)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (1 <= bytes.len() <= 64 && forall|i:int| 0 <= i < bytes.len() ==> ({
        let b = #[trigger] bytes@[i]; 97 <= b <= 122 || b == 95
    })),))]
pub fn reportable_code(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(invariant i <= bytes.len(),
        forall|j:int| 0 <= j < i ==> ({
            let b = #[trigger] bytes@[j]; 97 <= b <= 122 || b == 95
        }), decreases bytes.len() - i))]
    while i < bytes.len() {
        if !matches!(bytes[i], 97..=122 | 95) {
            return false;
        }
        i += 1;
    }
    true
}
