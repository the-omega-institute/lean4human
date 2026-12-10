#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;
#[cfg(verus_keep_ghost)]
use vstd::string::StringSliceAdditionalSpecFns;

#[cfg_attr(verus_keep_ghost, verus_spec)]
pub const MAX_ID_BYTES: usize = 100;
// The prefix L4H-YYYYMMDD-HHMMSS-- uses 21 bytes. The longest collision suffix uses 16.
#[cfg_attr(verus_keep_ghost, verus_spec)]
pub const MAX_SLUG_BYTES: usize = MAX_ID_BYTES - 21 - 16;

#[derive(Clone, Copy)]
pub(crate) enum IdentifierField {
    Decimal,
    UpperHex,
    LowerHex,
    Component,
    DiagnosticName,
    Phrase,
    NewPhrase,
}

#[cfg(verus_keep_ghost)]
verus! {
    spec fn letter(c: u8) -> bool { 65 <= c <= 90 || 97 <= c <= 122 }
    spec fn permitted_byte(bytes: Seq<u8>, field: IdentifierField, i: int) -> bool {
        let c = bytes[i];
        match field {
            IdentifierField::Decimal => 48 <= c <= 57,
            IdentifierField::UpperHex => 48 <= c <= 57 || 65 <= c <= 70,
            IdentifierField::LowerHex => 48 <= c <= 57 || 97 <= c <= 102,
            IdentifierField::Component => letter(c) || 48 <= c <= 57 || c == 46 || c == 95 || c == 45,
            IdentifierField::DiagnosticName => letter(c) || 48 <= c <= 57 || c == 95 ||
                (c == 46 && i > 0 && i + 1 < bytes.len() && bytes[i-1] != 46),
            IdentifierField::NewPhrase => 65 <= c <= 90 || (i > 0 && (letter(c) || 48 <= c <= 57)),
            IdentifierField::Phrase => 48 <= c <= 57 || letter(c) ||
                (c == 45 && i > 0 && i + 1 < bytes.len() && bytes[i-1] != 45)
        }
    }
}

/// The phrase has at least one letter, with nonempty alphanumeric words separated by hyphens.
#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == ((forall|i: int| 0 <= i < bytes.len() ==> permitted_byte(bytes@, field, i))
        && (field is Phrase ==> exists|i: int| 0 <= i < bytes.len() && letter(#[trigger] bytes@[i]))),
))]
pub(crate) fn identifier_field(bytes: &[u8], field: IdentifierField) -> bool {
    let mut i = 0;
    let mut has_letter = false;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant i <= bytes.len(),
            forall|j: int| 0 <= j < i ==> permitted_byte(bytes@, field, j),
            has_letter == (exists|j: int| 0 <= j < i && letter(#[trigger] bytes@[j])),
        decreases bytes.len() - i,
    ))]
    while i < bytes.len() {
        let c = bytes[i];
        let digit = matches!(c, 48..=57);
        let upper = matches!(c, 65..=90);
        let alpha = upper || matches!(c, 97..=122);
        let valid = match field {
            IdentifierField::Decimal => digit,
            IdentifierField::UpperHex => digit || matches!(c, 65..=70),
            IdentifierField::LowerHex => digit || matches!(c, 97..=102),
            IdentifierField::Component => alpha || digit || matches!(c, 46 | 95 | 45),
            IdentifierField::DiagnosticName => {
                alpha
                    || digit
                    || c == 95
                    || (c == 46 && i > 0 && i + 1 < bytes.len() && bytes[i - 1] != 46)
            }
            IdentifierField::NewPhrase => upper || (i > 0 && (alpha || digit)),
            IdentifierField::Phrase => {
                digit || alpha || (c == 45 && i > 0 && i + 1 < bytes.len() && bytes[i - 1] != 45)
            }
        };
        if !valid {
            #[cfg(verus_keep_ghost)]
            proof! {assert(!permitted_byte(bytes@,field,i as int));}
            return false;
        }
        has_letter = has_letter || alpha;
        i += 1;
    }
    !matches!(field, IdentifierField::Phrase) || has_letter
}

/// The English phrase of a newly allocated repository starts with an ASCII capital.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (1 <= slug.spec_bytes().len() <= MAX_SLUG_BYTES
        && forall|i:int| 0 <= i < slug.spec_bytes().len()
            ==> permitted_byte(slug.spec_bytes(), IdentifierField::NewPhrase, i)),
))]
pub(crate) fn valid_new_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_SLUG_BYTES
        && identifier_field(bytes, IdentifierField::NewPhrase)
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (size <= maximum && valid_phrase),
))]
pub(crate) fn bounded_phrase(size: usize, maximum: usize, valid_phrase: bool) -> bool {
    size <= maximum && valid_phrase
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (date && time && width && hex && phrase),
))]
pub(crate) fn assignable_identifier(
    date: bool,
    time: bool,
    width: bool,
    hex: bool,
    phrase: bool,
) -> bool {
    date && time && width && hex && phrase
}

