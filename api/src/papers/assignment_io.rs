//! Bounded projections for the review scheduler and idempotent, lease-fenced ticket writes.
use super::community::{authors, check_reviewer, docs, revision, text_field, REVIEWABLE};
use super::*;
use crate::publication_policy::assignment as policy;
use kameo::{
    actor::ActorRef,
    message::{Context, Message},
    Actor,
};
use mongodb::bson::DateTime;
use std::{convert::Infallible, sync::Weak};

const LOST_LEASE: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "paper_dispatch_lease_expired",
);

pub(crate) struct Worker(Weak<Application>);

impl Actor for Worker {
    type Args = Weak<Application>;
    type Error = Infallible;
    async fn on_start(app: Self::Args, _: ActorRef<Self>) -> std::result::Result<Self, Infallible> {
        Ok(Self(app))
    }
}

pub(crate) struct Inspect {
    pub account: String,
    pub until: DateTime,
}

#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    pub round: ObjectId,
    pub available: usize,
    guard: Document,
}

#[derive(Debug)]
pub(crate) enum Inspection {
    Existing(Value),
    Candidates(Vec<Candidate>),
}

#[derive(Clone)]
pub(crate) struct Commit {
    pub account: String,
    pub candidate: Candidate,
    pub ticket: ObjectId,
    pub until: DateTime,
}

#[derive(Debug)]
pub(crate) enum Outcome {
    Confirmed(Value),
    Conflict,
    Unknown,
}

impl Message<Inspect> for Worker {
    type Reply = Result<Inspection>;
    async fn handle(&mut self, query: Inspect, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        inspect(&self.0.upgrade().ok_or(LOST_LEASE)?, query).await
    }
}

impl Message<Commit> for Worker {
    type Reply = Result<Outcome>;
    async fn handle(&mut self, plan: Commit, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        commit(&self.0.upgrade().ok_or(LOST_LEASE)?, plan).await
    }
}

async fn own_assignment(
    rounds: &Collection<Document>,
    key: &str,
    now: DateTime,
    lease_valid: &Document,
) -> Result<Option<Value>> {
    let Some(row)=rounds.find_one(doc!{"status":{"$in":REVIEWABLE.to_vec()},"tickets":{"$elemMatch":{"account":key,"expiresAt":{"$gt":now}}}}).await? else {return Ok(None)};
    let tickets = docs(&row, "tickets")?;
    let ticket = tickets
        .iter()
        .find(|t| t.get_str("account").ok() == Some(key))
        .ok_or(DATA)?;
    if ticket.get_bool("claimed").ok() != Some(true) {
        let claimed = tickets
            .iter()
            .filter(|t| t.get_bool("claimed").ok() == Some(true))
            .count();
        if available(&row, i32::try_from(claimed).map_err(|_| DATA)?)? <= 0 {
            return Ok(Some(assignment(&row, ticket)?));
        }
        // A holder returning from an older release keeps the original ID and expiry.
        // Reserve a current seat if one remains; a live legacy report may still finish either way.
        let mut guard = revision(&row)?;
        guard.insert(
            "tickets",
            doc! {"$elemMatch":{"account":key,"id":text_field(ticket,"id")?,
            "expiresAt":{"$gt":now},"claimed":{"$ne":true}}},
        );
        guard.insert("$expr", lease_valid.clone());
        rounds
            .update_one(
                guard,
                doc! {"$set":{"tickets.$.claimed":true},"$inc":{"reviewRevision":1_i64}},
            )
            .await?;
    }
    Ok(Some(assignment(&row, ticket)?))
}

fn assignment(row: &Document, ticket: &Document) -> Result<Value> {
    let objection = row
        .get_document("objection")
        .ok()
        .and_then(|v| v.get_document("report").ok());
    Ok(
        json!({"paper":view(row)?,"assignmentId":text_field(ticket,"id")?,
        "expiresAt":ticket.get_datetime("expiresAt").map_err(|_|DATA)?.try_to_rfc3339_string().map_err(|_|DATA)?,
        "objection":objection}),
    )
}

