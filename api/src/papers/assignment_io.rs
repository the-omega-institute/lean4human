//! Bounded projections for the review scheduler and idempotent, lease-fenced ticket writes.
use super::community::{authors, check_reviewer, docs, revision, text_field, REVIEWABLE};
use super::*;
use kameo::{
    actor::ActorRef,
    message::{Context, Message},
    Actor,
};
use mongodb::bson::DateTime;
use std::{convert::Infallible, sync::Weak};

const DAY_MS: i64 = 86_400_000;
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
        // A holder returning from an older release keeps the original ID and expiry.
        // Reserve a current seat if one remains; a live legacy report may still finish either way.
        let mut guard = revision(&row)?;
        guard.insert(
            "tickets",
            doc! {"$elemMatch":{"account":key,"id":text_field(ticket,"id")?,
            "expiresAt":{"$gt":now},"claimed":{"$ne":true}}},
        );
        guard.insert(
            "$expr",
            doc! {"$and":[lease_valid,{"$gt":[remaining_seats(),0]}]},
        );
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

fn remaining_seats() -> Document {
    let limit = doc! {"$cond":[{"$eq":["$status","adjudicating"]},1,
    {"$subtract":[{"$ifNull":["$approvalThreshold",3]},{"$ifNull":["$approvals",0]}]}]};
    let reserved = doc! {"$size":{"$filter":{"input":{"$ifNull":["$tickets",[]]},
    "as":"ticket","cond":{"$eq":["$$ticket.claimed",true]}}}};
    doc! {"$subtract":[limit,reserved]}
}

pub(crate) async fn inspect(app: &App, query: Inspect) -> Result<Inspection> {
    check_reviewer(app, &query.account).await?;
    let rounds = collection(app).await?;
    let now = DateTime::now();
    let lease_valid = doc! {"$lt":["$$NOW",query.until]};
    if let Some(task) = own_assignment(rounds, &query.account, now, &lease_valid).await? {
        return Ok(Inspection::Existing(task));
    }
    rounds.update_many(
        doc! {"status":{"$in":REVIEWABLE.to_vec()},"tickets.expiresAt":{"$lte":now},"$expr":&lease_valid},
        doc! {"$pull":{"tickets":{"expiresAt":{"$lte":now}}},"$inc":{"reviewRevision":1_i64}},
    ).await?;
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
                "supersedes":1,"decisionSlot":1,"reviewAuthors":1,"available":remaining_seats(),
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
            candidates.push(Candidate {
                round,
                available: usize::try_from(row.get_i32("available").map_err(|_| DATA)?)
                    .map_err(|_| DATA)?,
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
    let expires = DateTime::from_millis(issued.timestamp_millis() + DAY_MS);
    let lease_valid = doc! {"$lt":["$$NOW",plan.until]};
    let mut guard = plan.candidate.guard.clone();
    guard.insert(
        "$expr",
        doc! {"$and":[&lease_valid,{"$lt":["$$NOW",expires]}]},
    );
    let ticket = doc! {"account":&plan.account,"id":&id,"claimed":true,"issuedAt":issued,"expiresAt":expires};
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