#[cfg_attr(verus_keep_ghost, verus_spec(wait => ensures
    wait == (if deadline as int - now < 1_000 { 1_000int }
        else if deadline as int - now > 3_600_000 { 3_600_000int } else { deadline as int - now }),
))]
pub(crate) fn publisher_wait_ms(deadline: i64, now: i64) -> u64 {
    match deadline as i128 - now as i128 {
        ..1_000 => 1_000,
        1_000..=3_600_000 => (deadline as i128 - now as i128) as u64,
        _ => 3_600_000,
    }
}

/// Reuse an installation grant only while more than five minutes remain until GitHub's absolute deadline.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (expiry matches Some(at) && at as int - now as int > 300),
))]
pub(crate) fn reusable_installation_token(expiry: Option<i64>, now: i64) -> bool {
    match expiry {
        Some(at) => at as i128 - now as i128 > 300,
        None => false,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(evict => ensures
    evict == (status == 401 || ((status == 403 || status == 200) && permission_denied)),
))]
pub(crate) fn reject_installation_token(status: u16, permission_denied: bool) -> bool {
    status == 401 || ((status == 403 || status == 200) && permission_denied)
}

/// Only the elected worker or an explicit request may claim a due root probe.
/// A failed root checkpoint with a scheduling record needs explicit operator recovery.
#[cfg_attr(verus_keep_ghost, verus_spec(wait => ensures
    wait == (scheduled && ((failed && automatic) || (!failed && due > now))),
))]
pub(crate) fn hold_initial_probe(
    scheduled: bool,
    failed: bool,
    automatic: bool,
    due: i64,
    now: i64,
) -> bool {
    scheduled && ((failed && automatic) || (!failed && due > now))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (repository && head_repository && workflow && head && branch && pull_target),
))]
pub(crate) fn maintenance_run_matches(
    repository: bool,
    head_repository: bool,
    workflow: bool,
    head: bool,
    branch: bool,
    pull_target: bool,
) -> bool {
    repository && head_repository && workflow && head && branch && pull_target
}

#[cfg_attr(verus_keep_ghost, verus_spec(same => ensures same == (review && repository)))]
pub(crate) fn review_wait_registration(review: bool, repository: bool) -> bool {
    review && repository
}

#[cfg_attr(verus_keep_ghost, verus_spec(same => ensures
    same == (registered && saved_pull == pull && base && head),
))]
pub(crate) fn review_wait_candidate(
    registered: bool,
    saved_pull: i64,
    pull: i64,
    base: bool,
    head: bool,
) -> bool {
    registered && saved_pull == pull && base && head
}

/// Ordinary paper delivery waits for a bound review. Callbacks and explicit recovery may proceed.
#[cfg_attr(verus_keep_ghost, verus_spec(hold => ensures
    hold == (paper_delivery && same_review),
))]
pub(crate) fn hold_review_wait(paper_delivery: bool, same_review: bool) -> bool {
    paper_delivery && same_review
}

/// Only an event for a bound review can be discarded from the durable inbox using local state.
#[cfg_attr(verus_keep_ghost, verus_spec(skip => ensures
    skip == (review_event && bound && (!same_head || processed)),
))]
pub(crate) fn skip_review_event(
    review_event: bool,
    bound: bool,
    same_head: bool,
    processed: bool,
) -> bool {
    review_event && bound && (!same_head || processed)
}

/// A confirmed root-read conflict gets three further scheduled probes. Other failures end the attempt.
#[cfg_attr(verus_keep_ghost, verus_spec(next => ensures
    (next == Some(1u8)) == (status == Some(409u16) && previous == 0),
    (next == Some(2u8)) == (status == Some(409u16) && previous == 1),
    (next == Some(3u8)) == (status == Some(409u16) && previous == 2),
    next.is_none() == (status != Some(409u16) || previous >= 3),
))]
pub(crate) fn next_initial_probe(status: Option<u16>, previous: u8) -> Option<u8> {
    match (status, previous) {
        (Some(409), 0..=2) => Some(previous + 1),
        _ => None,
    }
}

