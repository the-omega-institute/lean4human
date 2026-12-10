//! Conditional safety of one findings-v1 round, checked under verify.publication.
use super::paper_workflow::{
    finding_ballot, finding_decision, finding_response, FindingBallot, FindingVerdict, Resolution,
};
use super::*;
use vstd::arithmetic::mul::{
    lemma_mul_inequality, lemma_mul_is_associative, lemma_mul_is_commutative,
};
use vstd::arithmetic::power::{lemma1_pow, lemma_pow_positive, pow};
use vstd::prelude::*;

verus! {

// ids[i] is the authenticated account of votes[i]. Each can vote only once.
proof fn supporters_bounded_by_accounts(
    votes: Seq<PriorPaperVote>, ids: Seq<u64>, wrong: Set<u64>, end: nat,
)
    requires
        end <= votes.len(), end <= ids.len(), wrong.finite(),
        forall|i:int, j:int| 0 <= i < j < end ==> ids[i] != ids[j],
        forall|i:int| 0 <= i < end && votes[i].supports ==> wrong.contains(ids[i]),
    ensures paper_support_count(votes, end) <= wrong.len(),
    decreases end,
{
    if end > 0 {
        let last = end - 1;
        if votes[last].supports {
            let id = ids[last];
            assert(wrong.contains(id));
            assert forall|i:int| 0 <= i < last && votes[i].supports implies
                wrong.remove(id).contains(ids[i]) by {
                assert(ids[i] != ids[last]);
            }
            supporters_bounded_by_accounts(votes, ids, wrong.remove(id), last as nat);
        } else {
            supporters_bounded_by_accounts(votes, ids, wrong, last as nat);
        }
    }
}

fn false_verification_requires_quorum(
    prior: &[PriorPaperVote], current: u64, required: usize, ballot: FindingBallot,
    adjudicating: bool, uncertain: bool, exhausted: bool,
    Ghost(ids): Ghost<Seq<u64>>, Ghost(malicious): Ghost<Set<u64>>, Ghost(mistaken): Ghost<Set<u64>>,
) -> (result: Option<PaperDecision>)
    requires
        ids.len() == prior.len(), malicious.finite(), mistaken.finite(),
        forall|i:int,j:int| 0 <= i < j < ids.len() ==> ids[i] != ids[j],
        forall|i:int| 0 <= i < ids.len() ==> ids[i] != current,
        forall|i:int| 0 <= i < ids.len() && prior@[i].supports ==>
            malicious.union(mistaken).contains(ids[i]),
        ballot is Support ==> malicious.union(mistaken).contains(current),
    ensures result matches Some(PaperDecision::Verify) ==>
        required <= malicious.union(mistaken).len() && required <= malicious.len() + mistaken.len(),
{
    let PaperVoteHistory::New(n) = paper_vote_history(prior) else { return None; };
    let supports = matches!(ballot, FindingBallot::Support);
    let Some(total) = paper_total_approvals(n, supports) else { return None; };
    let decision = finding_decision(ballot, adjudicating, total as usize, required, uncertain, exhausted);
    proof {
        if decision is Verify {
            let wrong = malicious.union(mistaken);
            vstd::set_lib::lemma_len_union(malicious, mistaken);
            assert forall|i:int| 0 <= i < ids.len() && prior@[i].supports implies
                wrong.remove(current).contains(ids[i]) by { assert(ids[i] != current); }
            supporters_bounded_by_accounts(prior@, ids, wrong.remove(current), ids.len());
        }
    }
    Some(decision)
}

// Every account that raises or confirms this false claim belongs to wrong.
fn false_confirmation_requires_two(
    raiser: u64, reviewer: u64, matching_id: bool, evidence: bool, handback: bool,
    verdict: FindingVerdict, Ghost(wrong): Ghost<Set<u64>>,
) -> (result: Resolution<u64>)
    requires wrong.finite(), wrong.contains(raiser), verdict is Confirmed ==> wrong.contains(reviewer),
    ensures result matches Resolution::Award(a,b) ==>
        a == raiser && b == reviewer && a != b && wrong.contains(a) && wrong.contains(b) && wrong.len() >= 2,
{
    let result = finding_response(raiser, reviewer, raiser != reviewer, matching_id, evidence, handback, verdict);
    proof {
        if result is Award {
            assert(wrong.remove(raiser).contains(reviewer));
            assert(wrong.remove(raiser).remove(reviewer).len() + 1 == wrong.remove(raiser).len());
        }
    }
    result
}

// For a single open false finding, link the response to the actual ballot and decision.
fn false_finding_decision(
    raiser: u64, reviewer: u64, matching_id: bool, evidence: bool, handback: bool,
    verdict: FindingVerdict, supports: bool, approvals: usize, required: usize,
    uncertain: bool, exhausted: bool, Ghost(malicious): Ghost<Set<u64>>, Ghost(mistaken): Ghost<Set<u64>>,
) -> (result: Option<PaperDecision>)
    requires
        malicious.finite(), mistaken.finite(), malicious.union(mistaken).contains(raiser),
        verdict is Confirmed ==> malicious.union(mistaken).contains(reviewer),
    ensures result matches Some(PaperDecision::ConfirmObjection) ==>
        malicious.union(mistaken).len() >= 2 && malicious.len() + mistaken.len() >= 2 &&
        raiser != reviewer && malicious.union(mistaken).contains(raiser) &&
        malicious.union(mistaken).contains(reviewer),
{
    proof { vstd::set_lib::lemma_len_union(malicious, mistaken); }
    let reply = false_confirmation_requires_two(
        raiser, reviewer, matching_id, evidence, handback, verdict, Ghost(malicious.union(mistaken)),
    );
    if matches!(reply, Resolution::Invalid) { return None; }
    let pending = matches!(reply, Resolution::Pending);
    let confirmed = matches!(reply, Resolution::Award(_, _));
    let ballot = finding_ballot(handback || pending, confirmed, pending, supports)?;
    Some(finding_decision(ballot, true, approvals, required, uncertain, exhausted))
}

// All visible bytes (reports, disclosure and earlier history) can be fixed
// along with the three accounts and the production decision.
type Trace = (Seq<u64>, Seq<u8>, bool);

struct ReviewWorld {
    trace: Trace,
    deliberate: Set<u64>,
    mistaken: Set<u64>,
}

spec fn explains_false_support(world: ReviewWorld) -> bool {
    world.trace.2 && world.deliberate.disjoint(world.mistaken) &&
    forall|i:int| 0 <= i < world.trace.0.len() ==>
        world.deliberate.union(world.mistaken).contains(world.trace.0[i])
}

// A positive decision accuses the accounts of deliberate false support.
// Return both compatible worlds, so each kind of classifier error can be inspected.
proof fn identical_trace_cannot_identify_intent(
    trace: Trace, classify: spec_fn(Trace) -> bool,
) -> (worlds: (ReviewWorld, ReviewWorld))
    requires trace.2, trace.0.len() > 0,
    ensures
        worlds.0.trace == trace && worlds.1.trace == trace,
        explains_false_support(worlds.0) && explains_false_support(worlds.1),
        worlds.0.deliberate.is_empty() && !worlds.1.deliberate.is_empty(),
        classify(worlds.0.trace) != !worlds.0.deliberate.is_empty() ||
            classify(worlds.1.trace) != !worlds.1.deliberate.is_empty(),
{
    let voters = trace.0.to_set();
    assert(voters.contains(trace.0[0]));
    (
        ReviewWorld { trace, deliberate: Set::empty(), mistaken: voters },
        ReviewWorld { trace, deliberate: voters, mistaken: Set::empty() },
    )
}

fn default_threshold_witnesses(
    Ghost(visible): Ghost<Seq<u8>>, Ghost(classify): Ghost<spec_fn(Trace) -> bool>,
) {
    let vote = PriorPaperVote { receipt_matches: None, supports: true };
    let two_prior = [vote, vote];
    let prior = two_prior.as_slice();
    assert(prior.len() == 2 && prior@[0].supports && prior@[1].supports);
    let history = paper_vote_history(prior);
    assert(paper_support_count(prior@, 0) == 0);
    assert(paper_support_count(prior@, 1) == 1);
    assert(paper_support_count(prior@, 2) == 2);
    assert(history matches PaperVoteHistory::New(2));
    let total = paper_total_approvals(2, true);
    assert(total == Some(3i32));
    let support = finding_ballot(false, false, false, true).unwrap();
    let first = finding_decision(support, false, 1, 3, false, false);
    let second = finding_decision(support, false, 2, 3, false, false);
    let third = finding_decision(support, false, 3, 3, false, false);
    assert(first is Continue && second is Continue && third is Verify);
    proof {
        identical_trace_cannot_identify_intent(
            (seq![1u64, 2u64, 3u64], visible, third is Verify), classify,
        );
    }

    let object = finding_ballot(false, false, true, false).unwrap();
    let pending = finding_decision(object, false, 0, 3, false, false);
    assert(pending is Adjudicate);
    let award = finding_response(1u64, 2u64, true, true, true, false, FindingVerdict::Confirmed);
    assert(award matches Resolution::Award(1,2));
    let confirm = finding_ballot(false, matches!(award, Resolution::Award(_, _)), false, false).unwrap();
    let decision = finding_decision(confirm, true, 0, 3, false, false);
    assert(decision is ConfirmObjection);
}

// A pool has independently adjudicated correct and wrong items, plus a fixed
// indexed list of unresolved items. Each compatible completion assigns one
// boolean per unresolved item; true means the reviewer judged that item correctly.
spec fn unresolved_correct(labels: Seq<bool>) -> nat
    decreases labels.len(),
{
    if labels.len() == 0 { 0 } else {
        unresolved_correct(labels.drop_last()) + if labels.last() { 1nat } else { 0nat }
    }
}

proof fn pool_score_bounds(correct: nat, wrong: nat, labels: Seq<bool>)
    ensures
        correct <= correct + unresolved_correct(labels) <= correct + labels.len(),
        wrong <= wrong + labels.len() - unresolved_correct(labels) <= wrong + labels.len(),
    decreases labels.len(),
{
    if labels.len() > 0 {
        pool_score_bounds(correct, wrong, labels.drop_last());
    }
}

// Construct a completion realizing every integer in the closed interval,
// including an empty pool or a pool with no unknown items.
proof fn pool_score_attainable(correct: nat, wrong: nat, unresolved: nat, target: nat)
    -> (labels: Seq<bool>)
    requires correct <= target <= correct + unresolved,
    ensures
        labels.len() == unresolved,
        correct + unresolved_correct(labels) == target,
        wrong + labels.len() - unresolved_correct(labels) == correct + wrong + unresolved - target,
    decreases unresolved,
{
    if unresolved == 0 {
        Seq::empty()
    } else {
        let last_correct = target > correct;
        let prior_target = if last_correct { (target - 1) as nat } else { target };
        let prefix = pool_score_attainable(correct, wrong, (unresolved - 1) as nat, prior_target);
        let labels = prefix.push(last_correct);
        assert(labels.drop_last() =~= prefix);
        labels
    }
}

spec fn reaches_threshold(correct: nat, labels: Seq<bool>, threshold: nat) -> bool {
    correct + unresolved_correct(labels) >= threshold
}

// The two compatible completions returned here realize opposite decisions
// exactly when the threshold lies strictly above the lower bound and at or below the upper.
proof fn pool_threshold_decision(correct: nat, wrong: nat, unresolved: nat, threshold: nat)
    -> (endpoints: (Seq<bool>, Seq<bool>))
    ensures
        (forall|labels: Seq<bool>| labels.len() == unresolved ==>
            #[trigger] reaches_threshold(correct, labels, threshold)) == (correct >= threshold),
        (forall|labels: Seq<bool>| labels.len() == unresolved ==>
            !(#[trigger] reaches_threshold(correct, labels, threshold))) == (correct + unresolved < threshold),
        endpoints.0.len() == unresolved && endpoints.1.len() == unresolved,
        (!reaches_threshold(correct, endpoints.0, threshold) &&
            reaches_threshold(correct, endpoints.1, threshold)) == (correct < threshold <= correct + unresolved),
{
    let low = pool_score_attainable(correct, wrong, unresolved, correct);
    let high = pool_score_attainable(correct, wrong, unresolved, correct + unresolved);
    assert forall|labels: Seq<bool>| labels.len() == unresolved implies
        correct <= correct + #[trigger] unresolved_correct(labels) <= correct + unresolved by {
        pool_score_bounds(correct, wrong, labels);
    }
    assert(reaches_threshold(correct, low, threshold) == (correct >= threshold));
    assert(reaches_threshold(correct, high, threshold) == (correct + unresolved >= threshold));
    (low, high)
}

// A ticket identifies one full path of assignments, reports and independent
// adjudications in a finite probability space. Tickets have equal mass; distinct
// tickets may represent the same path to encode rational probability weights.
// events[i] contains the paths on which the selected observation occurs at look i.
spec fn consecutive(space: Set<nat>, events: Seq<Set<nat>>, looks: nat) -> Set<nat>
    recommends looks <= events.len(),
    decreases looks,
{
    if looks == 0 { space } else {
        consecutive(space, events, (looks - 1) as nat).intersect(events[looks - 1])
    }
}

// Conditional on the preceding run, at most numerator/denominator of its
// mass continues. Empty conditioning events have empty successors.
spec fn continuation_bounded(
    space: Set<nat>, events: Seq<Set<nat>>, i: nat, numerator: nat, denominator: nat,
) -> bool
    recommends i < events.len(),
{
    consecutive(space, events, i + 1).len() * denominator
        <= consecutive(space, events, i).len() * numerator
}

// For a missed detection choose numerator/denominator = 1 - p. This
// conditional bound permits different papers, partners and dependence across looks.
proof fn consecutive_observation_bound(
    space: Set<nat>, events: Seq<Set<nat>>, looks: nat, numerator: nat, denominator: nat,
)
    requires
        space.finite(), space.len() > 0, looks <= events.len(),
        denominator > 0, numerator <= denominator,
        forall|i:nat| i < looks ==>
            #[trigger] continuation_bounded(space, events, i, numerator, denominator),
    ensures
        consecutive(space, events, looks).finite(),
        consecutive(space, events, looks).len() * pow(denominator as int, looks)
            <= space.len() * pow(numerator as int, looks),
    decreases looks,
{
    reveal(pow);
    if looks > 0 {
        let prev = (looks - 1) as nat;
        consecutive_observation_bound(space, events, prev, numerator, denominator);
        assert(continuation_bounded(space, events, prev, numerator, denominator));
        let old = consecutive(space, events, prev).len() as int;
        let new = consecutive(space, events, looks).len() as int;
        let d = denominator as int;
        let q = numerator as int;
        let d_power = pow(d, prev);
        let q_power = pow(q, prev);
        lemma_pow_positive(d, prev);
        lemma_mul_inequality(new * d, old * q, d_power);
        lemma_mul_inequality(old * d_power, space.len() * q_power, q);
        lemma_mul_is_associative(new, d, d_power);
        lemma_mul_is_associative(old, q, d_power);
        lemma_mul_is_associative(old, d_power, q);
        lemma_mul_is_commutative(q, d_power);
        lemma_mul_is_associative(space.len() as int, q_power, q);
        lemma_mul_is_commutative(q_power, q);
    }
}

// Predeclare the focal account, comparison and orientation. Each event is
// "only A was wrong" on independently adjudicated matched evidence. If the
// conditional null gives that event probability at most one half, a run of k
// such events has probability at most 1 / 2^k.
proof fn matched_direction_bound(space: Set<nat>, only_a_wrong: Seq<Set<nat>>, k: nat)
    requires
        space.finite(), space.len() > 0, k <= only_a_wrong.len(),
        forall|i:nat| i < k ==> #[trigger] continuation_bounded(space, only_a_wrong, i, 1, 2),
    ensures consecutive(space, only_a_wrong, k).len() * pow(2, k) <= space.len(),
{
    consecutive_observation_bound(space, only_a_wrong, k, 1, 2);
    lemma1_pow(k);
}

// If every look has exactly the same blind spot, any positive number of looks
// leaves that same mass undetected. Setting blind = space covers no opportunity.
proof fn repeated_blind_spot(
    space: Set<nat>, miss: Seq<Set<nat>>, blind: Set<nat>, looks: nat,
)
    requires
        0 < looks <= miss.len(),
        forall|i:int| 0 <= i < looks ==> #[trigger] miss[i] == blind,
    ensures consecutive(space, miss, looks) == space.intersect(blind),
    decreases looks,
{
    if looks > 1 {
        repeated_blind_spot(space, miss, blind, (looks - 1) as nat);
    } else {
        assert(consecutive(space, miss, 0) == space);
    }
    assert(miss[looks - 1] == blind);
    assert(consecutive(space, miss, looks) =~= space.intersect(blind));
}

// Index every account, direction or look included in the search. Measure all
// its false-alert events on the same null sample space. Overlaps are arbitrary.
spec fn alert_totals(space: Set<nat>, alerts: Seq<Set<nat>>, n: nat) -> (Set<nat>, nat)
    recommends n <= alerts.len(),
    decreases n,
{
    if n == 0 { (Set::empty(), 0) } else {
        let previous = alert_totals(space, alerts, (n - 1) as nat);
        let next = space.intersect(alerts[n - 1]);
        (previous.0.union(next), previous.1 + next.len())
    }
}

proof fn false_alert_union_bound(space: Set<nat>, alerts: Seq<Set<nat>>, n: nat)
    requires space.finite(), space.len() > 0, n <= alerts.len(),
    ensures
        alert_totals(space, alerts, n).0.finite(),
        alert_totals(space, alerts, n).0.len() <= alert_totals(space, alerts, n).1,
        forall|ticket:nat| #[trigger] alert_totals(space, alerts, n).0.contains(ticket) <==>
            (space.contains(ticket) && exists|i:int| 0 <= i < n && #[trigger] alerts[i].contains(ticket)),
    decreases n,
{
    if n > 0 {
        let prev = (n - 1) as nat;
        false_alert_union_bound(space, alerts, prev);
        vstd::set_lib::lemma_len_union(alert_totals(space, alerts, prev).0, space.intersect(alerts[prev as int]));
        assert forall|ticket:nat| #[trigger] alert_totals(space, alerts, n).0.contains(ticket) <==>
            (space.contains(ticket) && exists|i:int| 0 <= i < n && #[trigger] alerts[i].contains(ticket)) by {
            if alerts[prev as int].contains(ticket) {
                assert(exists|i:int| 0 <= i < n && #[trigger] alerts[i].contains(ticket));
            }
        }
    }
}

// Fix A, the paper and the prior history. In this conditional sample space
// each eligible partner has exactly one equally likely ticket: its account ID.
// Under the stated null, A contributes no failure, and only a partner in
// susceptible can cause this pair to fail. No prevalence is inferred from votes.
proof fn uniform_partner_failure_bound(
    eligible: Set<nat>, susceptible: Set<nat>, pair_failed: Set<nat>, maximum: nat,
)
    requires
        eligible.finite(), eligible.len() > 0, maximum <= eligible.len(),
        eligible.intersect(susceptible).len() <= maximum,
        forall|partner:nat| eligible.contains(partner) && pair_failed.contains(partner) ==>
            susceptible.contains(partner),
    ensures
        eligible.intersect(pair_failed).len() <= maximum,
        continuation_bounded(eligible, seq![pair_failed], 0, maximum, eligible.len()),
{
    let failures = eligible.intersect(pair_failed);
    let possible_causes = eligible.intersect(susceptible);
    assert(failures.subset_of(possible_causes));
    vstd::set_lib::lemma_len_subset(failures, possible_causes);
    lemma_mul_inequality(failures.len() as int, maximum as int, eligible.len() as int);
    lemma_mul_is_commutative(maximum as int, eligible.len() as int);
    assert(consecutive(eligible, seq![pair_failed], 0) == eligible);
    assert(consecutive(eligible, seq![pair_failed], 1) == failures);
}
// Each entry is an independently confirmed failed group. The source is a
// participant in that group. A common cause across groups is an extra premise.
proof fn same_source_lies_in_group_intersection(
    groups: Seq<Set<u64>>, sources: Seq<u64>, candidate: u64,
) -> (common: Set<u64>)
    requires
        groups.len() > 0, sources.len() == groups.len(),
        forall|i:int| 0 <= i < groups.len() ==> groups[i].contains(sources[i]),
        forall|i:int| 0 <= i < groups.len() ==> #[trigger] sources[i] == sources[0],
    ensures
        forall|id:u64| common.contains(id) <==>
            (forall|i:int| 0 <= i < groups.len() ==> groups[i].contains(id)),
        common.contains(sources[0]),
        common == set![candidate] ==> sources[0] == candidate,
{
    let common = Set::new(|id:u64| forall|i:int| 0 <= i < groups.len() ==> groups[i].contains(id));
    assert forall|i:int| 0 <= i < groups.len() implies groups[i].contains(sources[0]) by {
        assert(sources[i] == sources[0]);
    }
    common
}

// In the same two confirmed failed groups, distinct partners can cause both
// failures while the only common participant causes neither.
proof fn different_sources_share_an_innocent_participant(a: u64, b: u64, c: u64)
    -> (example: (Seq<Set<u64>>, Seq<u64>))
    requires a != b, a != c, b != c,
    ensures
        example.0 == seq![set![a, b], set![a, c]], example.1 == seq![b, c],
        example.0[0].intersect(example.0[1]) == set![a],
        forall|i:int| 0 <= i < 2 ==>
            example.0[i].contains(example.1[i]) && example.1[i] != a,
{
    let groups = seq![set![a, b], set![a, c]];
    let sources = seq![b, c];
    assert(groups[0].intersect(groups[1]) =~= set![a]);
    assert forall|i:int| 0 <= i < 2 implies
        groups[i].contains(sources[i]) && sources[i] != a by {
        assert(i == 0 || i == 1);
    }
    (groups, sources)
}
}
