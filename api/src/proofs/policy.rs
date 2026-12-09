//! Decisions shared by HTTP intake, receipt publication and merge reconciliation.
//! Adapters provide observations from the exact registered repository and attempt.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

pub enum Workflow {
    Independent,
    Topic,
    Other,
}

pub enum Event {
    Pull,
    PullTarget,
    Other,
}

#[cfg_attr(verus_keep_ghost, verus_spec(eligible =>
    ensures eligible <==>
        ((path.is_none() || path matches Some(Workflow::Independent))
            && (event.is_none() || event matches Some(Event::Pull))) ||
        ((path.is_none() || path matches Some(Workflow::Topic))
            && (event.is_none() || event matches Some(Event::PullTarget))),
))]
pub fn possible_workflow(path: Option<Workflow>, event: Option<Event>) -> bool {
    match path {
        Some(Workflow::Independent) => matches!(event, None | Some(Event::Pull)),
        Some(Workflow::Topic) => matches!(event, None | Some(Event::PullTarget)),
        Some(Workflow::Other) => false,
        None => !matches!(event, Some(Event::Other)),
    }
}

pub enum SourceEvidence {
    Conflict,
    Exact,
    Partial,
    Later,
    Pending,
}

#[cfg_attr(verus_keep_ghost, verus_spec(outcome =>
    ensures
        (outcome matches SourceEvidence::Conflict) <==> conflict,
        (outcome matches SourceEvidence::Exact) <==> !conflict && current && identity_complete && (topic || file_complete),
        (outcome matches SourceEvidence::Later) <==> !conflict && !current && identity_complete,
        (outcome matches SourceEvidence::Pending) <==> !conflict && !topic && !current && !identity_complete,
        (outcome matches SourceEvidence::Partial) <==> !conflict && (current || topic)
            && (!identity_complete || (!topic && !file_complete)),
))]
pub fn source_evidence(
    topic: bool,
    current: bool,
    identity_complete: bool,
    file_complete: bool,
    conflict: bool,
) -> SourceEvidence {
    if conflict {
        SourceEvidence::Conflict
    } else if current && identity_complete && (topic || file_complete) {
        SourceEvidence::Exact
    } else if !current && identity_complete {
        SourceEvidence::Later
    } else if current || topic {
        SourceEvidence::Partial
    } else {
        SourceEvidence::Pending
    }
}

pub enum Publication {
    Proof,
    Disproof,
    Maintenance,
    Reject,
}

#[cfg_attr(verus_keep_ghost, verus_spec(outcome =>
    ensures
        (outcome matches Publication::Proof) <==> same_attempt && !maintenance && proved && !disproved,
        (outcome matches Publication::Disproof) <==> same_attempt && !maintenance && !proved && disproved,
        (outcome matches Publication::Maintenance) <==> same_attempt && maintenance && topic_binding,
        (outcome matches Publication::Reject) <==> !same_attempt || (maintenance && !topic_binding) ||
            (!maintenance && proved == disproved),
))]
pub fn publication(
    same_attempt: bool,
    maintenance: bool,
    topic_binding: bool,
    proved: bool,
    disproved: bool,
) -> Publication {
    if same_attempt {
        match (maintenance, proved, disproved) {
            (true, _, _) if topic_binding => return Publication::Maintenance,
            (false, true, false) => return Publication::Proof,
            (false, false, true) => return Publication::Disproof,
            _ => {}
        }
    }
    Publication::Reject
}

#[cfg_attr(verus_keep_ghost, verus_spec(eligible =>
    ensures
        topic ==> (eligible <==> approved_topic_checker),
        !topic ==> (eligible <==> baseline && independent_checker && independent_registry),
))]
pub fn checker_allowed(
    topic: bool,
    baseline: bool,
    approved_topic_checker: bool,
    independent_checker: bool,
    independent_registry: bool,
) -> bool {
    if topic {
        approved_topic_checker
    } else {
        baseline && independent_checker && independent_registry
    }
}

pub struct Collaborator {
    pub same_user: bool,
    pub write_access: bool,
    pub read_access: bool,
}

pub enum UpdateAccess {
    Allowed,
    ReadPermission,
    Denied,
    Unverified,
}