/// Readback after an expected-head write stays within its eight-second budget.
#[cfg_attr(verus_keep_ghost, verus_spec(offset => ensures
    (offset == Some(3_500u64)) == (pending && retry == 0),
    (offset == Some(5_250u64)) == (pending && retry == 1),
    (offset == Some(6_800u64)) == (pending && retry == 2),
    offset.is_none() == (!pending || retry >= 3),
))]
pub(crate) fn branch_visibility_retry_offset_ms(pending: bool, retry: u8) -> Option<u64> {
    match (pending, retry) {
        (true, 0) => Some(3_500),
        (true, 1) => Some(5_250),
        (true, 2) => Some(6_800),
        _ => None,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(confirmed => ensures
    confirmed == (distinct_write && advanced && includes_write),
))]
pub(crate) fn target_commit_confirmed(
    distinct_write: bool,
    advanced: bool,
    includes_write: bool,
) -> bool {
    distinct_write && advanced && includes_write
}

#[cfg_attr(verus_keep_ghost, verus_spec(latest => ensures
    latest >= observed, current matches Some(old) ==> latest >= old,
    latest == observed || current == Some(latest),
))]
pub(crate) fn latest_reset(current: Option<i64>, observed: i64) -> i64 {
    match current {
        Some(old) if old > observed => old,
        _ => observed,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (original_length <= limit && !control),
))]
pub(crate) fn publishable_text(original_length: usize, limit: usize, control: bool) -> bool {
    original_length <= limit && !control
}

#[cfg_attr(verus_keep_ghost, verus_spec(complete => ensures
    complete == (trimmed_length > 0 && original_length <= 30_000 && !nul && !placeholder),
))]
pub(crate) fn reviewed_text(
    trimmed_length: usize,
    original_length: usize,
    nul: bool,
    placeholder: bool,
) -> bool {
    trimmed_length > 0 && original_length <= 30_000 && !nul && !placeholder
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!reviewed && !source_review && !target),
))]
pub(crate) fn correction_open(reviewed: bool, source_review: bool, target: bool) -> bool {
    !reviewed && !source_review && !target
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!paper_review && source_review && !admitted && failed_admission && replaced),
))]
pub(crate) fn failed_review_correction(
    paper_review: bool,
    source_review: bool,
    admitted: bool,
    failed_admission: bool,
    replaced: bool,
) -> bool {
    !paper_review && source_review && !admitted && failed_admission && replaced
}

pub(crate) enum FailedReviewPull {
    Eligible,
    Changed,
    Unknown,
}

#[cfg_attr(verus_keep_ghost, verus_spec(action => ensures
    matches!(action, FailedReviewPull::Eligible)
        == (same_pull && merged == Some(false) && head_matches == Some(true)
            && ((!open && closed) || (open && base_matches == Some(true)))),
    matches!(action, FailedReviewPull::Changed)
        == (same_pull && (merged == Some(true) || (merged == Some(false) &&
            (head_matches == Some(false) || (head_matches == Some(true) && open && base_matches == Some(false)))))),
    matches!(action, FailedReviewPull::Unknown)
        == (!matches!(action, FailedReviewPull::Eligible) && !matches!(action, FailedReviewPull::Changed)),
))]
pub(crate) fn failed_review_pull(
    same_pull: bool,
    merged: Option<bool>,
    head_matches: Option<bool>,
    open: bool,
    closed: bool,
    base_matches: Option<bool>,
) -> FailedReviewPull {
    use FailedReviewPull::*;
    match (same_pull, merged, head_matches) {
        (true, Some(true), _) | (true, Some(false), Some(false)) => Changed,
        (true, Some(false), Some(true)) if open => match base_matches {
            Some(true) => Eligible,
            Some(false) => Changed,
            None => Unknown,
        },
        (true, Some(false), Some(true)) if closed => Eligible,
        _ => Unknown,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(skip => ensures skip == (exact_job && skipped && no_steps)))]
pub(crate) fn maintenance_noop(exact_job: bool, skipped: bool, no_steps: bool) -> bool {
    exact_job && skipped && no_steps
}

pub(crate) enum CorrectionHistory {
    Continue,
    Written,
    Unwritten,
}

