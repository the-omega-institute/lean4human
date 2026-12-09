//! Verified decisions used by the Node deployment commands via WebAssembly.
#![cfg_attr(target_arch = "wasm32", no_std)]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg(target_arch = "wasm32")]
#[panic_handler]
// verus-boundary 342ff23c8b81f8e593e0829fa065d32bc3c449397fbece59e96ac58e0762023b The wasm32 panic handler invokes the architecture trap required by the no_std artifact.
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[cfg_attr(verus_keep_ghost, verus_spec)]
pub const JS_MAX: i64 = 9_007_199_254_740_991;

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (app && project && owner_kind && owner_present && (!organization || owner_matches)
        && 1 <= generation <= JS_MAX),
))]
pub extern "C" fn identity(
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

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (allow && status == 404 && app_missing)))]
pub extern "C" fn missing(allow: bool, status: u32, app_missing: bool) -> bool {
    allow && status == 404 && app_missing
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (!present || !web_matches || !api_matches),
))]
pub extern "C" fn apply(present: bool, web_matches: bool, api_matches: bool) -> bool {
    !present || !web_matches || !api_matches
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (0 <= previous < JS_MAX && actual as int == previous as int + 1),
))]
pub extern "C" fn next_generation(previous: i64, actual: i64) -> bool {
    (0..JS_MAX).contains(&previous) && actual == previous + 1
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (expected == actual && owner)))]
pub extern "C" fn same_rollout(expected: i64, actual: i64, owner: bool) -> bool {
    expected == actual && owner
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    r == (service_ready && 1 <= replicas <= JS_MAX && enough_ready && enough_updated
        && ready_pods >= replicas && all_digests),
))]
pub extern "C" fn service_replicas(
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

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (exact || registry_digest || runtime_digest)))]
pub extern "C" fn pod_digest(exact: bool, registry_digest: bool, runtime_digest: bool) -> bool {
    exact || registry_digest || runtime_digest
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (phase && serving)))]
pub extern "C" fn route_serving(phase: bool, serving: bool) -> bool {
    phase && serving
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (reference && digest)))]
pub extern "C" fn live_image(reference: bool, digest: bool) -> bool {
    reference && digest
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (count == 1 && registered)))]
pub extern "C" fn scoped_service(count: u32, registered: bool) -> bool {
    count == 1 && registered
}

#[cfg_attr(target_arch = "wasm32", no_mangle)]
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures r == (count == 1 && identified && !duplicate)))]
pub extern "C" fn scoped_operation(count: u32, identified: bool, duplicate: bool) -> bool {
    count == 1 && identified && !duplicate
}