#[cfg_attr(verus_keep_ghost, verus_spec(access =>
    ensures
        (access matches UpdateAccess::Allowed) <==> first_author ||
            (observation matches Some(p) && p.same_user && p.write_access),
        (access matches UpdateAccess::ReadPermission) <==> !first_author && observation.is_none(),
        (access matches UpdateAccess::Denied) <==> !first_author &&
            (observation matches Some(p) && p.same_user && !p.write_access && p.read_access),
        (access matches UpdateAccess::Unverified) <==> !first_author &&
            (observation matches Some(p) && (!p.same_user || (!p.read_access && !p.write_access))),
))]
pub fn update_access(first_author: bool, observation: Option<Collaborator>) -> UpdateAccess {
    if first_author {
        return UpdateAccess::Allowed;
    }
    match observation {
        None => UpdateAccess::ReadPermission,
        Some(p) if p.same_user && p.write_access => UpdateAccess::Allowed,
        Some(p) if p.same_user && p.read_access => UpdateAccess::Denied,
        Some(_) => UpdateAccess::Unverified,
    }
}

pub struct MergeTree {
    pub candidate_identity: bool,
    pub base_and_head_parents: bool,
    pub head_identity: bool,
    pub valid_head_tree: bool,
    pub same_tree: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(eligible =>
    ensures eligible <==> facts.candidate_identity && facts.base_and_head_parents
        && facts.head_identity && facts.valid_head_tree && facts.same_tree,
))]
pub fn checked_tree(facts: MergeTree) -> bool {
    facts.base_and_head_parents
        && facts.valid_head_tree
        && facts.same_tree
        && facts.candidate_identity
        && facts.head_identity
}

#[cfg_attr(verus_keep_ghost, verus_spec(retry =>
    ensures retry <==> transient && claims < limit && expires_after_lease,
))]
pub fn retry_receipt(transient: bool, claims: i32, limit: i32, expires_after_lease: bool) -> bool {
    claims < limit && expires_after_lease && transient
}

pub enum MergeRecovery {
    Prepare,
    Confirm,
    Unknown,
}

#[cfg_attr(verus_keep_ghost, verus_spec(next =>
    ensures
        (next matches MergeRecovery::Prepare) <==> !landed && !locked,
        (next matches MergeRecovery::Confirm) <==> landed && (!locked || lock_matches),
        (next matches MergeRecovery::Unknown) <==> locked && (!landed || !lock_matches),
))]
pub fn recover_merge(landed: bool, locked: bool, lock_matches: bool) -> MergeRecovery {
    match (landed, locked) {
        (true, false) => MergeRecovery::Confirm,
        (true, true) if lock_matches => MergeRecovery::Confirm,
        (false, false) => MergeRecovery::Prepare,
        _ => MergeRecovery::Unknown,
    }
}

pub enum ProofStep {
    Successful,
    Skipped,
    Pending,
    Failed,
}

pub enum ReceiptJob {
    Proof,
    Maintenance,
    Wait,
    Reject,
}

#[cfg_attr(verus_keep_ghost, verus_spec(job =>
    ensures
        (job matches ReceiptJob::Proof) <==> step matches ProofStep::Successful,
        (job matches ReceiptJob::Maintenance) <==> (step matches ProofStep::Skipped) && elaborated,
        (job matches ReceiptJob::Wait) <==> step matches ProofStep::Pending,
        (job matches ReceiptJob::Reject) <==> (step matches ProofStep::Failed) || ((step matches ProofStep::Skipped) && !elaborated),
))]
pub fn topic_job(step: ProofStep, elaborated: bool) -> ReceiptJob {
    match step {
        ProofStep::Successful => ReceiptJob::Proof,
        ProofStep::Skipped if elaborated => ReceiptJob::Maintenance,
        ProofStep::Pending => ReceiptJob::Wait,
        _ => ReceiptJob::Reject,
    }
}

pub struct UpstreamSelection {
    pub revision_bound: bool,
    pub imports_library: bool,
    pub has_library_report: bool,
    pub compiled_library_bound: bool,
}

