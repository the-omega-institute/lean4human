//! Decisions shared by HTTP intake, receipt publication and merge reconciliation.
//! Adapters provide observations from the exact registered repository and attempt.

#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#[cfg(verus_keep_ghost)]
use vstd::{prelude::*, string::StringSliceAdditionalSpecFns};

/// A development topic cannot claim the production identity of the same name.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (repository && id && target)
))]
pub fn staging_paper(repository: bool, id: bool, target: bool) -> bool {
    repository && id && target
}

/// Bind each staging edition to its source and proof. Legacy receipts
/// are confined to production.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (staging == tagged && (!staging || (binding && source && proof && authorship)))
))]
pub fn paper_origin(
    staging: bool,
    tagged: bool,
    binding: bool,
    source: bool,
    proof: bool,
    authorship: bool,
) -> bool {
    staging == tagged && (!staging || (binding && source && proof && authorship))
}

/// The Catalog certifies authorship to Mathesis. For old editions, retain the
/// original archive marker. An author's own deposit must have no such marker.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (if legacy { institution }
           else { approved && ((personal && !has_marker) || (company && institution)) })
))]
pub fn archive_route(
    legacy: bool,
    approved: bool,
    personal: bool,
    has_marker: bool,
    company: bool,
    institution: bool,
) -> bool {
    if legacy {
        return institution;
    }
    approved && ((personal && !has_marker) || (company && institution))
}

/// The authorized first edition and the published archive must both describe
/// the release that the reader is downloading.
#[cfg_attr(verus_keep_ghost, verus_spec(show => ensures
    show == (same_work && first_note && consent && same_pdf && same_source && version_doi)
))]
pub fn published_note(
    same_work: bool,
    first_note: bool,
    consent: bool,
    same_pdf: bool,
    same_source: bool,
    version_doi: bool,
) -> bool {
    same_work && first_note && consent && same_pdf && same_source && version_doi
}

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

#[cfg_attr(verus_keep_ghost, verus_spec(wake =>
    ensures wake <==> completed && (succeeded || skipped || failed) && exact_workflow && pull_target,
))]
pub fn source_review_wakeup(
    completed: bool,
    succeeded: bool,
    skipped: bool,
    failed: bool,
    exact_workflow: bool,
    pull_target: bool,
) -> bool {
    completed && (succeeded || skipped || failed) && exact_workflow && pull_target
}

/// Only a known fork can disambiguate a colliding source-review branch.
#[cfg_attr(verus_keep_ghost, verus_spec(review => ensures
    review <==> completion && prefix &&
        (head.is_none() || head == Some(0u64) || head == Some(repository)),
))]
pub fn source_review_branch(
    completion: bool,
    prefix: bool,
    head: Option<u64>,
    repository: u64,
) -> bool {
    completion
        && prefix
        && match head {
            None | Some(0) => true,
            Some(id) => id == repository,
        }
}

/// Both the waiting publication and the final handoff require the original
/// problem, publication and installation to be bound.
#[cfg_attr(verus_keep_ghost, verus_spec(accept =>
    ensures accept <==> problem && publication && installation,
))]
pub fn early_binding(problem: bool, publication: bool, installation: bool) -> bool {
    problem && publication && installation
}

#[cfg_attr(verus_keep_ghost, verus_spec(accept =>
    ensures accept <==> successful && repository_signed && same_repository && main && push,
))]
pub fn problem_input_wakeup(
    successful: bool,
    repository_signed: bool,
    same_repository: bool,
    main: bool,
    push: bool,
) -> bool {
    successful && repository_signed && same_repository && main && push
}

#[cfg_attr(verus_keep_ghost, verus_spec(keep =>
    ensures keep <==> !repeated && (transport || server || uncertain_read),
))]
pub fn retry_problem_input(
    repeated: bool,
    transport: bool,
    server: bool,
    uncertain_read: bool,
) -> bool {
    !repeated && (transport || server || uncertain_read)
}

/// An outer None ignores the event. An inner None reconciles every open PR.
#[cfg_attr(verus_keep_ghost, verus_spec(scope =>
    ensures
        (scope == Some(None::<u64>)) <==> merged,
        (scope == Some(Some(number))) <==> !merged && (opened || (edited && !text_only)),
        scope.is_none() <==> !merged && !opened && (!edited || text_only),
))]
pub fn pull_work_scope(
    merged: bool,
    opened: bool,
    edited: bool,
    text_only: bool,
    number: u64,
) -> Option<Option<u64>> {
    if merged {
        Some(None)
    } else if opened || (edited && !text_only) {
        Some(Some(number))
    } else {
        None
    }
}

/// A receipt can locate a PR. Only the provider's exact merged PR can confirm it.
#[cfg_attr(verus_keep_ghost, verus_spec(valid =>
    ensures valid <==> expected > 0 && expected == number && closed_and_merged
        && base_matches && head_matches,
))]
pub fn receipt_pull_matches(
    expected: u64,
    number: u64,
    closed_and_merged: bool,
    base_matches: bool,
    head_matches: bool,
) -> bool {
    expected > 0 && expected == number && closed_and_merged && base_matches && head_matches
}

pub enum SourceReviewHead {
    Obsolete,
    AwaitingPull,
    Current,
}

#[cfg_attr(verus_keep_ghost, verus_spec(outcome =>
    ensures
        (outcome matches SourceReviewHead::Obsolete) <==> !event_matches_ref,
        (outcome matches SourceReviewHead::AwaitingPull) <==> event_matches_ref && !pull_matches_ref,
        (outcome matches SourceReviewHead::Current) <==> event_matches_ref && pull_matches_ref,
))]
pub fn source_review_head(event_matches_ref: bool, pull_matches_ref: bool) -> SourceReviewHead {
    match (event_matches_ref, pull_matches_ref) {
        (false, _) => SourceReviewHead::Obsolete,
        (true, false) => SourceReviewHead::AwaitingPull,
        (true, true) => SourceReviewHead::Current,
    }
}

/// Only an identical digest of the previously verified frozen binding and suite can suppress a provider read.
#[cfg_attr(verus_keep_ghost, verus_spec(confirmed =>
    ensures confirmed <==> stored@ == computed@,
))]
pub fn confirmed_source(stored: &String, computed: &String) -> bool {
    String::eq(stored, computed)
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (repository == Some(actual_repository) && number == Some(actual_number) && actual_repository > 0 && actual_number > 0),
))]
pub fn attribution_source(
    repository: Option<u64>,
    number: Option<u64>,
    actual_repository: u64,
    actual_number: u64,
) -> bool {
    repository == Some(actual_repository)
        && number == Some(actual_number)
        && actual_repository > 0
        && actual_number > 0
}

#[cfg_attr(verus_keep_ghost, verus_spec(at => requires delay >= 0, ensures
    at as int == if now as int + delay as int <= i64::MAX { now as int + delay as int } else { i64::MAX as int },
))]
pub fn attribution_retry_at(now: i64, delay: i64) -> i64 {
    now.checked_add(delay).unwrap_or(i64::MAX)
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

/// Only a receipt for the exact protected comparison can describe a paper
/// supplement. A Lean submission can also include a note.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result == if !bound || !has_files || (note_alone && !added_or_modified) {
        None
    } else { Some(note_alone) }
))]
pub fn paper_supplement(
    bound: bool,
    has_files: bool,
    note_alone: bool,
    added_or_modified: bool,
) -> Option<bool> {
    if bound && has_files && (!note_alone || added_or_modified) {
        Some(note_alone)
    } else {
        None
    }
}

pub enum Publication {
    Proof,
    Disproof,
    Recheck,
    Maintenance,
    Reject,
}

