//! The installation mailbox coalesces pinned GETs and briefly retains successful
//! small files. The caller holding a ticket uses its own installation token.
use super::github::{Failure, FailureCode};
use crate::{
    file_routing::FileOwner,
    repository_policy::{body_fits, reusable_pinned_file},
};
use kameo::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    time::Duration,
};
use tokio::{
    task::{AbortHandle, JoinSet},
    time::Instant,
};
use uuid::Uuid;

const MAX_FILES: usize = 128;
const MAX_WAITERS: usize = 16;
// Covers the provider's eight-second GET and allows its caller to report the result.
const TICKET_LIFETIME: Duration = Duration::from_secs(20);
const COMPLETED_LIFETIME: Duration = Duration::from_secs(300);
const MAX_COMPLETED_FILES: usize = 2_048;
const MAX_COMPLETED_BYTES: usize = 16 * 1024 * 1024;
const MAX_COMPLETED_FILE: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) enum ReadScope {
    Generate,
    Evidence(u64),
    Target(u64),
}

impl ReadScope {
    // verus-boundary db8b3f919d5f4ac42526e9f8baf0271447561b3ae30bcfa2ca7e052a16614177 Converts scoped installation token variants to the repository identity consumed by file_read_scope.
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

struct CompletedFile {
    key: FileKey,
    bytes: Vec<u8>,
    expires: Instant,
}

#[derive(Default)]
struct CompletedFiles {
    entries: VecDeque<CompletedFile>,
    bytes: usize,
}

impl CompletedFiles {
    // verus-boundary b1f6641d5424f92d31de195933bb2d2e60167e2bc4505f5248d336e87a6e97ae Removes a VecDeque entry and balances the actor's byte accounting.
    fn evict_oldest(&mut self) {
        if let Some(file) = self.entries.pop_front() {
            self.bytes -= file.bytes.len();
        }
    }

    // verus-boundary 3835c2f8522d7c97301c61e69a02655e9d36e78f6e51d50705c209f62b2bc710 Removes expired entries in insertion order using the actor's monotonic clock.
    fn expire(&mut self, now: Instant) {
        while self.entries.front().is_some_and(|file| file.expires <= now) {
            self.evict_oldest();
        }
    }

    // verus-boundary c8fbaa13da608dc941bb252dfad1f57b9a3357a5d8730cdb40f829fa13258f24 Applies reusable_pinned_file to the existing key and monotonic clock, then clones the Vec bytes.
    fn read(&mut self, key: &FileKey, now: Instant) -> Option<Vec<u8>> {
        self.expire(now);
        self.entries
            .iter()
            .find(|file| reusable_pinned_file(&file.key == key, now < file.expires))
            .map(|file| file.bytes.clone())
    }

    // verus-boundary d839718a7bf507ab66520c1bd6504ebbb15b26ad6189b2e85555586d6b366ca9 Applies body_fits to single-file, total-size and entry limits while updating the actor-owned VecDeque.
    fn store(&mut self, key: &FileKey, bytes: &[u8], now: Instant) {
        if !body_fits(0, bytes.len(), MAX_COMPLETED_FILE) {
            return;
        }
        self.expire(now);
        while !body_fits(self.entries.len(), 1, MAX_COMPLETED_FILES)
            || !body_fits(self.bytes, bytes.len(), MAX_COMPLETED_BYTES)
        {
            self.evict_oldest();
        }
        self.entries.push_back(CompletedFile {
            key: key.clone(),
            bytes: bytes.to_vec(),
            expires: now + COMPLETED_LIFETIME,
        });
        self.bytes += bytes.len();
    }
}

#[derive(RemoteActor, Default)]
pub(crate) struct FileActor {
    pending: HashMap<FileKey, Pending>,
    timers: JoinSet<()>,
    completed: CompletedFiles,
}

impl Actor for FileActor {
    type Args = ();
    type Error = std::convert::Infallible;

    // verus-boundary 14fb13f7a50bac4db34aec15005c51ed8a4f001188b2c9c395c04080b2f92ac3 Constructs the empty Kameo pending-read table and Tokio timer set.
    async fn on_start(_: (), _: ActorRef<Self>) -> Result<Self, Self::Error> {
        Ok(Self::default())
    }

    // verus-boundary b9b9094c63b461bebb2963626bdbec30087c75d3d5b5bc866f459b3dc16d7da1 Cancels Tokio timers and sends failure replies to outstanding Kameo callers.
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