pub enum ProofUpstream {
    Absent,
    Incomplete,
    Selected(UpstreamSelection),
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid =>
    ensures valid <==>
        (exact_environment && upstream matches ProofUpstream::Absent) ||
        (per_run && (upstream matches ProofUpstream::Selected(selection) && selection.revision_bound
            && ((!selection.imports_library && !selection.has_library_report && exact_environment)
            || (selection.imports_library && selection.has_library_report && selection.compiled_library_bound)))),
))]
pub fn proof_environment(per_run: bool, exact_environment: bool, upstream: ProofUpstream) -> bool {
    match upstream {
        ProofUpstream::Absent => exact_environment,
        ProofUpstream::Incomplete => false,
        ProofUpstream::Selected(selection) => {
            per_run
                && selection.revision_bound
                && if selection.imports_library {
                    selection.has_library_report && selection.compiled_library_bound
                } else {
                    !selection.has_library_report && exact_environment
                }
        }
    }
}

/// Normalized facts from the plan, registered target, raw receipt and kernel log.
pub struct KernelReceipt {
    pub target_bound: bool,
    pub solution_bound: bool,
    pub toolchain_bound: bool,
    pub comparator_bound: bool,
    pub sandboxed: bool,
    pub lean_kernel: bool,
    pub nanoda: bool,
    pub log_bound: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid =>
    ensures valid <==> facts.target_bound && facts.solution_bound && facts.toolchain_bound
        && facts.comparator_bound && facts.sandboxed && facts.lean_kernel && facts.nanoda && facts.log_bound,
))]
pub fn kernel_evidence(facts: KernelReceipt) -> bool {
    let checker_agreement = facts.comparator_bound && facts.lean_kernel && facts.nanoda;
    let input_agreement = facts.target_bound && facts.solution_bound && facts.toolchain_bound;
    input_agreement && checker_agreement && facts.sandboxed && facts.log_bound
}

pub struct RunIdentity {
    pub repository: u64,
    pub run: u64,
    pub attempt: i64,
}

#[cfg_attr(verus_keep_ghost, verus_spec(bound =>
    ensures bound <==> expected.repository == actual.repository && expected.run == actual.run
        && expected.attempt == actual.attempt && workflow != 0 && same_slug,
))]
pub fn exact_attempt(
    expected: RunIdentity,
    actual: RunIdentity,
    workflow: u64,
    same_slug: bool,
) -> bool {
    actual.repository == expected.repository
        && actual.run == expected.run
        && actual.attempt == expected.attempt
        && workflow > 0
        && same_slug
}

pub struct PullIdentity {
    pub pull: bool,
    pub target: bool,
    pub source: bool,
    pub author: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid =>
    ensures valid <==> observed.pull && observed.target && observed.source && observed.author,
))]
pub fn bound_pull(observed: PullIdentity) -> bool {
    observed.pull && observed.author && observed.target && observed.source
}

#[cfg_attr(verus_keep_ghost, verus_spec(current =>
    ensures current <==> open && base_matches,
))]
pub fn open_at_base(open: bool, base_matches: bool) -> bool {
    open && base_matches
}

#[cfg_attr(verus_keep_ghost, verus_spec(eligible =>
    ensures eligible <==> closed && distinct_base && distinct_head,
))]
pub fn landed_candidate(closed: bool, distinct_base: bool, distinct_head: bool) -> bool {
    closed && distinct_base && distinct_head
}

/// The first migration changes the checker. The activation step enables solution updates.
/// Active topics adopt the fork precheck, its verified revision, then per-run upstream resolution.
#[cfg_attr(not(verus_keep_ghost), derive(Debug, PartialEq, Eq))]
#[derive(Clone, Copy)]
pub enum Checker {
    Original,
    Updates,
    Fork,
    VerifiedFork,
    SiteReview,
    RunUpstream,
    ModuleCache,
    OriginalEvent,
    Publication,
    ReleaseCache,
    IndexCoverage,
    Diagnostics,
    SharedImage,
    Unknown,
}

