//! Only the coordinator chooses rounds and retains callers. Storage workers reply
//! with observations or confirmed writes. All scheduler transitions are synchronous.
use super::*;
use crate::papers::assignment_io::{Candidate, Commit, Inspect, Inspection, Outcome, Worker};
use mongodb::bson::oid::ObjectId;
use std::{
    collections::{HashMap, VecDeque},
    convert::Infallible,
    time::Instant,
};
use tokio::task::JoinSet;

pub(crate) const PENDING_LIMIT: usize = 64;
// The store's eight-connection pool also serves ordinary portal requests.
const IO_WORKERS: usize = 4;
type Answer = std::result::Result<Value, Failure>;

struct Lease {
    app: Weak<Application>,
    incarnation: String,
    cached: Option<(Instant, DateTime)>,
}

impl Actor for Lease {
    type Args = Self;
    type Error = Infallible;
    async fn on_start(args: Self, _: ActorRef<Self>) -> std::result::Result<Self, Infallible> {
        Ok(args)
    }
}

struct Fence;
impl Message<Fence> for Lease {
    type Reply = Result<DateTime>;
    async fn handle(&mut self, _: Fence, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        let now = Instant::now();
        if let Some((refresh_at, until)) = self.cached {
            if now < refresh_at {
                return Ok(until);
            }
        }
        let app = self.app.upgrade().ok_or(DOWN)?;
        let row = directory(&app)
            .find_one_and_update(
                doc! {"_id":OWNER,"incarnation":&self.incarnation},
                vec![renew()],
            )
            .return_document(ReturnDocument::After)
            .await?
            .ok_or(DOWN)?;
        let until = *row.get_datetime("until").map_err(|_| DOWN)?;
        // Local monotonic time is just a cache deadline. Mongo checks the server
        // timestamp again in the same operation that writes the assignment.
        self.cached = Some((now + Duration::from_millis(LEASE_MS as u64 / 2), until));
        Ok(until)
    }
}

#[derive(Clone)]
struct Reservation {
    candidate: Candidate,
    ticket: ObjectId,
}

struct Pending {
    replies: Vec<ReplySender<Answer>>,
    reservation: Option<Reservation>,
    uncertain: bool,
}

enum Observation {
    Inspected(Inspection),
    Committed(Outcome),
    Failed(Failure),
}

struct Completed {
    worker: ActorRef<Worker>,
    account: String,
    result: Observation,
}

struct ForgetUncertain {
    account: String,
    ticket: ObjectId,
    attempt: u64,
}

#[derive(RemoteActor)]
pub(super) struct AssignmentActor {
    incarnation: String,
    lease: ActorRef<Lease>,
    idle: Vec<ActorRef<Worker>>,
    workers: Vec<ActorRef<Worker>>,
    pending: HashMap<String, Pending>,
    queue: VecDeque<String>,
    blocked: Vec<String>,
    active: JoinSet<()>,
    timers: JoinSet<()>,
    expiry: HashMap<String, (u64, tokio::task::AbortHandle)>,
    attempt: u64,
    #[cfg(test)]
    gate: Option<tests::CommitGate>,
}

impl Actor for AssignmentActor {
    type Args = (Weak<Application>, String);
    type Error = Infallible;

    async fn on_start(
        (app, incarnation): Self::Args,
        _: ActorRef<Self>,
    ) -> std::result::Result<Self, Infallible> {
        let workers: Vec<_> = (0..IO_WORKERS)
            .map(|_| Worker::spawn(app.clone()))
            .collect();
        Ok(Self {
            lease: Lease::spawn(Lease {
                app,
                incarnation: incarnation.clone(),
                cached: None,
            }),
            incarnation,
            idle: workers.clone(),
            workers,
            pending: HashMap::new(),
            queue: VecDeque::new(),
            blocked: Vec::new(),
            active: JoinSet::new(),
            timers: JoinSet::new(),
            expiry: HashMap::new(),
            attempt: 0,
            #[cfg(test)]
            gate: None,
        })
    }
    async fn on_stop(
        &mut self,
        _: WeakActorRef<Self>,
        _: ActorStopReason,
    ) -> std::result::Result<(), Infallible> {
        self.timers.shutdown().await;
        // Keep the generation registered until all dispatched writes have returned.
        while self.active.join_next().await.is_some() {}
        for worker in &self.workers {
            let _ = worker.stop_gracefully().await;
            worker.wait_for_shutdown().await;
        }
        let _ = self.lease.stop_gracefully().await;
        self.lease.wait_for_shutdown().await;
        for (_, pending) in self.pending.drain() {
            send(pending.replies, Err(Failure::Unavailable));
        }
        Ok(())
    }
}