#[cfg_attr(verus_keep_ghost, verus_spec(outcome =>
    ensures
        (outcome matches Publication::Proof) <==> same_attempt && !maintenance && !paper_only && proved && !disproved,
        (outcome matches Publication::Disproof) <==> same_attempt && !maintenance && !paper_only && !proved && disproved,
        (outcome matches Publication::Recheck) <==> same_attempt && !maintenance && topic_binding && paper_only && proved != disproved,
        (outcome matches Publication::Maintenance) <==> same_attempt && maintenance && topic_binding && !paper_only,
        (outcome matches Publication::Reject) <==> !same_attempt || (maintenance && !topic_binding) ||
            (paper_only && (!topic_binding || maintenance)) ||
            (!maintenance && proved == disproved),
))]
pub fn publication(
    same_attempt: bool,
    maintenance: bool,
    topic_binding: bool,
    proved: bool,
    disproved: bool,
    paper_only: bool,
) -> Publication {
    if same_attempt {
        if paper_only {
            return if topic_binding && !maintenance && proved != disproved {
                Publication::Recheck
            } else {
                Publication::Reject
            };
        }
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

/// A list observation can only exempt an identified first solver's own open main PR.
#[cfg_attr(verus_keep_ghost, verus_spec(skip => ensures skip ==
    (number > 0 && same_repo && open_main && author > 0 && author == owner),
))]
pub fn listed_owner_pull(
    number: u64,
    same_repo: bool,
    open_main: bool,
    author: u64,
    owner: u64,
) -> bool {
    number > 0 && same_repo && open_main && author > 0 && author == owner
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

#[cfg_attr(verus_keep_ghost, verus_spec(direct =>
    ensures direct <==> matches_head && base_is_parent,
))]
pub fn direct_merge_ancestry(matches_head: bool, base_is_parent: bool) -> bool {
    matches_head && base_is_parent
}

#[cfg_attr(verus_keep_ghost, verus_spec(reuse =>
    ensures reuse <==> (observed_repository matches Some(id) && id == repository) && same_sha,
))]
pub fn reuse_merge_commit(
    repository: u64,
    observed_repository: Option<u64>,
    same_sha: bool,
) -> bool {
    matches!(observed_repository, Some(id) if id == repository) && same_sha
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

#[cfg_attr(verus_keep_ghost, verus_spec(replay => ensures
    replay <==> manual && matches && cooldown_elapsed && !reported && !replayed,
))]
pub fn may_replay_merge(
    manual: bool,
    matches: bool,
    cooldown_elapsed: bool,
    reported: bool,
    replayed: bool,
) -> bool {
    manual && matches && cooldown_elapsed && !reported && !replayed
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
    pub compiler_only: bool,
    pub backend_bound: bool,
    pub axioms_allowed: bool,
    pub sandboxed: bool,
    pub lean_kernel: bool,
    pub log_bound: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid =>
    ensures valid <==> facts.target_bound && facts.solution_bound && facts.toolchain_bound
        && facts.backend_bound && facts.log_bound
        && (if facts.compiler_only {
            facts.axioms_allowed && !facts.sandboxed && !facts.lean_kernel
        } else {
            facts.sandboxed && facts.lean_kernel
        }),
))]
pub fn kernel_evidence(facts: KernelReceipt) -> bool {
    let evidence = if facts.compiler_only {
        facts.axioms_allowed && !facts.sandboxed && !facts.lean_kernel
    } else {
        facts.sandboxed && facts.lean_kernel
    };
    let input_agreement = facts.target_bound && facts.solution_bound && facts.toolchain_bound;
    input_agreement && facts.backend_bound && evidence && facts.log_bound
}

/// A policy-upgrade archive contains its maintenance plan and elaboration. A proof also supplies the kernel log.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == ((maintenance && members == 2) || (!maintenance && members == 3)),
))]
pub(crate) fn receipt_archive_members(maintenance: bool, members: usize) -> bool {
    members == if maintenance { 2 } else { 3 }
}

/// A named artifact entry must be a bounded, non-empty file before the verifier inflates it.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (regular && !symlink && size > 0 && size <= limit),
))]
pub(crate) fn receipt_entry_allowed(regular: bool, symlink: bool, size: u64, limit: u64) -> bool {
    regular && !symlink && size > 0 && size <= limit
}

/// Only the embedded module object may consume the additional proof plan budget.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (modules <= total && modules <= module_limit && total - modules <= json_limit),
))]
pub(crate) fn proof_plan_size_allowed(
    total: usize,
    modules: usize,
    module_limit: usize,
    json_limit: usize,
) -> bool {
    modules <= total && modules <= module_limit && total - modules <= json_limit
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
    ReceiptIndex,
    IndexCoverage,
    Diagnostics,
    SharedImage,
    SixHourProof,
    GeneratedProof,
    Compiler,
    SerializedPublisher,
    SolutionPaper,
    PolymorphicPaper,
    Unknown,
}

/// Revisions admitted as the source of a maintenance archive.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed =>
    ensures allowed <==> ((checker matches Checker::Original) || (checker matches Checker::Updates)
        || (checker matches Checker::Fork) || (checker matches Checker::VerifiedFork)
        || (checker matches Checker::SiteReview) || (checker matches Checker::RunUpstream)
        || (checker matches Checker::ModuleCache) || (checker matches Checker::OriginalEvent)
        || (checker matches Checker::Publication) || (checker matches Checker::ReleaseCache)
        || (checker matches Checker::ReceiptIndex) || (checker matches Checker::IndexCoverage) || (checker matches Checker::Diagnostics)
        || (checker matches Checker::SharedImage) || (checker matches Checker::SixHourProof)
        || (checker matches Checker::Compiler)),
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
            | Checker::ReceiptIndex
            | Checker::IndexCoverage
            | Checker::Diagnostics
            | Checker::SharedImage
            | Checker::SixHourProof
            | Checker::Compiler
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
        (result matches Some(Checker::SixHourProof)) <==> (next matches Some(Checker::SixHourProof)) && (((prior.is_none() || prior matches Some(Checker::SharedImage)) && (base matches Checker::SharedImage)) || (prior.is_none() && (base matches Checker::ReceiptIndex))),
        (result matches Some(Checker::SerializedPublisher)) <==> (prior.is_none() || prior matches Some(Checker::Compiler)) && (base matches Checker::Compiler) && (next matches Some(Checker::SerializedPublisher)),
        !(result matches Some(Checker::GeneratedProof)),
        !(result matches Some(Checker::Compiler)),
        !(result matches Some(Checker::SolutionPaper)),
        !(result matches Some(Checker::PolymorphicPaper)),
        !(result matches Some(Checker::ReceiptIndex)),
        !(result matches Some(Checker::Publication)),
        !(result matches Some(Checker::Unknown)),
))]
pub fn migration(prior: Option<Checker>, base: Checker, next: Option<Checker>) -> Option<Checker> {
    use Checker::{
        Diagnostics, Fork, IndexCoverage, ModuleCache, Original, OriginalEvent, Publication,
        ReceiptIndex, ReleaseCache, RunUpstream, SharedImage, SiteReview, SixHourProof, Updates,
        VerifiedFork,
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
        (None | Some(SharedImage), SharedImage, Some(SixHourProof))
        | (None, ReceiptIndex, Some(SixHourProof)) => Some(SixHourProof),
        (None | Some(Checker::Compiler), Checker::Compiler, Some(Checker::SerializedPublisher)) => {
            Some(Checker::SerializedPublisher)
        }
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

        let proved = publication(true, false, true, true, false, false);
        let disproof = publication(true, false, true, false, true, false);
        let upgrade = publication(true, true, true, false, false, false);
        let unknown = publication(true, false, true, false, false, false);
        let supplement = publication(true, false, true, true, false, true);
        let unbound = publication(true, false, false, true, false, true);
        assert(supplement matches Publication::Recheck);
        assert(unbound matches Publication::Reject);
        assert(proved matches Publication::Proof);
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

#[derive(Clone, Copy)]
pub enum EvidenceId {
    Git,
    Digest,
    Archived,
    Public(bool),
}

#[cfg(verus_keep_ghost)]
verus! {
    pub open spec fn format_width(form: EvidenceId, n: nat) -> bool {
        match form {
            EvidenceId::Git => n == 40 || n == 64,
            EvidenceId::Digest => n == 64,
            EvidenceId::Archived => 1 <= n <= 20,
            EvidenceId::Public(fits) => fits && 1 <= n <= 20,
        }
    }
    pub open spec fn format_byte(form: EvidenceId, pos: int, b: u8) -> bool {
        match form {
            EvidenceId::Git | EvidenceId::Digest => 48 <= b <= 57 || 97 <= b <= 102,
            _ => 48 <= b <= 57 && (pos != 0 || b != 48),
        }
    }

}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == format_byte(form, i as int, b)))]
fn evidence_byte(form: EvidenceId, i: usize, b: u8) -> bool {
    match form {
        EvidenceId::Git | EvidenceId::Digest => matches!(b,48..=57 | 97..=102),
        _ => (48..=57).contains(&b) && (i != 0 || b != 48),
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (format_width(form, s.spec_bytes().len())
        && (forall|i:int| 0 <= i < s.spec_bytes().len() ==> format_byte(form, i, #[trigger] s.spec_bytes()[i]))
    ),
))]
pub fn evidence_id(form: EvidenceId, s: &str) -> bool {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let width = match form {
        EvidenceId::Git => len == 40 || len == 64,
        EvidenceId::Digest => len == 64,
        EvidenceId::Archived => (1..=20).contains(&len),
        EvidenceId::Public(fits) => fits && (1..=20).contains(&len),
    };
    if !width {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(invariant
        i <= len, len == bytes@.len(), bytes@ == s.spec_bytes(),
        format_width(form, len as nat),
        forall|k:int| 0 <= k < i ==> format_byte(form, k, #[trigger] bytes@[k]),
        decreases len-i,
    ))]
    while i < len {
        if !evidence_byte(form, i, bytes[i]) {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (status == 408 || status == 429 || status == 500
        || status == 502 || status == 503 || status == 504)))]
pub fn temporary_provider_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (https && port == Some(443u16) && !credentials && !fragment && storage_domain)))]
pub fn artifact_host(
    https: bool,
    port: Option<u16>,
    credentials: bool,
    fragment: bool,
    storage_domain: bool,
) -> bool {
    https && port == Some(443u16) && !credentials && !fragment && storage_domain
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (so_far as int + chunk <= limit)))]
pub fn chunk_fits(so_far: usize, chunk: usize, limit: usize) -> bool {
    so_far <= limit && chunk <= limit - so_far
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (id > 0 && !expired && 1 <= size <= limit
    && digest != Some(false) && run != Some(false))))]