#[cfg_attr(verus_keep_ghost, verus_spec(action => ensures
    matches!(action, CorrectionHistory::Unwritten) == at_base,
    matches!(action, CorrectionHistory::Written) == (!at_base && correction_commit),
    matches!(action, CorrectionHistory::Continue) == (!at_base && !correction_commit),
))]
pub(crate) fn correction_history(at_base: bool, correction_commit: bool) -> CorrectionHistory {
    if at_base {
        CorrectionHistory::Unwritten
    } else if correction_commit {
        CorrectionHistory::Written
    } else {
        CorrectionHistory::Continue
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (run && exact_pull && failed)))]
pub(crate) fn failed_review_run(run: bool, exact_pull: bool, failed: bool) -> bool {
    run && exact_pull && failed
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (exact_job && steps)))]
pub(crate) fn failed_review_job(exact_job: bool, steps: bool) -> bool {
    exact_job && steps
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (step_log && (plain || (name matches Some(bytes) && bytes.len() > 0
            && forall|i: int| 0 <= i < bytes.len() ==> permitted_byte(bytes@, IdentifierField::DiagnosticName, i)))
        && line.len() > 0 && column.len() > 0
        && (forall|i: int| 0 <= i < line.len() ==> permitted_byte(line@, IdentifierField::Decimal, i))
        && (forall|i: int| 0 <= i < column.len() ==> permitted_byte(column@, IdentifierField::Decimal, i))),
))]
pub(crate) fn failed_review_diagnostic(
    step_log: bool,
    plain: bool,
    name: Option<&[u8]>,
    line: &[u8],
    column: &[u8],
) -> bool {
    let named = match name {
        Some(bytes) => {
            !bytes.is_empty() && identifier_field(bytes, IdentifierField::DiagnosticName)
        }
        None => false,
    };
    step_log
        && (plain || named)
        && !line.is_empty()
        && !column.is_empty()
        && identifier_field(line, IdentifierField::Decimal)
        && identifier_field(column, IdentifierField::Decimal)
}

#[cfg_attr(verus_keep_ghost, verus_spec(same => ensures same == (subject && digest)))]
pub(crate) fn correction_replay(subject: bool, digest: bool) -> bool {
    subject && digest
}

#[cfg_attr(verus_keep_ghost, verus_spec(same => ensures same == (revision && source && lean)))]
pub(crate) fn correction_base(revision: bool, source: bool, lean: bool) -> bool {
    revision && source && lean
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == ((en || zh || attribution.is_some() || lean.is_some())
        && (attribution matches Some(n) ==> 1 <= n <= 128)
        && (lean matches Some(n) ==> 0 < n)),
))]
pub(crate) fn correction_fields(
    en: bool,
    zh: bool,
    attribution: Option<usize>,
    lean: Option<usize>,
) -> bool {
    (en || zh || attribution.is_some() || lean.is_some())
        && match attribution {
            Some(n) => n > 0 && n <= 128,
            None => true,
        }
        && match lean {
            Some(n) => n > 0,
            None => true,
        }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (en || zh || attribution || lean)))]
pub(crate) fn correction_differs(en: bool, zh: bool, attribution: bool, lean: bool) -> bool {
    en || zh || attribution || lean
}

#[cfg_attr(verus_keep_ghost, verus_spec(replaced => ensures replaced == !ext_equal(old@, new@)))]
pub(crate) fn target_replaced(old: &[u8], new: &[u8]) -> bool {
    !matches!(compare_text(old, new), std::cmp::Ordering::Equal)
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    replacement.is_none() ==> allowed == !attested,
    replacement matches Some((source_matches, digest_matches, same_subject))
        ==> allowed == (source_matches && digest_matches &&
            ((!same_subject && !attested) || (same_subject && administrator && attested))),
))]
pub(crate) fn replacement_review_allowed(
    replacement: Option<(bool, bool, bool)>,
    administrator: bool,
    attested: bool,
) -> bool {
    match replacement {
        None => !attested,
        Some((source_matches, digest_matches, same_subject)) => {
            source_matches
                && digest_matches
                && match (same_subject, attested) {
                    (true, true) => administrator,
                    (false, false) => true,
                    _ => false,
                }
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(same => ensures same == (manuscript && preparation && target && input)))]
pub(crate) fn correction_files(
    manuscript: bool,
    preparation: bool,
    target: bool,
    input: bool,
) -> bool {
    manuscript && preparation && target && input
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (entry && files)))]
pub(crate) fn original_workspace(entry: bool, files: bool) -> bool {
    entry && files
}

