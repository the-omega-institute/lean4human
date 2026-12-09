//! One in-flight GET per authorized immutable resource. The caller holding the
//! ticket uses its own installation token. The cluster mailbox sees only the
//! resource identity and validated bytes (or a redacted provider failure).
use super::github::{Failure, FailureCode};
use crate::file_routing::FileOwner;
use kameo::prelude::*;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, future::Future, time::Duration};
use tokio::{
    task::{AbortHandle, JoinSet},
    time::Instant,
};
use uuid::Uuid;

const MAX_FILES: usize = 128;
const MAX_WAITERS: usize = 16;
// Covers the provider's eight-second GET and allows its caller to report the result.
const TICKET_LIFETIME: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) enum ReadScope {
    Generate,
    Evidence(u64),
    Target(u64),
}

impl ReadScope {
    pub(super) fn covers(self, repository: u64) -> bool {
        crate::publication_policy::file_read_scope(
            repository,
            match self {
                Self::Generate => None,
                Self::Evidence(id) | Self::Target(id) => Some(id),
            },
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) struct FileKey {
    pub app: String,
    pub installation: String,
    pub scope: ReadScope,
    pub repository: u64,
    pub revision: String,
    pub path: String,
}

type Contents = Result<Vec<u8>, Failure>;

#[derive(Serialize, Deserialize)]
struct Begin(FileKey);

#[derive(Debug, Serialize, Deserialize)]
enum ReadReply {
    Fetch(Uuid),
    Finished(Contents),
}

type Reply = Result<ReadReply, ()>;

#[derive(Serialize, Deserialize)]
struct Complete {
    key: FileKey,
    ticket: Uuid,
    result: Contents,
}

#[derive(Serialize, Deserialize)]
struct OfferFile(FileKey, Uuid);

struct Expire(FileKey, Uuid);

struct Pending {
    ticket: Uuid,
    waiters: Vec<ReplySender<Reply>>,
    expiry: AbortHandle,
}

#[derive(RemoteActor, Default)]
pub(crate) struct FileActor {
    pending: HashMap<FileKey, Pending>,
    timers: JoinSet<()>,
}

impl Actor for FileActor {
    type Args = ();
    type Error = std::convert::Infallible;

    async fn on_start(_: (), _: ActorRef<Self>) -> Result<Self, Self::Error> {
        Ok(Self::default())
    }

    async fn on_stop(
        &mut self,
        _: WeakActorRef<Self>,
        _: ActorStopReason,
    ) -> Result<(), Self::Error> {
        self.timers.shutdown().await;
        for (_, pending) in self.pending.drain() {
            for reply in pending.waiters {
                reply.send(Err(()));
            }
        }
        Ok(())
    }
}

#[remote_message]
impl Message<Begin> for FileActor {
    type Reply = DelegatedReply<Reply>;

    async fn handle(
        &mut self,
        Begin(key): Begin,
        ctx: &mut Context<Self, Self::Reply>,
    ) -> Self::Reply {
        let (delegated, reply) = ctx.reply_sender();
        let Some(reply) = reply else { return delegated };
        while self.timers.try_join_next().is_some() {}
        if let Some(active) = self.pending.get_mut(&key) {
            if active.waiters.len() < MAX_WAITERS {
                active.waiters.push(reply);
                summer::tracing::debug!(event = "github_pinned_file_joined");
            } else {
                reply.send(Err(()));
            }
        } else if self.pending.len() >= MAX_FILES {
            reply.send(Err(()));
        } else {
            let ticket = Uuid::new_v4();
            let expire = Expire(key.clone(), ticket);
            let weak = ctx.actor_ref().downgrade();
            let expiry = self.timers.spawn(async move {
                tokio::time::sleep(TICKET_LIFETIME).await;
                if let Some(actor) = weak.upgrade() {
                    let _ = actor.tell(expire).await;
                }
            });
            self.pending.insert(
                key,
                Pending {
                    ticket,
                    waiters: Vec::new(),
                    expiry,
                },
            );
            reply.send(Ok(ReadReply::Fetch(ticket)));
        }
        delegated
    }
}

impl FileActor {
    fn finish(&mut self, key: &FileKey, ticket: Uuid, result: Option<Contents>) {
        let Some(active) = self.pending.get(key) else {
            return;
        };
        if active.ticket != ticket {
            return;
        }
        let active = self.pending.remove(key).expect("matched pending ticket");
        active.expiry.abort();
        for reply in active.waiters {
            reply.send(
                result
                    .as_ref()
                    .map(|value| ReadReply::Finished(value.clone()))
                    .ok_or(()),
            );
        }
    }
}

// Most GETs have no follower. Close an uncontended ticket before the reader
// sends any file bytes across the network. Both decisions run in the same mailbox.
#[remote_message]
impl Message<OfferFile> for FileActor {
    type Reply = bool;

    async fn handle(
        &mut self,
        OfferFile(key, ticket): OfferFile,
        _: &mut Context<Self, bool>,
    ) -> bool {
        if self
            .pending
            .get(&key)
            .is_some_and(|active| active.ticket == ticket && !active.waiters.is_empty())
        {
            return true;
        }
        self.finish(&key, ticket, None);
        false
    }
}

#[remote_message]
impl Message<Complete> for FileActor {
    type Reply = ();

    async fn handle(&mut self, message: Complete, _: &mut Context<Self, ()>) {
        self.finish(&message.key, message.ticket, Some(message.result));
    }
}

impl Message<Expire> for FileActor {
    type Reply = ();

    async fn handle(&mut self, Expire(key, ticket): Expire, _: &mut Context<Self, ()>) {
        self.finish(&key, ticket, None);
    }
}

async fn fetch_before(deadline: Instant, fetch: impl Future<Output = Contents>) -> Contents {
    let expired = || {
        let mut failure = Failure::from(FailureCode::TargetReadUnavailable);
        failure.retry_at = super::publisher_retry_at();
        failure
    };
    if Instant::now() >= deadline {
        return Err(expired());
    }
    tokio::select! {
        biased;
        _ = tokio::time::sleep_until(deadline) => Err(expired()),
        result = fetch => result,
    }
}

pub(super) async fn read<F: Future<Output = Contents>>(
    owner: FileOwner,
    key: FileKey,
    fetch: F,
) -> Contents {
    // The owner's lifetime starts when it handles Begin. Starting this clock
    // before sending Begin makes the caller's deadline conservative across hosts.
    let deadline = Instant::now() + TICKET_LIFETIME;
    let begin = Begin(key.clone());
    let reply = match &owner {
        FileOwner::Local(actor) => actor
            .ask(begin)
            .await
            .map_err(|_| FailureCode::TargetReadUnavailable)?,
        FileOwner::Remote(actor) => actor
            .ask(&begin)
            .await
            .map_err(|_| FailureCode::TargetReadUnavailable)?,
    };
    match reply {
        ReadReply::Finished(result) => {
            if let Some(deadline) = result.as_ref().err().and_then(|e| e.retry_at) {
                super::note_publisher_rate_limit(deadline);
            }
            result
        }
        ReadReply::Fetch(ticket) => {
            let result = fetch_before(deadline, fetch).await;
            // A lost completion acknowledgement cannot invalidate our verified GET.
            // The waiters either received these bytes or expire with the old ticket.
            if let (Ok(_), FileOwner::Remote(actor)) = (&result, &owner) {
                if !matches!(actor.ask(&OfferFile(key.clone(), ticket)).await, Ok(true)) {
                    return result;
                }
            }
            let done = Complete {
                key,
                ticket,
                result: result.clone(),
            };
            match &owner {
                FileOwner::Local(actor) => {
                    let _ = actor.ask(done).await;
                }
                FileOwner::Remote(actor) => {
                    let _ = actor.ask(&done).await;
                }
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn expired_ticket_cannot_start_or_resume_a_github_read() {
        let already_late = async { panic!("expired permit started a GET") };
        assert!(fetch_before(Instant::now(), already_late).await.is_err());

        let (permit, admitted) = tokio::sync::oneshot::channel::<()>();
        let waiting = async {
            admitted.await.unwrap();
            panic!("expired permit resumed a GET");
        };
        let result = fetch_before(Instant::now() + Duration::from_millis(5), waiting).await;
        assert!(matches!(
            result,
            Err(Failure {
                code: FailureCode::TargetReadUnavailable,
                ..
            })
        ));
        assert!(permit.send(()).is_err());
    }
}