pub fn artifact_compatible(
    id: u64,
    expired: bool,
    size: usize,
    limit: usize,
    digest: Option<bool>,
    run: Option<bool>,
) -> bool {
    id != 0
        && !expired
        && (1..=limit).contains(&size)
        && digest.unwrap_or(true)
        && run.unwrap_or(true)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (source && upstream && suite && artifact && digest && inputs)))]
pub fn receipt_evidence(
    source: bool,
    upstream: bool,
    suite: bool,
    artifact: bool,
    digest: bool,
    inputs: bool,
) -> bool {
    source && upstream && suite && artifact && digest && inputs
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (repo && installation && target && digest && baseline && citation != Some(false))))]
pub fn catalog_receipt(
    repo: bool,
    installation: bool,
    target: bool,
    digest: bool,
    baseline: bool,
    citation: Option<bool>,
) -> bool {
    repo && installation && target && digest && baseline && citation.unwrap_or(true)
}

/// Authorize sharing only immutable bytes for the repository bound to the proof token.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (repository != 0 && token_repository == repository &&
        format_width(EvidenceId::Git, revision.spec_bytes().len()) &&
        (forall|i:int| 0 <= i < revision.spec_bytes().len() ==>
            format_byte(EvidenceId::Git, i, #[trigger] revision.spec_bytes()[i]))),
))]
pub(crate) fn pinned_registry(token_repository: u64, repository: u64, revision: &str) -> bool {
    repository != 0 && token_repository == repository && evidence_id(EvidenceId::Git, revision)
}

/// Keep the original provider error across an actor hop. Unavailable mailboxes
/// leave a retryable receipt, including during a rolling deployment.
#[cfg_attr(verus_keep_ghost, verus_spec(out => ensures
    out.spec_bytes() == (if reason.spec_bytes() == "github_unavailable".spec_bytes()
        || reason.spec_bytes() == "github_response_too_large".spec_bytes()
        || reason.spec_bytes() == "invalid_github_response".spec_bytes() {
        reason.spec_bytes()
    } else {
        "github_temporarily_unavailable".spec_bytes()
    }),
))]
pub fn registry_read_reason(reason: &str) -> &'static str {
    if same_text(reason, "github_unavailable") {
        "github_unavailable"
    } else if same_text(reason, "github_response_too_large") {
        "github_response_too_large"
    } else if same_text(reason, "invalid_github_response") {
        "invalid_github_response"
    } else {
        "github_temporarily_unavailable"
    }
}

#[cfg(not(verus_keep_ghost))]
pub(crate) const TITLE_ERRATUM: &str = "topic_title_erratum_verified";
#[cfg(not(verus_keep_ghost))]
pub(crate) const POLICY_UPGRADE: &str = "topic_policy_upgrade_verified";

#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result.is_some() == (raw.spec_bytes() == "topic_title_erratum_verified".spec_bytes() || raw.spec_bytes() == "topic_policy_upgrade_verified".spec_bytes()),
    result matches Some(value) ==> value.spec_bytes() == raw.spec_bytes(),
))]
pub(crate) fn maintenance_verdict(raw: &str) -> Option<&'static str> {
    if same_text(raw, "topic_policy_upgrade_verified") {
        Some("topic_policy_upgrade_verified")
    } else if same_text(raw, "topic_title_erratum_verified") {
        Some("topic_title_erratum_verified")
    } else {
        None
    }
}

/// Compare the complete UTF-8 representation of fixed protocol identifiers.
#[cfg_attr(verus_keep_ghost, verus_spec(matches => ensures matches == (left.spec_bytes() == right.spec_bytes())))]
fn same_text(left: &str, right: &str) -> bool {
    let a = left.as_bytes();
    let b = right.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(invariant
        a@.len() == b@.len(), i <= a@.len(), a@ == left.spec_bytes(), b@ == right.spec_bytes(),
        forall|k:int| 0 <= k < i ==> #[trigger] a@[k] == b@[k], decreases a@.len()-i,
    ))]
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof! { assert(a@ == b@); }
    true
}

#[cfg_attr(
    not(verus_keep_ghost),
    derive(serde::Deserialize, serde::Serialize, utoipa::ToSchema)
)]
#[cfg_attr(not(verus_keep_ghost), serde(rename_all = "lowercase"))]
#[derive(Clone, Copy)]
#[cfg_attr(not(verus_keep_ghost), derive(PartialEq, Eq))]
pub(crate) enum ProofVerdict {
    Proved,
    Disproved,
}

#[cfg_attr(verus_keep_ghost, verus_spec(v => ensures
        (v matches Some(ProofVerdict::Proved)) == (value.spec_bytes() == "proved".spec_bytes()),
        (v matches Some(ProofVerdict::Disproved)) == (value.spec_bytes() == "disproved".spec_bytes() && value.spec_bytes() != "proved".spec_bytes()),
    ))]
pub(crate) fn parse_verdict(value: &str) -> Option<ProofVerdict> {
    if same_text(value, "proved") {
        Some(ProofVerdict::Proved)
    } else if same_text(value, "disproved") {
        Some(ProofVerdict::Disproved)
    } else {
        None
    }
}

impl ProofVerdict {
    #[cfg_attr(verus_keep_ghost, verus_spec(s => ensures
        s == if self is Proved { "proved" } else { "disproved" },
    ))]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Proved => "proved",
            Self::Disproved => "disproved",
        }
    }
}