pub(crate) struct SiteReviewPull {
    pub commit: bool,
    pub signed_bot: bool,
    pub verified: bool,
    pub head_repository: bool,
    pub head_ref: bool,
    pub base_repository: bool,
    pub base_ref: bool,
    pub pull_bot: bool,
    pub same_author: bool,
    pub merged: bool,
    pub merge_bot: bool,
    pub same_merger: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (facts.commit && facts.signed_bot && facts.verified && facts.head_repository && facts.head_ref && facts.base_repository && facts.base_ref
        && facts.pull_bot && facts.same_author && (!facts.merged || (facts.merge_bot && facts.same_merger))),
))]
pub(crate) fn site_review_pull(facts: SiteReviewPull) -> bool {
    facts.commit
        && facts.signed_bot
        && facts.verified
        && facts.head_repository
        && facts.head_ref
        && facts.base_repository
        && facts.base_ref
        && facts.pull_bot
        && facts.same_author
        && (!facts.merged || (facts.merge_bot && facts.same_merger))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (same_pull && same_head && closed_and_merged && merge_commit),
))]
pub(crate) fn source_review_merge_readback(
    same_pull: bool,
    same_head: bool,
    closed_and_merged: bool,
    merge_commit: bool,
) -> bool {
    same_pull && same_head && closed_and_merged && merge_commit
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (exact || (default_false && expected_false && missing)),
))]
pub(crate) fn rule_parameter(
    exact: bool,
    default_false: bool,
    expected_false: bool,
    missing: bool,
) -> bool {
    exact || (default_false && expected_false && missing)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (same_header && actual == required && all_rules),
))]
pub(crate) fn proof_ruleset(
    same_header: bool,
    actual: usize,
    required: usize,
    all_rules: bool,
) -> bool {
    same_header && actual == required && all_rules
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (url && json && secure)))]
pub(crate) fn webhook_config(url: bool, json: bool, secure: bool) -> bool {
    url && json && secure
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (managed && event_count == expected)))]
pub(crate) fn complete_webhook(managed: bool, event_count: usize, expected: usize) -> bool {
    managed && event_count == expected
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (id == 41_898_282 && login && bot),
))]
pub(crate) fn actions_uploader(id: u64, login: bool, bot: bool) -> bool {
    id == 41_898_282 && login && bot
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (same_ticket && waiters > 0),
))]
pub(crate) fn share_file_read(same_ticket: bool, waiters: usize) -> bool {
    same_ticket && waiters > 0
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (size > 0 && size <= limit && !controls),
))]
pub(crate) fn subject_name(size: usize, limit: usize, controls: bool) -> bool {
    size > 0 && size <= limit && !controls
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (authors <= 128 && (authors > 0 || year.is_some() || source_year.is_some())
        && (year matches Some(y) ==> 1 <= y <= 9999)
        && (source_year matches Some(y) ==> 1 <= y <= 9999)),
))]
pub(crate) fn reference_origin(
    authors: usize,
    year: Option<u16>,
    source_year: Option<u16>,
) -> bool {
    authors <= 128
        && (authors > 0 || year.is_some() || source_year.is_some())
        && matches!(year, None | Some(1..=9999))
        && matches!(source_year, None | Some(1..=9999))
}

pub(crate) enum Contribution {
    Proof,
    Resolution,
    SpecialCase,
    Unknown,
}
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (digest && ((kind is Proof && prior_proof) || (kind is Resolution && open_as_of) || kind is SpecialCase)),
))]
pub(crate) fn applicable_contribution(
    kind: Contribution,
    prior_proof: bool,
    open_as_of: bool,
    digest: bool,
) -> bool {
    digest
        && match kind {
            Contribution::Proof => prior_proof,
            Contribution::Resolution => open_as_of,
            Contribution::SpecialCase => true,
            Contribution::Unknown => false,
        }
}