fn send(replies: Vec<ReplySender<Answer>>, value: Answer) {
    for reply in replies {
        reply.send(value.clone());
    }
}

#[remote_message]
impl Message<Assign> for AssignmentActor {
    type Reply = DelegatedReply<Answer>;
    async fn handle(
        &mut self,
        Assign(account): Assign,
        ctx: &mut Context<Self, Self::Reply>,
    ) -> Self::Reply {
        let (delegated, reply) = ctx.reply_sender();
        let Some(reply) = reply else { return delegated };
        #[cfg(test)]
        super::tests::HANDLED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(p) = self.pending.get_mut(&account) {
            if p.replies.len() >= PENDING_LIMIT {
                reply.send(Err(Failure::Unavailable));
                return delegated;
            }
            p.replies.push(reply);
            if !p.uncertain || p.replies.len() > 1 {
                return delegated;
            }
            if let Some((_, timer)) = self.expiry.remove(&account) {
                timer.abort();
            }
        } else {
            if self.pending.len() >= PENDING_LIMIT {
                reply.send(Err(Failure::Unavailable));
                return delegated;
            }
            self.pending.insert(
                account.clone(),
                Pending {
                    replies: vec![reply],
                    reservation: None,
                    uncertain: false,
                },
            );
        }
        self.queue.push_back(account);
        self.dispatch(ctx.actor_ref());
        delegated
    }
}

impl AssignmentActor {
    fn dispatch(&mut self, this: &ActorRef<Self>) {
        while self.active.try_join_next().is_some() {}
        while self.timers.try_join_next().is_some() {}
        while !self.idle.is_empty() && !self.queue.is_empty() {
            let worker = self.idle.pop().unwrap();
            let account = self.queue.pop_front().unwrap();
            let pending = &self.pending[&account];
            let reservation = pending.reservation.clone();
            let reconciling = pending.uncertain;
            let this = this.clone();
            let lease = self.lease.clone();
            #[cfg(test)]
            let gate = self.gate.clone();
            self.active.spawn(async move {
                #[cfg(test)]
                if reservation.is_some() {
                    if let Some(gate) = &gate {
                        gate.hold(&account).await;
                    }
                }
                let result = match lease.ask(Fence).await {
                    Err(_) if reconciling => Observation::Committed(Outcome::Unknown),
                    Err(_) => Observation::Failed(Failure::Unavailable),
                    Ok(until) => match reservation {
                        Some(r) => match worker
                            .ask(Commit {
                                account: account.clone(),
                                candidate: r.candidate,
                                ticket: r.ticket,
                                until,
                            })
                            .await
                        {
                            #[cfg(test)]
                            Ok(Outcome::Confirmed(_))
                                if gate.as_ref().is_some_and(|g| g.lose_response(&account)) =>
                            {
                                Observation::Committed(Outcome::Unknown)
                            }
                            Ok(result) => Observation::Committed(result),
                            Err(SendError::HandlerError(error))
                                if reconciling && error.0 != StatusCode::FORBIDDEN =>
                            {
                                Observation::Committed(Outcome::Unknown)
                            }
                            Err(SendError::HandlerError(error)) => {
                                Observation::Failed(failure(error))
                            }
                            // A lost callback can follow a successful write.
                            Err(_) => Observation::Committed(Outcome::Unknown),
                        },
                        None => match worker
                            .ask(Inspect {
                                account: account.clone(),
                                until,
                            })
                            .await
                        {
                            Ok(result) => Observation::Inspected(result),
                            Err(SendError::HandlerError(error)) => {
                                Observation::Failed(failure(error))
                            }
                            Err(_) => Observation::Failed(Failure::Unavailable),
                        },
                    },
                };
                let _ = this
                    .tell(Completed {
                        worker,
                        account,
                        result,
                    })
                    .await;
            });
        }
    }

    fn wake_blocked(&mut self) {
        self.queue.extend(self.blocked.drain(..));
    }
    fn finish(&mut self, account: &str, value: Answer) {
        let p = self.pending.remove(account).unwrap();
        if let Some((_, timer)) = self.expiry.remove(account) {
            timer.abort();
        }
        if p.reservation.is_some() {
            self.wake_blocked();
        }
        if let Ok(ref v) = value {
            summer::tracing::info!(event="paper_dispatch_handled",holder=%self.incarnation,assigned=v.get("assignmentId").is_some());
        }
        send(p.replies, value);
    }