    // verus-boundary a25ef9d3480671b5dd3a25be153d673bf9cdad19830835bd2bd718cad233c135 Replies with a validated cached file or creates a bounded actor ticket and Tokio timer.
    async fn handle(
        &mut self,
        Begin(key): Begin,
        ctx: &mut Context<Self, Self::Reply>,
    ) -> Self::Reply {
        let (delegated, reply) = ctx.reply_sender();
        let Some(reply) = reply else { return delegated };
        while self.timers.try_join_next().is_some() {}
        if let Some(bytes) = self.completed.read(&key, Instant::now()) {
            reply.send(Ok(ReadReply::Finished(Ok(bytes))));
        } else if let Some(active) = self.pending.get_mut(&key) {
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
    // verus-boundary 8036a234286d9dcd6a8daa7a19013e6f2b6e08af58a6d1fd67daff369699156c Removes the matching UUID ticket, cancels its timer, stores successful bytes and replies to waiting callers.
    fn finish(&mut self, key: &FileKey, ticket: Uuid, result: Option<Contents>) {
        let Some(active) = self.pending.get(key) else {
            return;
        };
        if active.ticket != ticket {
            return;
        }
        let active = self.pending.remove(key).expect("matched pending ticket");
        active.expiry.abort();
        if let Some(Ok(bytes)) = &result {
            self.completed.store(key, bytes, Instant::now());
        }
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

// Close an uncontended large-file ticket before the reader sends its bytes
// across the network. Small successes are sent for retention.
#[remote_message]
impl Message<OfferFile> for FileActor {
    type Reply = bool;

    // verus-boundary 4067cff539cd62cd369a29ee15666fa5e7b0f550a7be3a636ff68f91a6f25df6 Uses share_file_read to decide whether the owner needs the fetched bytes for waiting callers.
    async fn handle(
        &mut self,
        OfferFile(key, ticket): OfferFile,
        _: &mut Context<Self, bool>,
    ) -> bool {
        if self.pending.get(&key).is_some_and(|active| {
            crate::repository_policy::share_file_read(active.ticket == ticket, active.waiters.len())
        }) {
            return true;
        }
        self.finish(&key, ticket, None);
        false
    }
}

#[remote_message]
impl Message<Complete> for FileActor {
    type Reply = ();

    // verus-boundary 0ef241726781698b709a9fa006482db9ee4e90ffcc5f18c7ee72949683a8e222 Forwards a Kameo completion and its ticket to the pending-read owner.
    async fn handle(&mut self, message: Complete, _: &mut Context<Self, ()>) {
        self.finish(&message.key, message.ticket, Some(message.result));
    }
}

impl Message<Expire> for FileActor {
    type Reply = ();

    // verus-boundary f7446e1f625490fa978adbeda9b2d380f1e293ea3bbae354d2c798f3501bd2c8 Delivers a Tokio expiry message to the matching actor ticket.
    async fn handle(&mut self, Expire(key, ticket): Expire, _: &mut Context<Self, ()>) {
        self.finish(&key, ticket, None);
    }
}

// verus-boundary 40d37ee5271d825e1492e418ed559f2ce6359038d69773d0f660c30296d6207a Races an HTTP fetch against a Tokio deadline and retains the observed provider retry time.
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

// verus-boundary 9c62fd6f76529951eb2b03b09a8166f163e50d4b1a38a312c5857575cd841928 Exchanges Begin, OfferFile and Complete messages with a local or remote Kameo actor around the pinned fetch.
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
            if let (Ok(bytes), FileOwner::Remote(actor)) = (&result, &owner) {
                if bytes.len() > MAX_COMPLETED_FILE
                    && !matches!(actor.ask(&OfferFile(key.clone(), ticket)).await, Ok(true))
                {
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

    fn file_key(path: String) -> FileKey {
        FileKey {
            app: "app".into(),
            installation: "install".into(),
            scope: ReadScope::Target(7),
            repository: 7,
            revision: "a".repeat(40),
            path,
        }
    }

    #[test]
    fn completed_files_expire_without_extending_lifetime_on_hit() {
        let mut cache = CompletedFiles::default();
        let key = file_key("Target.lean".into());
        let start = Instant::now();
        cache.store(&key, b"target", start);
        let before = start + COMPLETED_LIFETIME - Duration::from_secs(1);
        assert_eq!(cache.read(&key, before).as_deref(), Some(&b"target"[..]));
        assert_eq!(cache.read(&key, start + COMPLETED_LIFETIME), None);
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn completed_files_enforce_entry_and_total_bounds() {
        let start = Instant::now();
        let mut cache = CompletedFiles::default();
        let oldest = file_key("oldest".into());
        cache.store(&oldest, &vec![0; MAX_COMPLETED_FILE + 1], start);
        assert!(cache.entries.is_empty());
        cache.store(&oldest, &[], start);
        for index in 0..MAX_COMPLETED_FILES {
            cache.store(&file_key(index.to_string()), &[], start);
        }
        assert_eq!(cache.entries.len(), MAX_COMPLETED_FILES);
        assert_eq!(cache.read(&oldest, start), None);

        let mut cache = CompletedFiles::default();
        let bytes = vec![1; MAX_COMPLETED_FILE];
        cache.store(&oldest, &bytes, start);
        for index in 0..(MAX_COMPLETED_BYTES / bytes.len()) {
            cache.store(&file_key(index.to_string()), &bytes, start);
        }
        assert_eq!(cache.bytes, MAX_COMPLETED_BYTES);
        assert_eq!(cache.read(&oldest, start), None);
        assert_eq!(cache.read(&file_key("0".into()), start), Some(bytes));
    }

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