#[cfg_attr(
    not(verus_keep_ghost),
    derive(Clone, Default, serde::Deserialize, serde::Serialize, utoipa::ToSchema)
)]
#[cfg_attr(not(verus_keep_ghost), serde(rename_all = "camelCase"))]
pub(crate) struct ProofHonorsTotals {
    pub(crate) accepted_solutions: u64,
    pub(crate) formalizations: u64,
    pub(crate) open_resolutions: u64,
    pub(crate) uncategorized: u64,
    pub(crate) other_source_forms: u64,
    pub(crate) proved: u64,
    pub(crate) disproved: u64,
}

impl ProofHonorsTotals {
    /// Increment a single board bucket, its explicit-other subset and its verdict together.
    #[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
        result.is_some() == (self.accepted_solutions < u64::MAX &&
            (!formal || self.formalizations < u64::MAX) &&
            (formal || !open || self.open_resolutions < u64::MAX) &&
            (formal || open || self.uncategorized < u64::MAX) &&
            (formal || open || !other || self.other_source_forms < u64::MAX) &&
            ((verdict is Disproved) || self.proved < u64::MAX) &&
            ((verdict is Proved) || self.disproved < u64::MAX)),
        result matches Some(next) ==> (
            next.accepted_solutions as int == self.accepted_solutions as int + 1 &&
            next.formalizations as int == self.formalizations as int + if formal { 1int } else { 0int } &&
            next.open_resolutions as int == self.open_resolutions as int + if !formal && open { 1int } else { 0int } &&
            next.uncategorized as int == self.uncategorized as int + if !formal && !open { 1int } else { 0int } &&
            next.other_source_forms as int == self.other_source_forms as int + if !formal && !open && other { 1int } else { 0int } &&
            next.proved as int == self.proved as int + if verdict is Proved { 1int } else { 0int } &&
            next.disproved as int == self.disproved as int + if verdict is Disproved { 1int } else { 0int }),
        result matches Some(next) ==> (
            (self.formalizations as int + self.open_resolutions + self.uncategorized == self.accepted_solutions
                ==> next.formalizations as int + next.open_resolutions + next.uncategorized == next.accepted_solutions) &&
            (self.other_source_forms <= self.uncategorized ==> next.other_source_forms <= next.uncategorized) &&
            (self.proved as int + self.disproved == self.accepted_solutions
                ==> next.proved as int + next.disproved == next.accepted_solutions)),
    ))]
    pub(crate) fn checked_add(
        &self,
        formal: bool,
        open: bool,
        other: bool,
        verdict: ProofVerdict,
    ) -> Option<Self> {
        Some(Self {
            accepted_solutions: self.accepted_solutions.checked_add(1)?,
            formalizations: self.formalizations.checked_add(formal as u64)?,
            open_resolutions: self
                .open_resolutions
                .checked_add((!formal && open) as u64)?,
            uncategorized: self.uncategorized.checked_add((!formal && !open) as u64)?,
            other_source_forms: self
                .other_source_forms
                .checked_add((!formal && !open && other) as u64)?,
            proved: self
                .proved
                .checked_add(matches!(verdict, ProofVerdict::Proved) as u64)?,
            disproved: self
                .disproved
                .checked_add(matches!(verdict, ProofVerdict::Disproved) as u64)?,
        })
    }
}

/// A signed completion may reach the inbox before its REST representation is complete.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result.is_ok() == (completed && success == Some(true)),
    result matches Err(reason) ==> reason.spec_bytes() == (
        if (completed && success.is_none()) || (!completed && active) {
            "run_completion_pending".spec_bytes()
        } else {
            "run_not_successful".spec_bytes()
        }),
))]
pub(crate) fn run_completion(
    completed: bool,
    active: bool,
    success: Option<bool>,
) -> Result<(), &'static str> {
    if completed && success == Some(true) {
        Ok(())
    } else if (completed && success.is_none()) || (!completed && active) {
        Err("run_completion_pending")
    } else {
        Err("run_not_successful")
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (reason.spec_bytes() == "installation_read_temporarily_unavailable".spec_bytes()
    || reason.spec_bytes() == "github_temporarily_unavailable".spec_bytes()
    || reason.spec_bytes() == "run_completion_pending".spec_bytes()
    || reason.spec_bytes() == "workflow_source_pending".spec_bytes()
    || reason.spec_bytes() == "artifact_upload_pending".spec_bytes()
    || reason.spec_bytes() == "artifact_unavailable".spec_bytes()
    || reason.spec_bytes() == "main_activity_pending".spec_bytes()
    || reason.spec_bytes() == "merge_candidate_pending".spec_bytes()
    || reason.spec_bytes() == "proof_merge_in_progress".spec_bytes()
    || reason.spec_bytes() == "proof_merge_outcome_unknown".spec_bytes()
    || reason.spec_bytes() == "proof_merge_checks_pending".spec_bytes()),))]
pub(crate) fn retryable(reason: &str) -> bool {
    same_text(reason, "installation_read_temporarily_unavailable")
        || same_text(reason, "github_temporarily_unavailable")
        || same_text(reason, "run_completion_pending")
        || same_text(reason, "workflow_source_pending")
        || same_text(reason, "artifact_upload_pending")
        || same_text(reason, "artifact_unavailable")
        || same_text(reason, "main_activity_pending")
        || same_text(reason, "merge_candidate_pending")
        || same_text(reason, "proof_merge_in_progress")
        || same_text(reason, "proof_merge_outcome_unknown")
        || same_text(reason, "proof_merge_checks_pending")
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (independent && pull)))]
pub fn capture_source(independent: bool, pull: bool) -> bool {
    independent && pull
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (topic && target)))]
pub fn topic_workflow(topic: bool, target: bool) -> bool {
    topic && target
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (base_matches && merge_base_matches && complete)))]
pub fn upgrade_trees(base_matches: bool, merge_base_matches: bool, complete: bool) -> bool {
    base_matches && merge_base_matches && complete
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (count == expected && entries_match)))]
pub fn upgrade_paths(count: usize, expected: usize, entries_match: bool) -> bool {
    count == expected && entries_match
}

/// The protected pre-installation merge selects one whole registration. Never
/// accept a tree, publisher or workflow taken from a different registration.
#[derive(Clone, Copy)]
pub(crate) struct Recovery {
    repository: u64,
    slug: &'static str,
    base: &'static str,
    tree: &'static str,
    checker: Checker,
    pub(crate) publisher: Publisher,
}

#[cfg_attr(verus_keep_ghost, verus_spec)]
const TOPIC_6285: Recovery = Recovery {
    repository: 1492273152,
    slug:
        "lean4human/L4H-20261211-061833-6285-TwoMoveZeroSumScoresEqualAntagonisticPayoffDifferences",
    base: "953ab7ac4c304fe4e72b87cd803cca2fc208d415",
    tree: "22621fa9233a6e80dfdb02633e6245e688d5a79b",
    checker: Checker::SixHourProof,
    publisher: Publisher {
        revision: "d832787af26e4f2ea4a262b93ab60abdcec4e8cf",
        workflow: "b186239e5672b5f8399cee09d6840b85efc2b52fe3206d7104619778b084f501",
    },
};

// Mathesis #372 renders one identical publisher for these four original executions.
#[cfg_attr(verus_keep_ghost, verus_spec)]
const PUBLISHER_372: Publisher = Publisher {
    revision: "5d4edd9bc6e87e891e758a93c079aec93b2d19ad",
    workflow: "cc3f1eb69462243960f53c1942f70dd114a16b42dbedd588c3ece2ad9b536eca",
};

#[derive(Clone, Copy)]
pub(crate) struct Publisher {
    pub(crate) revision: &'static str,
    workflow: &'static str,
}