    fn inspected(&mut self, account: String, inspection: Inspection) {
        let candidates = match inspection {
            Inspection::Existing(value) => return self.finish(&account, Ok(value)),
            Inspection::Candidates(candidates) if candidates.is_empty() => {
                return self.finish(&account, Ok(serde_json::json!({"paper":null})))
            }
            Inspection::Candidates(candidates) => candidates,
        };
        // The storage snapshot can predate other workers' writes. Reserve against
        // both the sampled capacity and the not-yet-confirmed choices in memory.
        let chosen = candidates.into_iter().find(|c| {
            let reserved = self
                .pending
                .values()
                .filter_map(|p| p.reservation.as_ref())
                .filter(|r| r.candidate.round == c.round)
                .count();
            crate::publication_policy::assignment::can_reserve(c.available, reserved)
        });
        if let Some(candidate) = chosen {
            self.pending.get_mut(&account).unwrap().reservation = Some(Reservation {
                candidate,
                ticket: ObjectId::new(),
            });
            self.queue.push_back(account);
        } else {
            // When a writer completes, take a fresh database snapshot. An
            // unconfirmed reservation alone cannot justify replying "no papers".
            self.blocked.push(account);
        }
    }
}

fn failure(error: ApiError) -> Failure {
    if error.0 == StatusCode::FORBIDDEN {
        Failure::Restricted
    } else {
        Failure::Unavailable
    }
}

impl Message<Completed> for AssignmentActor {
    type Reply = ();
    async fn handle(&mut self, done: Completed, ctx: &mut Context<Self, ()>) {
        let Completed {
            worker,
            account,
            result,
        } = done;
        self.idle.push(worker);
        match result {
            Observation::Inspected(result) => self.inspected(account, result),
            Observation::Failed(error) => self.finish(&account, Err(error)),
            Observation::Committed(Outcome::Confirmed(value)) => self.finish(&account, Ok(value)),
            Observation::Committed(Outcome::Conflict) => {
                let pending = self.pending.get_mut(&account).unwrap();
                pending.reservation = None;
                pending.uncertain = false;
                self.wake_blocked();
                self.queue.push_back(account);
            }
            Observation::Committed(Outcome::Unknown) => {
                let p = self.pending.get_mut(&account).unwrap();
                p.uncertain = true;
                send(std::mem::take(&mut p.replies), Err(Failure::Unavailable));
                let ticket = p.reservation.as_ref().unwrap().ticket;
                self.attempt += 1;
                let attempt = self.attempt;
                let expiry_account = account.clone();
                let this = ctx.actor_ref().downgrade();
                let timer = self.timers.spawn(async move {
                    // After a full server lease the original command can no
                    // longer create a new ticket. Future inspections recover any
                    // existing durable ticket using the account's unique index.
                    tokio::time::sleep(Duration::from_millis(LEASE_MS as u64)).await;
                    if let Some(this) = this.upgrade() {
                        let _ = this
                            .tell(ForgetUncertain {
                                account,
                                ticket,
                                attempt,
                            })
                            .await;
                    }
                });
                self.expiry.insert(expiry_account, (attempt, timer));
            }
        }
        self.dispatch(ctx.actor_ref());
    }
}

impl Message<ForgetUncertain> for AssignmentActor {
    type Reply = ();
    async fn handle(&mut self, msg: ForgetUncertain, ctx: &mut Context<Self, ()>) {
        if self.expiry.get(&msg.account).map(|(attempt, _)| *attempt) == Some(msg.attempt)
            && self.pending.get(&msg.account).is_some_and(|p| {
                p.uncertain
                    && p.reservation
                        .as_ref()
                        .is_some_and(|r| r.ticket == msg.ticket)
            })
        {
            self.finish(&msg.account, Err(Failure::Unavailable));
            self.dispatch(ctx.actor_ref());
        }
    }
}

#[cfg(test)]
impl Message<super::tests::CommitGate> for AssignmentActor {
    type Reply = ();
    async fn handle(&mut self, gate: super::tests::CommitGate, _: &mut Context<Self, ()>) {
        self.gate = Some(gate);
    }
}