fn claimed_seats() -> Document {
    doc! {"$size":{"$filter":{"input":{"$ifNull":["$tickets",[]]},
    "as":"ticket","cond":{"$eq":["$$ticket.claimed",true]}}}}
}

// Keep the indexed eligibility and random sampling inside MongoDB. Both ticket
// writes authorize their actual reservation from the sampled revision's inputs.
fn remaining_seats() -> Document {
    let required = doc! {"$cond":[{"$eq":["$status","adjudicating"]},policy::REFEREES_REQUIRED,
    {"$subtract":[{"$ifNull":["$approvalThreshold",3]},{"$ifNull":["$approvals",0]}]}]};
    doc! {"$subtract":[{"$add":[required,i64::from(policy::REDUNDANT_SEATS)]},claimed_seats()]}
}

fn available(row: &Document, claimed: i32) -> Result<i64> {
    Ok(policy::remaining(
        text_field(row, "status")? == "adjudicating",
        row.get_i32("approvalThreshold").unwrap_or(3),
        row.get_i32("approvals").unwrap_or(0),
        claimed,
    ))
}

/// Fold expired tickets into counters before reusing the slots. A ticket ID can match
/// this atomic removal only once. Closing a round and a concurrent sweep may both
/// see the same ticket without producing a second debit.
async fn collect_expired(
    rounds: &Collection<Document>,
    now: DateTime,
    lease_valid: &Document,
) -> Result<()> {
    let mut expired = rounds
        .aggregate([
            doc! {"$match":{"tickets.expiresAt":{"$lte":now},"$expr":lease_valid}},
            doc! {"$project":{"tickets":{"$filter":{"input":"$tickets","as":"ticket",
            "cond":{"$lte":["$$ticket.expiresAt",now]}}}}},
        ])
        .await?;
    while let Some(row) = expired.try_next().await? {
        let round = row.get_object_id("_id").map_err(|_| DATA)?;
        for ticket in docs(&row, "tickets")? {
            let id = text_field(ticket, "id")?;
            let mut increment = doc! {"reviewRevision":1_i64};
            let deadline = ticket
                .get_datetime("expiresAt")
                .map_err(|_| DATA)?
                .timestamp_millis();
            let marked = ticket.get_i32("timeoutPenalty").ok() == Some(1);
            let Some(debit) =
                policy::collect_timeout(Some(deadline), marked, now.timestamp_millis())
            else {
                continue;
            };
            if debit > 0 {
                let account = text_field(ticket, "account")?;
                increment.insert(format!("reviewTimeouts.{account}"), debit);
            }
            rounds
                .update_one(
                    doc! {"_id":round,"tickets":{"$elemMatch":{"id":id,"expiresAt":{"$lte":now}}},
                    "$expr":lease_valid},
                    doc! {"$pull":{"tickets":{"id":id}},"$inc":increment},
                )
                .await?;
        }
    }
    Ok(())
}