// Mathesis #334 renders the same publisher for these four original attempts.
#[cfg_attr(verus_keep_ghost, verus_spec)]
const PUBLISHER_334: Publisher = Publisher {
    revision: "f8074e8b3f4a194b45fe0caf16d781c6008d9d2b",
    workflow: "a6e8caba4507aecc3d8f20d7a33824169f74711c4a0e731728a9b87649760ea0",
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const TOPIC_70B8: Recovery = Recovery {
    repository: 1491525814,
    slug: "lean4human/L4H-20261210-155723-70B8-oeis-a378252-running-sum-residue-zero",
    base: "9386e33bb076a5b92098bba1745d588b2d1e8a49",
    tree: "cb774ea6ef5d053a6a0cde286feb1ba73ed80be4",
    checker: Checker::GeneratedProof,
    publisher: PUBLISHER_334,
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const TOPIC_3ED5: Recovery = Recovery {
    repository: 1491577075,
    slug:
        "lean4human/L4H-20261210-164038-3ED5-oeis-a381670-compositional-square-dyadic-denominators",
    base: "a3d2229936a89f289d4364fc3d3cae5e83245f59",
    tree: "d79fd18ea7a380f13fc3adc9f1adc2bbe2f534d9",
    checker: Checker::GeneratedProof,
    publisher: PUBLISHER_334,
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const TOPIC_FB82: Recovery = Recovery {
    repository: 1491258450,
    slug: "lean4human/L4H-20261210-121420-FB82-HannaOEISA396099PeriodFour",
    base: "5b565a8c9ce37cda57ca75b342fbb60f9a8dddde",
    tree: "8fd3ee1281c4c5a7c902cda2601e210f71b7b00f",
    checker: Checker::GeneratedProof,
    publisher: PUBLISHER_334,
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const TOPIC_4309: Recovery = Recovery {
    repository: 1491259122,
    slug: "lean4human/L4H-20261210-121459-4309-oeis-a396794-triple-iterate-product-mod-four",
    base: "7693658a2c2bfe17b2e0a73225aed10c8caf55b4",
    tree: "c3468fe3da9b2a1cfd1bb143d6edb14f88187ee1",
    checker: Checker::GeneratedProof,
    publisher: PUBLISHER_334,
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const TOPIC_BDE6: Recovery = Recovery {
    repository: 1493350753,
    slug: "lean4human/L4H-20261212-005423-BDE6-GenericKirkwoodDiracMarginalEntropyGap",
    base: "f580907b7b6c0f99ab4b30c501011fc65fe881ee",
    tree: "74b92f3d296f20bda385433d01b703433dc64b59",
    checker: Checker::SixHourProof,
    publisher: PUBLISHER_372,
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const TOPIC_EC25: Recovery = Recovery {
    repository: 1493305551,
    slug: "lean4human/L4H-20261211-234511-EC25-BeamSplitterUnitaryDesignAtVarianceScale",
    base: "45caa845f56a1bf91a4830b17d07c472bcb5a07f",
    tree: "06b8dd71ef14cc2afe282d1162220ff8c516e8d2",
    checker: Checker::SixHourProof,
    publisher: PUBLISHER_372,
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const TOPIC_AFE0: Recovery = Recovery {
    repository: 1493306235,
    slug: "lean4human/L4H-20261211-234612-AFE0-PolynomialRepetitionsForBeamSplitterUnitaryDesign",
    base: "7a3e35db4270409ce3f1cd8b341b83df72b7d067",
    tree: "20743e102522bce5bfe0054950750292363009fb",
    checker: Checker::SixHourProof,
    publisher: PUBLISHER_372,
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const TOPIC_3660: Recovery = Recovery {
    repository: 1493304759,
    slug: "lean4human/L4H-20261211-234406-3660-HaarMomentAndStochasticGapEquivalence",
    base: "feb81d19c27c3a2cddab9ec8aab2f6ab5a11370c",
    tree: "d8d81ff60c1219c3716ad48180fee4d5cf5af82a",
    checker: Checker::SixHourProof,
    publisher: PUBLISHER_372,
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const STAGING_TOPIC_5C7C: Recovery = Recovery {
    repository: 1494949400,
    slug: "lean4human-staging/L4H-20261213-113405-5C7C-AdditiveDisplacementForSignedIntervals",
    base: "f23c6d84963b152f2831f1ad78c9c0921defbaf1",
    tree: "940415dbf667564b83e3bb0b94c7eefb33b9a80f",
    checker: Checker::SolutionPaper,
    publisher: PUBLISHER_334,
};

#[cfg(verus_keep_ghost)]
verus! {
    spec fn registered(base: &str) -> Option<Recovery> {
        if base.spec_bytes() == TOPIC_6285.base.spec_bytes() { Some(TOPIC_6285) }
        else if base.spec_bytes() == TOPIC_70B8.base.spec_bytes() { Some(TOPIC_70B8) }
        else if base.spec_bytes() == TOPIC_3ED5.base.spec_bytes() { Some(TOPIC_3ED5) }
        else if base.spec_bytes() == TOPIC_FB82.base.spec_bytes() { Some(TOPIC_FB82) }
        else if base.spec_bytes() == TOPIC_4309.base.spec_bytes() { Some(TOPIC_4309) }
        else if base.spec_bytes() == TOPIC_BDE6.base.spec_bytes() { Some(TOPIC_BDE6) }
        else if base.spec_bytes() == TOPIC_EC25.base.spec_bytes() { Some(TOPIC_EC25) }
        else if base.spec_bytes() == TOPIC_AFE0.base.spec_bytes() { Some(TOPIC_AFE0) }
        else if base.spec_bytes() == TOPIC_3660.base.spec_bytes() { Some(TOPIC_3660) }
        else if base.spec_bytes() == STAGING_TOPIC_5C7C.base.spec_bytes() { Some(STAGING_TOPIC_5C7C) }
        else { None }
    }

    spec fn registered_recovery_checker(base: &str, checker: Checker) -> bool {
        registered(base) matches Some(pin) && (
            (pin.checker == Checker::SixHourProof && checker == Checker::SixHourProof)
            || (pin.checker == Checker::GeneratedProof && checker == Checker::GeneratedProof)
            || (pin.checker == Checker::SolutionPaper && checker == Checker::SolutionPaper)
        )
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures result == registered(base)))]
pub(crate) fn recovery(base: &str) -> Option<Recovery> {
    if same_text(base, TOPIC_6285.base) {
        Some(TOPIC_6285)
    } else if same_text(base, TOPIC_70B8.base) {
        Some(TOPIC_70B8)
    } else if same_text(base, TOPIC_3ED5.base) {
        Some(TOPIC_3ED5)
    } else if same_text(base, TOPIC_FB82.base) {
        Some(TOPIC_FB82)
    } else if same_text(base, TOPIC_4309.base) {
        Some(TOPIC_4309)
    } else if same_text(base, TOPIC_BDE6.base) {
        Some(TOPIC_BDE6)
    } else if same_text(base, TOPIC_EC25.base) {
        Some(TOPIC_EC25)
    } else if same_text(base, TOPIC_AFE0.base) {
        Some(TOPIC_AFE0)
    } else if same_text(base, TOPIC_3660.base) {
        Some(TOPIC_3660)
    } else if same_text(base, STAGING_TOPIC_5C7C.base) {
        Some(STAGING_TOPIC_5C7C)
    } else {
        None
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(matches_pin => ensures
    matches_pin == registered_recovery_checker(base, checker),
))]
fn recovery_checker_matches(base: &str, checker: Checker) -> bool {
    matches!(recovery(base), Some(pin)
        if matches!((pin.checker, checker),
            (Checker::SixHourProof, Checker::SixHourProof)
            | (Checker::GeneratedProof, Checker::GeneratedProof)
            | (Checker::SolutionPaper, Checker::SolutionPaper)))
}

/// The generated-proof revision is not a migration source. Never equate it
/// with an unrelated revision that also lacks a migration entry.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result == if revision.spec_bytes() == generated.spec_bytes() {
        Checker::GeneratedProof
    } else if ordinary == Checker::SixHourProof || ordinary == Checker::SolutionPaper {
        ordinary
    } else {
        Checker::Unknown
    },
))]
pub(crate) fn recovery_checker(revision: &str, generated: &str, ordinary: Checker) -> Checker {
    if same_text(revision, generated) {
        Checker::GeneratedProof
    } else {
        match ordinary {
            Checker::SixHourProof | Checker::SolutionPaper => ordinary,
            _ => Checker::Unknown,
        }
    }
}

/// The generated checker is eligible here only to install both recovery files.
/// Do not let an ordinary title or registry edit inherit this exception.
#[cfg_attr(verus_keep_ghost, verus_spec(route => ensures
    route == if additions { Some(true) }
        else if checker == Checker::GeneratedProof { None }
        else { Some(false) },
))]
pub(crate) fn recovery_route(checker: Checker, additions: bool) -> Option<bool> {
    if additions {
        Some(true)
    } else if matches!(checker, Checker::GeneratedProof) {
        None
    } else {
        Some(false)
    }
}

/// The dedicated plan is checked against the original admission registry.
/// A later installation must still validate the unchanged protected registry.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (registered(base) matches Some(pin) && pin.repository == repository
        && slug.spec_bytes() == pin.slug.spec_bytes() && author == 1593871
        && registered_recovery_checker(base, checker)
        && (checker == Checker::SolutionPaper
            || (checker == Checker::GeneratedProof && original == Checker::SixHourProof))),
))]
pub(crate) fn recovery_plan(
    repository: u64,
    slug: &str,
    base: &str,
    checker: Checker,
    author: u64,
    original: Checker,
) -> bool {
    (matches!(checker, Checker::SolutionPaper)
        || matches!(
            (checker, original),
            (Checker::GeneratedProof, Checker::SixHourProof)
        ))
        && recovery_origin(repository, base, checker, author)
        && recovery_repository(repository, slug, base)
}