/// Revisions admitted as the source of a maintenance archive.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed =>
    ensures allowed <==> ((checker matches Checker::Original) || (checker matches Checker::Updates)
        || (checker matches Checker::Fork) || (checker matches Checker::VerifiedFork)
        || (checker matches Checker::SiteReview) || (checker matches Checker::RunUpstream)
        || (checker matches Checker::ModuleCache) || (checker matches Checker::OriginalEvent)
        || (checker matches Checker::Publication) || (checker matches Checker::ReleaseCache)
        || (checker matches Checker::IndexCoverage) || (checker matches Checker::Diagnostics)),
))]
pub fn upgrade_base(checker: Checker) -> bool {
    matches!(
        checker,
        Checker::Original
            | Checker::Updates
            | Checker::Fork
            | Checker::VerifiedFork
            | Checker::SiteReview
            | Checker::RunUpstream
            | Checker::ModuleCache
            | Checker::OriginalEvent
            | Checker::Publication
            | Checker::ReleaseCache
            | Checker::IndexCoverage
            | Checker::Diagnostics
    )
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    ensures
        (result matches Some(Checker::Original)) <==> prior.is_none() && (base matches Checker::Original) && (next.is_none() || next matches Some(Checker::Updates)),
        (result matches Some(Checker::Updates)) <==> (prior matches Some(Checker::Original)) && (base matches Checker::Updates) && (next.is_none() || next matches Some(Checker::Updates)),
        (result matches Some(Checker::Fork)) <==> (prior.is_none() || prior matches Some(Checker::Updates)) && (base matches Checker::Updates) && (next matches Some(Checker::Fork)),
        (result matches Some(Checker::VerifiedFork)) <==> (prior.is_none() || prior matches Some(Checker::Fork)) && (base matches Checker::Fork) && (next matches Some(Checker::VerifiedFork)),
        (result matches Some(Checker::SiteReview)) <==> (prior.is_none() || prior matches Some(Checker::VerifiedFork)) && (base matches Checker::VerifiedFork) && (next matches Some(Checker::SiteReview)),
        (result matches Some(Checker::RunUpstream)) <==> (((prior.is_none() || prior matches Some(Checker::VerifiedFork)) && (base matches Checker::VerifiedFork)) || ((prior.is_none() || prior matches Some(Checker::SiteReview)) && (base matches Checker::SiteReview))) && (next matches Some(Checker::RunUpstream)),
        (result matches Some(Checker::ModuleCache)) <==> (prior.is_none() || prior matches Some(Checker::RunUpstream)) && (base matches Checker::RunUpstream) && (next matches Some(Checker::ModuleCache)),
        (result matches Some(Checker::OriginalEvent)) <==> (((prior.is_none() || prior matches Some(Checker::RunUpstream)) && (base matches Checker::RunUpstream)) || ((prior.is_none() || prior matches Some(Checker::ModuleCache)) && (base matches Checker::ModuleCache))) && (next matches Some(Checker::OriginalEvent)),
        (result matches Some(Checker::ReleaseCache)) <==> (prior.is_none() || prior matches Some(Checker::Publication)) && (base matches Checker::Publication) && (next matches Some(Checker::ReleaseCache)),
        (result matches Some(Checker::IndexCoverage)) <==> (prior.is_none() || prior matches Some(Checker::ReleaseCache)) && (base matches Checker::ReleaseCache) && (next matches Some(Checker::IndexCoverage)),
        (result matches Some(Checker::Diagnostics)) <==> (prior.is_none() || prior matches Some(Checker::IndexCoverage)) && (base matches Checker::IndexCoverage) && (next matches Some(Checker::Diagnostics)),
        (result matches Some(Checker::SharedImage)) <==> (prior.is_none() || prior matches Some(Checker::Diagnostics)) && (base matches Checker::Diagnostics) && (next matches Some(Checker::SharedImage)),
        !(result matches Some(Checker::Publication)),
        !(result matches Some(Checker::Unknown)),
))]
pub fn migration(prior: Option<Checker>, base: Checker, next: Option<Checker>) -> Option<Checker> {
    use Checker::{
        Diagnostics, Fork, IndexCoverage, ModuleCache, Original, OriginalEvent, Publication,
        ReleaseCache, RunUpstream, SharedImage, SiteReview, Updates, VerifiedFork,
    };
    match (prior, base, next) {
        (None, Original, None | Some(Updates)) => Some(Original),
        (Some(Original), Updates, None | Some(Updates)) => Some(Updates),
        (None | Some(Updates), Updates, Some(Fork)) => Some(Fork),
        (None | Some(Fork), Fork, Some(VerifiedFork)) => Some(VerifiedFork),
        (None | Some(VerifiedFork), VerifiedFork, Some(SiteReview)) => Some(SiteReview),
        (None | Some(VerifiedFork), VerifiedFork, Some(RunUpstream)) => Some(RunUpstream),
        (None | Some(SiteReview), SiteReview, Some(RunUpstream)) => Some(RunUpstream),
        (None | Some(RunUpstream), RunUpstream, Some(ModuleCache)) => Some(ModuleCache),
        (None | Some(RunUpstream), RunUpstream, Some(OriginalEvent))
        | (None | Some(ModuleCache), ModuleCache, Some(OriginalEvent)) => Some(OriginalEvent),
        (None | Some(Publication), Publication, Some(ReleaseCache)) => Some(ReleaseCache),
        (None | Some(ReleaseCache), ReleaseCache, Some(IndexCoverage)) => Some(IndexCoverage),
        (None | Some(IndexCoverage), IndexCoverage, Some(Diagnostics)) => Some(Diagnostics),
        (None | Some(Diagnostics), Diagnostics, Some(SharedImage)) => Some(SharedImage),
        _ => None,
    }
}