#[cfg(verus_keep_ghost)]
verus! {
    spec fn alnum(c: u8) -> bool { letter(c) || 48 <= c <= 57 }
    spec fn slug_prefix(bytes: Seq<u8>, n: nat) -> Seq<u8>
        recommends n <= bytes.len()
        decreases n
    {
        if n == 0 { Seq::empty() } else {
            let i = n as int - 1;
            let c = bytes[i];
            let earlier = slug_prefix(bytes, i as nat);
            if !alnum(c) { earlier }
            else if (i == 0 || !alnum(bytes[i-1])) && 97 <= c <= 122 { earlier.push((c - 32) as u8) }
            else { earlier.push(c) }
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result matches Some(value) ==> value@ == slug_prefix(title@, title@.len()),
    result.is_some() == (forall|j:int| 0 <= j < title.len() ==> #[trigger] title@[j] < 128),
))]
pub(crate) fn title_slug(title: &[u8]) -> Option<Vec<u8>> {
    let mut slug = Vec::new();
    let mut i = 0;
    let mut new_word = true;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant i <= title.len(), slug@ == slug_prefix(title@, i as nat),
            new_word == (i == 0 || !alnum(title@[i as int - 1])),
            forall|j:int| 0 <= j < i ==> #[trigger] title@[j] < 128,
        decreases title.len() - i,
    ))]
    while i < title.len() {
        let c = title[i];
        if c >= 128 {
            return None;
        }
        let word = matches!(c,48..=57 | 65..=90 | 97..=122);
        if word {
            slug.push(if new_word && (97..=122).contains(&c) {
                c - 32
            } else {
                c
            });
        }
        new_word = !word;
        i += 1;
    }
    Some(slug)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!author && !owner && first && paper && source && complete && same_assignment),
))]
pub(crate) fn independent_receipt(
    author: bool,
    owner: bool,
    first: bool,
    paper: bool,
    source: bool,
    complete: bool,
    same_assignment: bool,
) -> bool {
    !author && !owner && first && paper && source && complete && same_assignment
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (unique && faithful && creates),
))]
pub(crate) fn accepted_paper_check(unique: bool, faithful: bool, creates: bool) -> bool {
    unique && faithful && creates
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (repository && revision)))]
pub(crate) fn workspace_commit_matches(repository: bool, revision: bool) -> bool {
    repository && revision
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (path && (mode == 33188 || mode == 33261) && complete_text && length <= 1048576 && size && oid),
))]
pub(crate) fn workspace_blob_usable(
    path: bool,
    mode: u64,
    complete_text: bool,
    length: usize,
    size: bool,
    oid: bool,
) -> bool {
    path && (mode == 0o100644 || mode == 0o100755)
        && complete_text
        && length <= 1_048_576
        && size
        && oid
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (received == threshold && received > 0)))]
pub(crate) fn complete_receipts(received: usize, threshold: usize) -> bool {
    received == threshold && received > 0
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (source && target)))]
pub(crate) fn same_review_digests(source: bool, target: bool) -> bool {
    source && target
}

#[cfg_attr(verus_keep_ghost, verus_spec(next => ensures
    next.is_some() == (current < i64::MAX),
    next matches Some(n) ==> n as int == current + 1,
))]
pub(crate) fn next_revision(current: i64) -> Option<i64> {
    current.checked_add(1)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (owner && installation)))]
pub(crate) fn installation_scope(owner: bool, installation: bool) -> bool {
    owner && installation
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (new_key && historical && (reserved || assigned))))]
pub(crate) fn disambiguate_tag(
    new_key: bool,
    historical: bool,
    reserved: bool,
    assigned: bool,
) -> bool {
    historical && new_key && (reserved || assigned)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (different && !existing_alias)))]
pub(crate) fn record_alias(different: bool, existing_alias: bool) -> bool {
    different && !existing_alias
}

/// A dollar prefix on an amount is prose. TeX and explicit mathematical
/// operators belong in the statement, where the portal can render them.
#[cfg_attr(verus_keep_ghost, verus_spec(marker => ensures
    marker == ((c == '$' && !(48 <= next as int <= 57))
        || (c == '\\' && (65 <= next as int <= 90 || 97 <= next as int <= 122 ||
            next == '(' || next == ')' || next == '[' || next == ']'))
        || ((c == '_' || c == '^') && (65 <= next as int <= 90 || 97 <= next as int <= 122 ||
            48 <= next as int <= 57 || next == '{'))
        || c == '₊' || c == '₋' || c == '₌' || c == '<' || c == '>' || c == '×' || c == '÷' || c == '=' || c == '∫' || c == '∑' || c == '∏' || c == '√' || c == '∞' ||
        c == '≤' || c == '≥' || c == '≠' || c == '≈' || c == '≡' || c == '∀' || c == '∃' || (power && !named_power) || arithmetic_argument),
))]
pub(crate) fn title_formula_marker(
    c: char,
    next: char,
    power: bool,
    named_power: bool,
    arithmetic_argument: bool,
) -> bool {
    if (power && !named_power) || arithmetic_argument {
        return true;
    }
    let letter = matches!(next as u32, 65..=90 | 97..=122);
    let digit = matches!(next as u32, 48..=57);
    match c {
        '$' => !digit,
        '\\' => letter || matches!(next, '(' | ')' | '[' | ']'),
        '_' | '^' => letter || digit || next == '{',
        '₊' | '₋' | '₌' | '<' | '>' | '×' | '÷' | '=' | '∫' | '∑' | '∏' | '√' | '∞' | '≤' | '≥'
        | '≠' | '≈' | '≡' | '∀' | '∃' => true,
        _ => false,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(reject => ensures
    reject == ((receipt_label && digest) || target_identity || (quote && byte_range && tagged_digest)),
))]
pub(crate) fn source_receipt_line(
    receipt_label: bool,
    digest: bool,
    target_identity: bool,
    quote: bool,
    byte_range: bool,
    tagged_digest: bool,
) -> bool {
    (receipt_label && digest) || target_identity || (quote && byte_range && tagged_digest)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (subjects <= 32 && references <=32)))]