/// Identity carried by the archived PR binding, even before a live repository lookup.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (registered(base) matches Some(pin) && pin.repository == repository
        && author == 1593871 && registered_recovery_checker(base, checker)),
))]
pub(crate) fn recovery_origin(repository: u64, base: &str, checker: Checker, author: u64) -> bool {
    author == 1593871
        && recovery_checker_matches(base, checker)
        && matches!(recovery(base), Some(pin) if pin.repository == repository)
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (registered(base) matches Some(pin) && pin.repository == repository
        && slug.spec_bytes() == pin.slug.spec_bytes()),
))]
pub(crate) fn recovery_repository(repository: u64, slug: &str, base: &str) -> bool {
    matches!(recovery(base), Some(pin) if pin.repository == repository && same_text(slug, pin.slug))
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (registered(base) matches Some(pin) && pin.repository == repository
        && slug.spec_bytes() == pin.slug.spec_bytes() && author == 1593871 && unchanged_registry
        && registered_recovery_checker(base, checker)),
))]
pub(crate) fn recovery_install(
    repository: u64,
    slug: &str,
    base: &str,
    checker: Checker,
    author: u64,
    unchanged_registry: bool,
) -> bool {
    unchanged_registry
        && recovery_origin(repository, base, checker, author)
        && recovery_repository(repository, slug, base)
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (maintenance && origin && bound_pull && protected_source
        && exclusive && valid_history),
))]
pub(crate) fn recovery_citation(
    maintenance: bool,
    origin: bool,
    bound_pull: bool,
    protected_source: bool,
    exclusive: bool,
    valid_history: bool,
) -> bool {
    maintenance && origin && bound_pull && protected_source && exclusive && valid_history
}

/// Digest of the exact Mathesis paper-recovery-workflow output for this base.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (registered(base) matches Some(pin) && digest.spec_bytes() == pin.publisher.workflow.spec_bytes()),
))]
pub(crate) fn recovery_workflow_digest(base: &str, digest: &str) -> bool {
    matches!(recovery(base), Some(pin) if same_text(digest, pin.publisher.workflow))
}

/// Only the reviewed downstream registration for the recovery workflow is admitted.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (digest.spec_bytes() == "8e93dcd9284a7a1b968a8d3ed1ea9d327bdff04e3ba97e34959f8951e6dc46b8".spec_bytes()),
))]
pub(crate) fn recovery_filemap_digest(digest: &str) -> bool {
    same_text(
        digest,
        "8e93dcd9284a7a1b968a8d3ed1ea9d327bdff04e3ba97e34959f8951e6dc46b8",
    )
}

/// Admission and merge replay must identify the same reviewed tree.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (registered(base) matches Some(pin) && single_base_parent
        && tree.spec_bytes() == pin.tree.spec_bytes()),
))]
pub(crate) fn recovery_commit(base: &str, tree: &str, single_base_parent: bool) -> bool {
    single_base_parent && matches!(recovery(base), Some(pin) if same_text(tree, pin.tree))
}

/// Each reviewed layer path must change to the blob named by the comparison.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (modified && before.spec_bytes() != after.spec_bytes()
        && after.spec_bytes() == compared.spec_bytes()),
))]
pub(crate) fn recovery_layer_file(
    before: &str,
    after: &str,
    compared: &str,
    modified: bool,
) -> bool {
    modified && !same_text(before, after) && same_text(after, compared)
}

/// The pinned direct commit adds two byte-checked files and changes only the reviewed layer.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (pinned_direct_commit && workflow_added && filemap_added && exact_layer_update
        && workflow_digest_matches && filemap_digest_matches),
))]
pub(crate) fn recovery_delta(
    pinned_direct_commit: bool,
    workflow_added: bool,
    filemap_added: bool,
    exact_layer_update: bool,
    workflow_digest_matches: bool,
    filemap_digest_matches: bool,
) -> bool {
    pinned_direct_commit
        && workflow_added
        && filemap_added
        && exact_layer_update
        && workflow_digest_matches
        && filemap_digest_matches
}

/// A recovery receipt cannot migrate the checker or double as a template authorization.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (registered_recovery_checker(base, checker) && publisher_matches
        && exclusive && next_matches && prior_matches),
))]
pub(crate) fn recovery_history(
    base: &str,
    checker: Checker,
    publisher_matches: bool,
    exclusive: bool,
    next_matches: bool,
    prior_matches: bool,
) -> bool {
    recovery_checker_matches(base, checker)
        && publisher_matches
        && exclusive
        && next_matches
        && prior_matches
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (checker == Checker::OriginalEvent || checker == Checker::Publication || checker == Checker::SixHourProof)
))]
pub fn managed_template_checker(checker: Checker) -> bool {
    matches!(
        checker,
        Checker::OriginalEvent | Checker::Publication | Checker::SixHourProof
    )
}

/// The latest template can replace engineering files only. The portal verifies
/// the repository-specific registry and FILEMAP bytes separately.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed =>
    ensures allowed <==> if projected { true }
        else if owned || !official { unchanged } else { matches_official },
))]
pub fn official_file(
    projected: bool,
    owned: bool,
    official: bool,
    unchanged: bool,
    matches_official: bool,
) -> bool {
    projected
        || if owned || !official {
            unchanged
        } else {
            matches_official
        }
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed =>
    ensures allowed <==> registered && (migration || requested),
))]
pub fn maintenance_source(registered: bool, migration: bool, requested: bool) -> bool {
    registered && (migration || requested)
}

#[cfg_attr(verus_keep_ghost, verus_spec(required => ensures
    required == (checker == Checker::Compiler || checker == Checker::SerializedPublisher
        || checker == Checker::SolutionPaper || checker == Checker::PolymorphicPaper)
))]
pub fn compiler_only(checker: Checker) -> bool {
    matches!(checker, Checker::Compiler | Checker::SerializedPublisher) || portal_checker(checker)
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == ((checker == Checker::OriginalEvent || checker == Checker::Publication || checker == Checker::SixHourProof
        || checker == Checker::Compiler || checker == Checker::SerializedPublisher
        || checker == Checker::SolutionPaper || checker == Checker::PolymorphicPaper)
        && release_valid && next_matches && prior_matches)
))]
pub fn managed_template_receipt(
    checker: Checker,
    release_valid: bool,
    next_matches: bool,
    prior_matches: bool,
) -> bool {
    // Explicit template requests were verified against the official tree.
    // Reading their receipts does not opt these revisions into legacy overlays.
    (managed_template_checker(checker) || compiler_only(checker))
        && release_valid
        && next_matches
        && prior_matches
}

