//! Decisions shared by release and deployment commands.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec)]
pub const JS_MAX: i64 = 9_007_199_254_740_991;

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (app && project && owner_kind && owner_present && (!organization || owner_matches)
        && 1 <= generation <= JS_MAX),
))]
pub fn identity(
    app: bool,
    project: bool,
    owner_kind: bool,
    owner_present: bool,
    organization: bool,
    owner_matches: bool,
    generation: i64,
) -> bool {
    app && project
        && owner_kind
        && owner_present
        && (!organization || owner_matches)
        && (1..=JS_MAX).contains(&generation)
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (allow && status == 404 && app_missing)))]
pub fn missing(allow: bool, status: u32, app_missing: bool) -> bool {
    allow && status == 404 && app_missing
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (!present || !all_services_match),
))]
pub fn apply(present: bool, all_services_match: bool) -> bool {
    !present || !all_services_match
}

/// A matching name alone never opts a service into release management.
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (api_image && default_entrypoint && private && fixed_one && metrics),
))]
pub fn valid_stats_service(
    api_image: bool,
    default_entrypoint: bool,
    private: bool,
    fixed_one: bool,
    metrics: bool,
) -> bool {
    api_image && default_entrypoint && private && fixed_one && metrics
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (0 <= previous < JS_MAX && actual as int == previous as int + 1),
))]
pub fn next_generation(previous: i64, actual: i64) -> bool {
    (0..JS_MAX).contains(&previous) && actual == previous + 1
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (expected == actual && owner)))]
pub fn same_rollout(expected: i64, actual: i64, owner: bool) -> bool {
    expected == actual && owner
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (service_ready && 1 <= replicas <= JS_MAX && enough_ready && enough_updated
        && ready_pods >= replicas && all_digests),
))]
pub fn service_replicas(
    service_ready: bool,
    replicas: i64,
    enough_ready: bool,
    enough_updated: bool,
    ready_pods: i64,
    all_digests: bool,
) -> bool {
    service_ready
        && (1..=JS_MAX).contains(&replicas)
        && enough_ready
        && enough_updated
        && ready_pods >= replicas
        && all_digests
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (exact || registry_digest || runtime_digest)))]
pub fn pod_digest(exact: bool, registry_digest: bool, runtime_digest: bool) -> bool {
    exact || registry_digest || runtime_digest
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (phase && serving)))]
pub fn route_serving(phase: bool, serving: bool) -> bool {
    phase && serving
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (reference && digest)))]
pub fn live_image(reference: bool, digest: bool) -> bool {
    reference && digest
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (count == 1 && registered)))]
pub fn scoped_service(count: u32, registered: bool) -> bool {
    count == 1 && registered
}

#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (count == 1 && identified && !duplicate)))]
pub fn scoped_operation(count: u32, identified: bool, duplicate: bool) -> bool {
    count == 1 && identified && !duplicate
}