pub(crate) fn metadata_size(subjects: usize, references: usize) -> bool {
    subjects <= 32 && references <= 32
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (http && host && !user && !password && !space)))]
pub(crate) fn reference_url(
    http: bool,
    host: bool,
    user: bool,
    password: bool,
    space: bool,
) -> bool {
    http && host && !user && !password && !space
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (revision && run && repository && unique && digest)))]
pub(crate) fn artifact_binding(
    revision: bool,
    run: bool,
    repository: bool,
    unique: bool,
    digest: bool,
) -> bool {
    unique && digest && run && revision && repository
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (unique && actions && size > 0 && size <= limit)))]
pub(crate) fn release_asset(unique: bool, actions: bool, size: u64, limit: u64) -> bool {
    unique && actions && size > 0 && size <= limit
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (named && completed && required_steps)))]
pub(crate) fn required_job(named: bool, completed: bool, required_steps: bool) -> bool {
    named && completed && required_steps
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (length == expected && digest)))]
pub(crate) fn asset_integrity(length: usize, expected: usize, digest: bool) -> bool {
    length == expected && digest
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (capacity >= used as int + chunk)))]
pub(crate) fn body_fits(used: usize, chunk: usize, capacity: usize) -> bool {
    used <= capacity && chunk <= capacity - used
}

/// A stored GitHub file must fit the shared cache and match its scoped checksum.
#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (bytes <= capacity && checksum_matches),
))]
pub(crate) fn cached_file_valid(bytes: usize, capacity: usize, checksum_matches: bool) -> bool {
    body_fits(0, bytes, capacity) && checksum_matches
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (path && regular && base64)))]
pub(crate) fn pinned_file(path: bool, regular: bool, base64: bool) -> bool {
    path && regular && base64
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (same_key && before_expiration)))]
pub(crate) fn reusable_pinned_file(same_key: bool, before_expiration: bool) -> bool {
    same_key && before_expiration
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (scope && repository && from && to && live)))]
pub(crate) fn reusable_ancestry(
    scope: bool,
    repository: bool,
    from: bool,
    to: bool,
    live: bool,
) -> bool {
    scope && repository && from && to && live
}

#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    ensures (result is Some) == (base_matches && valid_merge_base),
            result matches Some(value) ==> value == merge_is_base,
))]
pub(crate) fn ancestor_result(
    base_matches: bool,
    valid_merge_base: bool,
    merge_is_base: bool,
) -> Option<bool> {
    if base_matches && valid_merge_base {
        Some(merge_is_base)
    } else {
        None
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (parsed > 0 && canonical)))]
pub(crate) fn github_id(parsed: u64, canonical: bool) -> bool {
    parsed > 0 && canonical
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (first && !saved && !other_subject && !known_label)))]
pub(crate) fn new_subject_key(
    first: bool,
    saved: bool,
    other_subject: bool,
    known_label: bool,
) -> bool {
    first && !saved && !other_subject && !known_label
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (previous < observed)))]
pub(crate) fn extend_quota(previous: i64, observed: i64) -> bool {
    observed > previous
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (origin && !username && !password)))]
pub(crate) fn asset_redirect(origin: bool, username: bool, password: bool) -> bool {
    origin && !username && !password
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (!already_found && blob && regular)))]
pub(crate) fn regular_blob(already_found: bool, blob: bool, regular: bool) -> bool {
    !already_found && blob && regular
}

/// Whether preparing this path needs a write. Only the original manuscript may be replaced.
#[cfg_attr(verus_keep_ghost, verus_spec(write => ensures
    write == if !present { Some(true) } else if expected { Some(false) }
             else if original_manuscript { Some(true) } else { None }
))]
pub(crate) fn publication_blob_write(
    present: bool,
    expected: bool,
    original_manuscript: bool,
) -> Option<bool> {
    if !present {
        Some(true)
    } else if expected {
        Some(false)
    } else if original_manuscript {
        Some(true)
    } else {
        None
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (tree && directory)))]
pub(crate) fn directory_tree(tree: bool, directory: bool) -> bool {
    tree && directory
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (count == 1 && fields)))]
pub(crate) fn frozen_registration(count: usize, fields: bool) -> bool {
    count == 1 && fields
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (count == 1 && preparing && primary && supports_review)))]
pub(crate) fn correction_target(
    count: usize,
    preparing: bool,
    primary: bool,
    supports_review: bool,
) -> bool {
    count == 1 && preparing && primary && supports_review
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (node && !draft && head)))]
pub(crate) fn ready_pull(node: bool, draft: bool, head: bool) -> bool {
    node && !draft && head
}