pub enum ArtifactEvidence {
    Original,
    Unavailable,
    Mismatch,
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    ensures
        (result matches ArtifactEvidence::Original) <==> compatible && has_digest && run_bound,
        (result matches ArtifactEvidence::Unavailable) <==>
            ((!compatible && !in_window) || (compatible && (!has_digest || !run_bound) && unique_name)),
        (result matches ArtifactEvidence::Mismatch) <==>
            ((!compatible && in_window) || (compatible && (!has_digest || !run_bound) && !unique_name)),
))]
pub fn original_artifact(
    compatible: bool,
    has_digest: bool,
    run_bound: bool,
    unique_name: bool,
    in_window: bool,
) -> ArtifactEvidence {
    if compatible {
        if has_digest && run_bound {
            ArtifactEvidence::Original
        } else if unique_name {
            ArtifactEvidence::Unavailable
        } else {
            ArtifactEvidence::Mismatch
        }
    } else if in_window {
        ArtifactEvidence::Mismatch
    } else {
        ArtifactEvidence::Unavailable
    }
}

#[cfg(verus_keep_ghost)]
verus! {
    // Concrete cases exercise the input space of the universal contracts.
    fn receipt_and_merge_witnesses() {
        let push = possible_workflow(Some(Workflow::Topic), Some(Event::Other));
        let topic = possible_workflow(Some(Workflow::Topic), Some(Event::PullTarget));
        assert(!push && topic);

        let proof = publication(true, false, true, true, false);
        let disproof = publication(true, false, true, false, true);
        let upgrade = publication(true, true, true, false, false);
        let unknown = publication(true, false, true, false, false);
        assert(proof matches Publication::Proof);
        assert(disproof matches Publication::Disproof);
        assert(upgrade matches Publication::Maintenance);
        assert(unknown matches Publication::Reject);

        let stale = source_evidence(true, false, true, true, false);
        let fork = source_evidence(true, true, true, true, true);
        assert(stale matches SourceEvidence::Later);
        assert(fork matches SourceEvidence::Conflict);

        let upgrade = migration(Some(Checker::Fork), Checker::Fork, Some(Checker::VerifiedFork));
        let skipped = migration(Some(Checker::Updates), Checker::Fork, Some(Checker::VerifiedFork));
        assert(upgrade matches Some(Checker::VerifiedFork));
        assert(skipped.is_none());
        let rolling = migration(Some(Checker::VerifiedFork), Checker::VerifiedFork, Some(Checker::RunUpstream));
        let rollback = migration(Some(Checker::RunUpstream), Checker::RunUpstream, Some(Checker::VerifiedFork));
        assert(rolling matches Some(Checker::RunUpstream));
        assert(rollback.is_none());

        let cache = migration(None, Checker::Publication, Some(Checker::ReleaseCache));
        let replay = migration(Some(Checker::ReleaseCache), Checker::Publication, Some(Checker::ReleaseCache));
        let rollback = migration(None, Checker::ReleaseCache, Some(Checker::Publication));
        assert(cache matches Some(Checker::ReleaseCache));
        assert(replay.is_none());
        assert(rollback.is_none());

        let blocked = recover_merge(false, true, true);
        let confirmed = recover_merge(true, true, true);
        let eligible = recover_merge(false, false, false);
        assert(blocked matches MergeRecovery::Unknown);
        assert(confirmed matches MergeRecovery::Confirm);
        assert(eligible matches MergeRecovery::Prepare);
    }
}
