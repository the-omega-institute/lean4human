//! Conditional safety of one findings-v1 round, checked under verify.publication.
use super::paper_workflow::{
    finding_ballot, finding_decision, finding_response, FindingBallot, FindingVerdict, Resolution,
};
use super::*;
use vstd::prelude::*;

verus! {

// ids[i] is the authenticated account of votes[i]. Each can vote only once.
proof fn supporters_bounded_by_accounts(
    votes: Seq<PriorPaperVote>, ids: Seq<u64>, bad: Set<u64>, end: nat,
)
    requires
        end <= votes.len(), end <= ids.len(), bad.finite(),
        forall|i:int, j:int| 0 <= i < j < end ==> ids[i] != ids[j],
        forall|i:int| 0 <= i < end && votes[i].supports ==> bad.contains(ids[i]),
    ensures paper_support_count(votes, end) <= bad.len(),
    decreases end,
{
    if end > 0 {
        let last = end - 1;
        if votes[last].supports {
            let id = ids[last];
            assert(bad.contains(id));
            assert forall|i:int| 0 <= i < last && votes[i].supports implies
                bad.remove(id).contains(ids[i]) by {
                assert(ids[i] != ids[last]);
            }
            supporters_bounded_by_accounts(votes, ids, bad.remove(id), last as nat);
        } else {
            supporters_bounded_by_accounts(votes, ids, bad, last as nat);
        }
    }
}

fn false_verification_requires_quorum(
    prior: &[PriorPaperVote], current: u64, required: usize, ballot: FindingBallot,
    adjudicating: bool, uncertain: bool, exhausted: bool,
    Ghost(ids): Ghost<Seq<u64>>, Ghost(bad): Ghost<Set<u64>>,
) -> (result: Option<PaperDecision>)
    requires
        ids.len() == prior.len(), bad.finite(),
        forall|i:int,j:int| 0 <= i < j < ids.len() ==> ids[i] != ids[j],
        forall|i:int| 0 <= i < ids.len() ==> ids[i] != current,
        forall|i:int| 0 <= i < ids.len() && prior@[i].supports ==> bad.contains(ids[i]),
        ballot is Support ==> bad.contains(current),
    ensures result matches Some(PaperDecision::Verify) ==> required <= bad.len(),
{
    let PaperVoteHistory::New(n) = paper_vote_history(prior) else { return None; };
    let supports = matches!(ballot, FindingBallot::Support);
    let Some(total) = paper_total_approvals(n, supports) else { return None; };
    let decision = finding_decision(ballot, adjudicating, total as usize, required, uncertain, exhausted);
    proof {
        if decision is Verify {
            assert forall|i:int| 0 <= i < ids.len() && prior@[i].supports implies
                bad.remove(current).contains(ids[i]) by { assert(ids[i] != current); }
            supporters_bounded_by_accounts(prior@, ids, bad.remove(current), ids.len());
        }
    }
    Some(decision)
}

// On a false claim an honest account neither raises it nor confirms it.
fn false_confirmation_requires_two(
    raiser: u64, reviewer: u64, matching_id: bool, evidence: bool, handback: bool,
    verdict: FindingVerdict, Ghost(bad): Ghost<Set<u64>>,
) -> (result: Resolution<u64>)
    requires bad.finite(), bad.contains(raiser), verdict is Confirmed ==> bad.contains(reviewer),
    ensures result matches Resolution::Award(a,b) ==>
        a == raiser && b == reviewer && a != b && bad.contains(a) && bad.contains(b) && bad.len() >= 2,
{
    let result = finding_response(raiser, reviewer, raiser != reviewer, matching_id, evidence, handback, verdict);
    proof {
        if result is Award {
            assert(bad.remove(raiser).contains(reviewer));
            assert(bad.remove(raiser).remove(reviewer).len() + 1 == bad.remove(raiser).len());
        }
    }
    result
}

// For a single open false finding, link the response to the actual ballot and decision.
fn false_finding_decision(
    raiser: u64, reviewer: u64, matching_id: bool, evidence: bool, handback: bool,
    verdict: FindingVerdict, supports: bool, approvals: usize, required: usize,
    uncertain: bool, exhausted: bool, Ghost(bad): Ghost<Set<u64>>,
) -> (result: Option<PaperDecision>)
    requires bad.finite(), bad.contains(raiser), verdict is Confirmed ==> bad.contains(reviewer),
    ensures result matches Some(PaperDecision::ConfirmObjection) ==>
        bad.len() >= 2 && raiser != reviewer && bad.contains(raiser) && bad.contains(reviewer),
{
    let reply = false_confirmation_requires_two(raiser, reviewer, matching_id, evidence, handback, verdict, Ghost(bad));
    if matches!(reply, Resolution::Invalid) { return None; }
    let pending = matches!(reply, Resolution::Pending);
    let confirmed = matches!(reply, Resolution::Award(_, _));
    let ballot = finding_ballot(handback || pending, confirmed, pending, supports)?;
    Some(finding_decision(ballot, true, approvals, required, uncertain, exhausted))
}

fn default_threshold_witnesses() {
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

    let object = finding_ballot(false, false, true, false).unwrap();
    let pending = finding_decision(object, false, 0, 3, false, false);
    assert(pending is Adjudicate);
    let award = finding_response(1u64, 2u64, true, true, true, false, FindingVerdict::Confirmed);
    assert(award matches Resolution::Award(1,2));
    let confirm = finding_ballot(false, matches!(award, Resolution::Award(_, _)), false, false).unwrap();
    let decision = finding_decision(confirm, true, 0, 3, false, false);
    assert(decision is ConfirmObjection);
}
}