#[cfg_attr(verus_keep_ghost, verus_spec(accept => ensures
    accept == (paths_match && filemap_matches)
))]
pub fn managed_snapshot(paths_match: bool, filemap_matches: bool) -> bool {
    paths_match && filemap_matches
}

#[cfg_attr(verus_keep_ghost, verus_spec(next => ensures
    remaining == 0 ==> next.is_none(),
    remaining > 0 ==> next == Some((remaining - 1) as u8),
))]
pub fn spend_official_request(remaining: u8) -> Option<u8> {
    if remaining == 0 {
        None
    } else {
        Some(remaining - 1)
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (publication && expected_path && absent_in_template_base && regular && installed)
))]
pub fn managed_file_addition(
    publication: bool,
    expected_path: bool,
    absent_in_template_base: bool,
    regular: bool,
    installed: bool,
) -> bool {
    publication && expected_path && absent_in_template_base && regular && installed
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (source && old_blob && new_blob && same_mode && regular && installed)))]
pub fn managed_file(
    source: bool,
    old_blob: bool,
    new_blob: bool,
    same_mode: bool,
    regular: bool,
    installed: bool,
) -> bool {
    source && old_blob && new_blob && same_mode && regular && installed
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (changed && complete)))]
pub fn managed_release(changed: bool, complete: bool) -> bool {
    changed && complete
}

pub enum VersionLine {
    Preserve,
    Replace,
    Duplicate,
}
#[cfg_attr(verus_keep_ghost, verus_spec(line => ensures
    (line is Preserve) == (!template || !assignment), (line is Replace) == (template && assignment && !changed),
    (line is Duplicate) == (template && assignment && changed),
))]
pub fn version_line(template: bool, assignment: bool, changed: bool) -> VersionLine {
    if !template || !assignment {
        VersionLine::Preserve
    } else if changed {
        VersionLine::Duplicate
    } else {
        VersionLine::Replace
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (unchanged || managed)))]
pub fn manifest_entry(unchanged: bool, managed: bool) -> bool {
    unchanged || managed
}

/// A webhook byte is interpreted as JSON structure only outside a quoted string.
#[derive(Clone, Copy)]
pub struct Nesting {
    pub depth: usize,
    pub quoted: bool,
    pub escaped: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(next => ensures
    next.is_none() == (!state.quoted && (((b == 123 || b == 91) && state.depth >= limit)
        || ((b == 125 || b == 93) && state.depth == 0))),
    next matches Some(n) ==> n.depth as int == state.depth as int +
        if !state.quoted && (b == 123 || b == 91) { 1 } else if !state.quoted && (b == 125 || b == 93) { -1 } else { 0 },
    next matches Some(n) ==> n.quoted == (if state.quoted { state.escaped || b != 34 } else { b == 34 }),
    next matches Some(n) ==> n.escaped == (state.quoted && !state.escaped && b == 92),
))]
pub fn nesting(state: Nesting, b: u8, limit: usize) -> Option<Nesting> {
    let mut depth = state.depth;
    if !state.quoted {
        if b == 123 || b == 91 {
            if depth >= limit {
                return None;
            }
            depth += 1;
        } else if b == 125 || b == 93 {
            if depth == 0 {
                return None;
            }
            depth -= 1;
        }
    }
    Some(Nesting {
        depth,
        quoted: if state.quoted {
            state.escaped || b != 34
        } else {
            b == 34
        },
        escaped: state.quoted && !state.escaped && b == 92,
    })
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (path && repo &&
    (url_absent || pinned || (allow_unpinned && has_reference)))))]
pub fn source_file(
    path: bool,
    repo: bool,
    url_absent: bool,
    pinned: bool,
    allow_unpinned: bool,
    has_reference: bool,
) -> bool {
    path && repo && (url_absent || pinned || (allow_unpinned && has_reference))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == ((legacy && known_release && original_checker)
    || (topic && workflow_sha && registered_checker))))]
pub fn trusted_workflow(
    legacy: bool,
    topic: bool,
    known_release: bool,
    original_checker: bool,
    workflow_sha: bool,
    registered_checker: bool,
) -> bool {
    (legacy && known_release && original_checker) || (topic && workflow_sha && registered_checker)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (missing || (valid_sha && resolves))))]
pub fn receipt_upstream(missing: bool, valid_sha: bool, resolves: bool) -> bool {
    missing || (valid_sha && resolves)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (!already_accepted && verified_verdict)))]
pub fn record_first(already_accepted: bool, verified_verdict: bool) -> bool {
    !already_accepted && verified_verdict
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (actual == expected)))]
pub fn upload_position(actual: u64, expected: u64) -> bool {
    actual == expected
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (count == 1)))]
pub fn unique_artifact(count: usize) -> bool {
    count == 1
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (name_matches && unique)))]
pub fn artifact_name(name_matches: bool, unique: bool) -> bool {
    name_matches && unique
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (reason.spec_bytes() == "github_temporarily_unavailable".spec_bytes()
    || reason.spec_bytes() == "repository_permission_unverified".spec_bytes() || reason.spec_bytes() == "proof_merge_provider_unavailable".spec_bytes())))]
pub fn merge_unavailable(reason: &str) -> bool {
    same_text(reason, "github_temporarily_unavailable")
        || same_text(reason, "repository_permission_unverified")
        || same_text(reason, "proof_merge_provider_unavailable")
}

pub enum RegistryChange {
    Advance,
    EnableUpdates,
    Reject,
}

#[cfg_attr(verus_keep_ghost, verus_spec(updated => ensures
    (updated is EnableUpdates) == (base == Checker::Updates && (flag_absent || flag_disabled)),
    (updated is Advance) == ((base == Checker::Original && flag_absent)
        || (base != Checker::Original && !(base == Checker::Updates && (flag_absent || flag_disabled))
            && flag_enabled && admitted_next)),
))]
pub fn registry_change(
    base: Checker,
    flag_absent: bool,
    flag_disabled: bool,
    flag_enabled: bool,
    admitted_next: bool,
) -> RegistryChange {
    if matches!(base, Checker::Updates) && (flag_absent || flag_disabled) {
        RegistryChange::EnableUpdates
    } else if (matches!(base, Checker::Original) && flag_absent)
        || (!matches!(base, Checker::Original) && flag_enabled && admitted_next)
    {
        RegistryChange::Advance
    } else {
        RegistryChange::Reject
    }
}

#[derive(Clone, Copy)]
#[cfg_attr(not(verus_keep_ghost), derive(serde::Serialize))]
pub(crate) struct ReceiptStatus {
    pub(crate) status: &'static str,
    #[cfg_attr(not(verus_keep_ghost), serde(skip_serializing_if = "Option::is_none"))]
    pub(crate) reason: Option<&'static str>,
    #[cfg_attr(not(verus_keep_ghost), serde(skip))]
    pub(crate) merge_pending: bool,
}
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
        result.status == (if verdict is Proved { "proved" } else { "disproved" }),
        result.reason.is_none(), !result.merge_pending))]
pub(crate) fn verified_receipt(verdict: ProofVerdict) -> ReceiptStatus {
    ReceiptStatus {
        status: verdict.as_str(),
        reason: None,
        merge_pending: false,
    }
}
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
        result.status == "unverified", result.reason == Some(reason), !result.merge_pending))]
pub(crate) fn pending_receipt(reason: &'static str) -> ReceiptStatus {
    ReceiptStatus {
        status: "unverified",
        reason: Some(reason),
        merge_pending: false,
    }
}