#[cfg(verus_keep_ghost)]
verus! {
    spec fn lex_less(left: Seq<u8>, right: Seq<u8>) -> bool {
        (exists|i:int| 0 <= i < left.len() && i < right.len() &&
            #[trigger] left[i] < #[trigger] right[i] &&
            forall|j:int| 0 <= j < i ==> left[j] == right[j]) ||
        (left.len() < right.len() &&
            forall|j:int| 0 <= j < left.len() ==> left[j] == right[j])
    }
}

/// Compare the UTF-8 bytes used by Git object names, role labels and stored ISO dates.
#[cfg_attr(verus_keep_ghost, verus_spec(order => ensures
    (order is Less) == lex_less(left@,right@),
    (order is Equal) == ext_equal(left@,right@),
))]
fn compare_text(left: &[u8], right: &[u8]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let mut index = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(invariant
        index <= left.len(), index <= right.len(),
        forall|j:int| 0 <= j < index ==> left@[j] == right@[j],
        decreases left.len() - index,
    ))]
    while index < left.len() && index < right.len() {
        match left[index].cmp(&right[index]) {
            Ordering::Equal => index += 1,
            different => return different,
        }
    }
    left.len().cmp(&right.len())
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (kind.spec_bytes() == "open-question".spec_bytes()
        || kind.spec_bytes() == "written-result".spec_bytes()),
))]
pub(crate) fn valid_registration_kind(kind: &str) -> bool {
    let bytes = kind.as_bytes();
    matches!(
        compare_text(bytes, "open-question".as_bytes()),
        std::cmp::Ordering::Equal
    ) || matches!(
        compare_text(bytes, "written-result".as_bytes()),
        std::cmp::Ordering::Equal
    )
}

#[cfg_attr(verus_keep_ghost, verus_spec(changed => ensures
    changed.is_some() == (requested matches Some(kind) && kind.spec_bytes() != current.spec_bytes()),
    changed.is_some() ==> changed == requested,
))]
pub(crate) fn changed_registration_kind<'a>(
    current: &str,
    requested: Option<&'a str>,
) -> Option<&'a str> {
    match requested {
        Some(kind)
            if !matches!(
                compare_text(current.as_bytes(), kind.as_bytes()),
                std::cmp::Ordering::Equal
            ) =>
        {
            Some(kind)
        }
        _ => None,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(visible => ensures
    visible == (verified matches Some(revision) && revision@ == claim@),
))]
pub(crate) fn visible_claim(verified: Option<&[u8]>, claim: &[u8]) -> bool {
    match verified {
        Some(revision) => matches!(compare_text(revision, claim), std::cmp::Ordering::Equal),
        None => false,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(first => ensures
    first == !(exists|i:int| 0 <= i < seen.len() &&
        vstd::utf8::encode_utf8(#[trigger] seen@[i]@) == role@),
))]
pub(crate) fn first_literature_role(seen: &[String], role: &[u8]) -> bool {
    let mut index = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(invariant
        index <= seen.len(), forall|i:int| 0 <= i < index ==>
            vstd::utf8::encode_utf8(#[trigger] seen@[i]@) != role@,
        decreases seen.len() - index,
    ))]
    while index < seen.len() {
        let previous_role = seen[index].as_str();
        if matches!(
            compare_text(previous_role.as_bytes(), role),
            std::cmp::Ordering::Equal
        ) {
            return false;
        }
        index += 1;
    }
    true
}

#[cfg_attr(verus_keep_ghost, verus_spec(replace => ensures
    replace == (role@ == vstd::string::StringSliceAdditionalSpecFns::spec_bytes("open-as-of") && (candidate matches Some(new) &&
        (current.is_none() || (current matches Some(old) && lex_less(old@,new@))))),
))]
pub(crate) fn replace_open_date(
    role: &[u8],
    current: Option<&[u8]>,
    candidate: Option<&[u8]>,
) -> bool {
    if !matches!(
        compare_text(role, "open-as-of".as_bytes()),
        std::cmp::Ordering::Equal
    ) {
        return false;
    }
    match (current, candidate) {
        (Some(old), Some(new)) => matches!(compare_text(old, new), std::cmp::Ordering::Less),
        (None, Some(_)) => true,
        _ => false,
    }
}