pub(crate) async fn inspect(app: &App, query: Inspect) -> Result<Inspection> {
    check_reviewer(app, &query.account).await?;
    let rounds = collection(app).await?;
    let now = DateTime::now();
    let lease_valid = doc! {"$lt":["$$NOW",query.until]};
    if let Some(task) = own_assignment(rounds, &query.account, now, &lease_valid).await? {
        return Ok(Inspection::Existing(task));
    }
    collect_expired(rounds, now, &lease_valid).await?;
    let mut eligible = doc! {"status":{"$in":REVIEWABLE.to_vec()},"decisionWork":{"$ne":"select"},
    "owner":{"$ne":&query.account},"reviewAuthors":{"$ne":&query.account},
    "tickets.account":{"$ne":&query.account},"votes.account":{"$ne":&query.account},
    "$expr":{"$gt":[remaining_seats(),0]}};
    // One more distinct round than all outstanding requests prevents a random
    // sample made entirely of locally reserved candidates from hiding a free round.
    let limit = crate::paper_dispatch::PENDING_LIMIT + 1;
    let mut candidates = Vec::new();
    let mut examined = Vec::new();
    while candidates.len() < limit {
        let wanted = limit - candidates.len();
        let mut rows = rounds
            .aggregate([
                doc! {"$match":&eligible},
                doc! {"$sample":{"size":wanted as i64}},
                doc! {"$project":{"_id":1,"owner":1,"status":1,"reviewRevision":1,
                "supersedes":1,"decisionSlot":1,"reviewAuthors":1,"approvalThreshold":1,"approvals":1,
                "claimed":claimed_seats(),
                "leaseValid":&lease_valid}},
            ])
            .await?;
        let mut count = 0;
        while let Some(row) = rows.try_next().await? {
            if !row.get_bool("leaseValid").map_err(|_| DATA)? {
                return Err(LOST_LEASE);
            }
            count += 1;
            let round = row.get_object_id("_id").map_err(|_| DATA)?;
            examined.push(round);
            if row.contains_key("decisionSlot")
                && !row.contains_key("reviewAuthors")
                && authors(rounds, &row).await?.contains(&query.account)
            {
                continue;
            }
            let seats = available(&row, row.get_i32("claimed").map_err(|_| DATA)?)?;
            if seats <= 0 {
                continue;
            }
            candidates.push(Candidate {
                round,
                available: usize::try_from(seats).map_err(|_| DATA)?,
                guard: revision(&row)?,
            });
        }
        if count < wanted {
            break;
        }
        eligible.insert("_id", doc! {"$nin":&examined});
    }
    if candidates.is_empty() {
        if let Some(task) =
            own_assignment(rounds, &query.account, DateTime::now(), &lease_valid).await?
        {
            return Ok(Inspection::Existing(task));
        }
    }
    Ok(Inspection::Candidates(candidates))
}

pub(crate) async fn commit(app: &App, plan: Commit) -> Result<Outcome> {
    let rounds = collection(app).await?;
    check_reviewer(app, &plan.account).await?;
    let id = plan.ticket.to_hex();
    let issued = plan.ticket.timestamp();
    let expires = DateTime::from_millis(policy::expires_at(issued.timestamp_millis()).ok_or(DATA)?);
    let lease_valid = doc! {"$lt":["$$NOW",plan.until]};
    let mut guard = plan.candidate.guard.clone();
    guard.insert(
        "$expr",
        doc! {"$and":[&lease_valid,{"$lt":["$$NOW",expires]}]},
    );
    let ticket = doc! {"account":&plan.account,"id":&id,"claimed":true,"issuedAt":issued,"expiresAt":expires,"timeoutPenalty":1_i32};
    let written = rounds
        .find_one_and_update(
            guard,
            doc! {"$push":{"tickets":&ticket},"$inc":{"reviewRevision":1_i64}},
        )
        .return_document(ReturnDocument::After)
        .await;
    let definite_conflict = match written {
        Ok(Some(row)) => {
            return Ok(assignment(&row, &ticket)
                .map(Outcome::Confirmed)
                .unwrap_or(Outcome::Unknown))
        }
        Ok(None) => true,
        Err(e) if store::duplicate_key(&e) => true,
        Err(_) => false,
    };
    // Returning a fresh choice after an ambiguous network failure could
    // race the original write. Reconcile the caller's majority receipt first.
    match own_assignment(rounds, &plan.account, DateTime::now(), &lease_valid).await {
        Ok(Some(task)) => Ok(Outcome::Confirmed(task)),
        Ok(None) if definite_conflict => Ok(Outcome::Conflict),
        _ => Ok(Outcome::Unknown),
    }
}