/// An open PR is never proof of a successful maintenance merge.
#[cfg_attr(
    not(verus_keep_ghost),
    derive(serde::Serialize, utoipa::ToSchema, Debug, PartialEq)
)]
#[cfg_attr(not(verus_keep_ghost), serde(rename_all = "lowercase"))]
pub enum TemplateStatus {
    Available,
    Pending,
    Current,
    Merged,
    Closed,
    Stale,
}

#[cfg_attr(verus_keep_ghost, verus_spec(status => ensures
    (status is Merged) == (merged && verified),
    (status is Closed) == (!merged && closed),
    (status is Stale) == (!merged && !closed && !same),
    (status is Current) == (!merged && !closed && same && current),
    (status is Pending) == ((merged && !verified) || (!merged && !closed && same && !current)),
))]
pub fn template_status(
    merged: bool,
    verified: bool,
    closed: bool,
    same: bool,
    current: bool,
) -> TemplateStatus {
    if merged {
        if verified {
            TemplateStatus::Merged
        } else {
            TemplateStatus::Pending
        }
    } else if closed {
        TemplateStatus::Closed
    } else if !same {
        TemplateStatus::Stale
    } else if current {
        TemplateStatus::Current
    } else {
        TemplateStatus::Pending
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (bot && same_topic && same_head && main && matches_ref && number > 0),
))]
pub fn template_pull(
    bot: bool,
    same_topic: bool,
    same_head: bool,
    main: bool,
    matches_ref: bool,
    number: u64,
) -> bool {
    bot && same_topic && same_head && main && matches_ref && number > 0
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (post && !pending_receipt && !landed && (!same || (!current && !has_pull))),
))]
pub fn prepare_template(
    post: bool,
    same: bool,
    current: bool,
    has_pull: bool,
    pending_receipt: bool,
    landed: bool,
) -> bool {
    post && !pending_receipt && !landed && (!same || (!current && !has_pull))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (ready && digest_matches && (next == Checker::SolutionPaper || next == Checker::PolymorphicPaper)),
))]
pub fn template_target(ready: bool, digest_matches: bool, next: Checker) -> bool {
    ready && digest_matches && portal_checker(next)
}

#[cfg_attr(verus_keep_ghost, verus_spec(transient => ensures
    transient == (reason.spec_bytes() == "template_write_unavailable".spec_bytes()
        || reason.spec_bytes() == "topic_workflow_unavailable".spec_bytes()
        || reason.spec_bytes() == "github_temporarily_unavailable".spec_bytes()),
))]
pub fn template_unavailable(reason: &str) -> bool {
    same_text(reason, "template_write_unavailable")
        || same_text(reason, "topic_workflow_unavailable")
        || same_text(reason, "github_temporarily_unavailable")
}
/// A portal request must originate from the installation on this exact topic.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (app && same_repository && matching_base && single_parent),
))]
pub fn portal_commit(
    app: bool,
    same_repository: bool,
    matching_base: bool,
    single_parent: bool,
) -> bool {
    app && same_repository && matching_base && single_parent
}
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (next == Checker::SolutionPaper || next == Checker::PolymorphicPaper),
))]
pub fn portal_checker(next: Checker) -> bool {
    matches!(next, Checker::SolutionPaper | Checker::PolymorphicPaper)
}

/// The approved maintenance is confined to these original production admissions.
/// The corresponding receipt must remain readable after the template advances.
#[derive(Clone, Copy)]
pub(crate) struct AdmissionUpgrade {
    pub problem: &'static str,
    pub admission: &'static str,
    pub digest: &'static str,
    pub checker: &'static str,
    pub tree: &'static str,
}

#[cfg_attr(verus_keep_ghost, verus_spec)]
#[allow(clippy::redundant_static_lifetimes)] // Verus checks constant references as function results.
pub const ADMISSION_TEMPLATE: &'static str = "6baede7d90a756da078ecd87e94268e6f81c8d37";

#[cfg_attr(verus_keep_ghost, verus_spec)]
const ADMISSION_A10C: AdmissionUpgrade = AdmissionUpgrade {
    problem: "L4H-20261211-180308-A10C-RosenzweigStanfillFirstResidueSummandNonvanishing",
    admission: "f2fcd753eff20ffdf4169b01c6179861bc2ea0a7",
    digest: "8b3765181ecca41cba749297dc3fea020f85646d30a98513751d5f126f456e98",
    checker: "d1b183641e0034958572fd9d11ea0f424bd7d938",
    tree: "b4c1c9573275daf157d571c48480b96771a00810",
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const ADMISSION_9046: AdmissionUpgrade = AdmissionUpgrade {
    problem: "L4H-20261215-085156-9046-PrimeDegreeMinimumVertexConnectivityAtMostTwoEdgeOrbits",
    admission: "7e25ad4fd9c3c06122a887bd01e491781121572a",
    digest: "5b68d7ea42ae0e0bcbec66103568ad9436c3cfdbf90812fe74b55e912f57bb4d",
    checker: "4b61356bc65d05ed90cee2f342db5cae1e8c2381",
    tree: "daa2f1d387ba85df3569f6babaf64e1e78695e8d",
};

#[cfg_attr(verus_keep_ghost, verus_spec)]
const ADMISSION_2C59: AdmissionUpgrade = AdmissionUpgrade {
    problem: "L4H-20261211-211902-2C59-HalfSuccessForLocallyDiagonalOrthogonallyInvariantBases",
    admission: "26950954b092bf6e68305c2bd6083434d66f1f23",
    digest: "c8174a4df5c728b2e7edc8f7bc51ed799d75b50b90ec2478eb3fad44f662e759",
    checker: "d1b183641e0034958572fd9d11ea0f424bd7d938",
    tree: "244c70ecf0e79c7e0b85dd141d62f46f335c7c16",
};

#[cfg_attr(verus_keep_ghost, verus_spec(pin => ensures
    pin == if repository == 1493015559 { Some(ADMISSION_A10C) }
           else if repository == 1497509728 { Some(ADMISSION_9046) }
           else if repository == 1493195542 { Some(ADMISSION_2C59) }
           else { None },
))]
pub(crate) fn admission_upgrade(repository: u64) -> Option<AdmissionUpgrade> {
    match repository {
        1493015559 => Some(ADMISSION_A10C),
        1497509728 => Some(ADMISSION_9046),
        1493195542 => Some(ADMISSION_2C59),
        _ => None,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (production && problem.spec_bytes() == pin.problem.spec_bytes()
        && target.spec_bytes() == "proposition".spec_bytes()
        && digest.spec_bytes() == pin.digest.spec_bytes()
        && admission.spec_bytes() == pin.admission.spec_bytes()
        && revision.spec_bytes() == ADMISSION_TEMPLATE.spec_bytes()),
))]
pub(crate) fn matches_admission(
    pin: AdmissionUpgrade,
    production: bool,
    problem: &str,
    target: &str,
    digest: &str,
    admission: &str,
    revision: &str,
) -> bool {
    production
        && same_text(problem, pin.problem)
        && same_text(target, "proposition")
        && same_text(digest, pin.digest)
        && same_text(admission, pin.admission)
        && same_text(revision, ADMISSION_TEMPLATE)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (app && first && bound && installed && next == Checker::SolutionPaper),
))]
pub(crate) fn admission_history(
    app: bool,
    first: bool,
    bound: bool,
    installed: bool,
    next: Checker,
) -> bool {
    app && first && bound && installed && matches!(next, Checker::SolutionPaper)
}

/// The portal can install the solution-and-paper checker on a registered topic,
/// including an engineering refresh which leaves that checker unchanged.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (registered && (next == Checker::SolutionPaper || next == Checker::PolymorphicPaper)
        && bound_topic && bound_revision && exclusive),
))]
pub fn portal_history(
    registered: bool,
    next: Checker,
    bound_topic: bool,
    bound_revision: bool,
    exclusive: bool,
) -> bool {
    registered && portal_checker(next) && bound_topic && bound_revision && exclusive
}
