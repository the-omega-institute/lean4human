//! Decisions at the participant boundary. GitHub and MongoDB supply the observations.
#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

pub enum Participant {
    Allowed,
    CredentialRequired,
    Rejected,
}

#[cfg_attr(verus_keep_ghost, verus_spec(decision => ensures
    (decision matches Participant::Allowed) <==> person && (delegation != bearer),
    (decision matches Participant::CredentialRequired) <==> person && !delegation && !bearer,
    (decision matches Participant::Rejected) <==> !person || (delegation && bearer),
))]
pub fn participant(person: bool, delegation: bool, bearer: bool) -> Participant {
    if !person || (delegation && bearer) {
        Participant::Rejected
    } else if delegation || bearer {
        Participant::Allowed
    } else {
        Participant::CredentialRequired
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok =>
    ensures ok <==> empty_body && no_query && valid_run && valid_attempt,
))]
pub fn command(empty_body: bool, no_query: bool, valid_run: bool, valid_attempt: bool) -> bool {
    empty_body && no_query && valid_run && valid_attempt
}

pub struct Pull {
    pub number: u64,
    pub id: u64,
    pub expected_id: Option<u64>,
    pub repository: u64,
    pub main: bool,
    pub head_repository: u64,
    pub same_branch: bool,
    pub same_head: bool,
    pub author: u64,
}

/// GitHub may omit the run-to-PR link for a fork. In that case the caller has
/// located a unique numbered artifact from the original job's upload window.
#[cfg_attr(verus_keep_ghost, verus_spec(owned =>
    ensures owned <==> number > 0 && pull.number == number && pull.id > 0
        && (pull.expected_id.is_none() || pull.expected_id == Some(pull.id))
        && repository > 0 && pull.repository == repository && pull.main
        && head_repository > 0 && pull.head_repository == head_repository
        && pull.same_branch && pull.same_head && bound > 0 && pull.author == bound,
))]
pub fn owned_pull(
    pull: Pull,
    number: u64,
    repository: u64,
    head_repository: u64,
    bound: u64,
) -> bool {
    number > 0
        && pull.number == number
        && pull.id > 0
        && (pull.expected_id.is_none() || pull.expected_id == Some(pull.id))
        && repository > 0
        && pull.repository == repository
        && pull.main
        && head_repository > 0
        && pull.head_repository == head_repository
        && pull.same_branch
        && pull.same_head
        && bound > 0
        && pull.author == bound
}

pub enum Request {
    Read,
    Missing,
    Verify,
}

#[cfg_attr(verus_keep_ghost, verus_spec(action => ensures
    (action matches Request::Read) <==> own,
    (action matches Request::Missing) <==> !own && !post,
    (action matches Request::Verify) <==> !own && post,
))]
pub fn request(post: bool, own: bool) -> Request {
    if own {
        Request::Read
    } else if post {
        Request::Verify
    } else {
        Request::Missing
    }
}

/// A released, unverified webhook can use the remaining original claim budget
/// once. Active leases, archives, prior requests and final decisions are preserved.
#[cfg_attr(verus_keep_ghost, verus_spec(schedule => ensures
    schedule <==> !scheduled && !sealed && !requested && 0 <= claims < limit
        && (unverified || (fresh && claims == 0)),
))]
pub fn enqueue(
    scheduled: bool,
    sealed: bool,
    requested: bool,
    claims: i32,
    limit: i32,
    unverified: bool,
    fresh: bool,
) -> bool {
    !scheduled
        && !sealed
        && !requested
        && claims >= 0
        && claims < limit
        && (unverified || (fresh && claims == 0))
}

#[cfg_attr(not(verus_keep_ghost), derive(serde::Serialize, utoipa::ToSchema))]
#[cfg_attr(not(verus_keep_ghost), serde(rename_all = "lowercase"))]
pub enum Status {
    Pending,
    Proved,
    Disproved,
    Unverified,
}

/// A remaining merge lease must not hide an already published proof.
#[cfg_attr(verus_keep_ghost, verus_spec(status => ensures
    (status matches Status::Proved) <==> published && proved && !disproved,
    (status matches Status::Disproved) <==> published && !proved && disproved,
    (status matches Status::Pending) <==> !published && due,
    (status matches Status::Unverified) <==> (published && proved == disproved) || (!published && !due),
))]
pub fn status(published: bool, proved: bool, disproved: bool, due: bool) -> Status {
    match (published, proved, disproved) {
        (true, true, false) => Status::Proved,
        (true, false, true) => Status::Disproved,
        (false, _, _) if due => Status::Pending,
        _ => Status::Unverified,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(accepted => ensures
    accepted <==> post && status is Pending,
))]
pub fn accepted(post: bool, status: &Status) -> bool {
    post && matches!(status, Status::Pending)
}
