//! Cross-replica Kameo mailbox for authenticated research offers.
use super::ledger::{self, Candidate, Delivery, Route};
use crate::runtime_policy::{research_offer_action, OfferAction};
use crate::{ApiError, App, Application, Result, StatusCode};
use kameo::prelude::*;
use mongodb::{
    bson::{doc, DateTime, Document},
    options::ReturnDocument,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::sync::OnceCell;

const DOWN: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "research_dispatch_unavailable",
);
pub(super) const OWNER: &str = "offer-owner-v2";
const LEASE_MS: i64 = 8_000;

#[derive(Clone, Default)]
pub(crate) struct Coordinator(Arc<OnceCell<Node>>);

struct Node {
    id: String,
    endpoint: Document,
    actor: ActorRef<Scheduler>,
    claim: tokio::sync::Mutex<()>,
}

#[derive(RemoteActor)]
struct Scheduler {
    app: Weak<Application>,
    id: String,
    offers: Offers,
}

#[derive(Default)]
struct Offers {
    tasks: tokio::task::JoinSet<()>,
    accounts: std::collections::HashMap<tokio::task::Id, String>,
}

impl Offers {
    // verus-boundary ae84a28978728be8516546bee0d4206ecaba30423a5fa8093ea7e3c7627e6582 Apply research_offer_action to the Tokio task set and release finished account slots by task ID.
    async fn run(
        &mut self,
        account: String,
        candidates: usize,
        job: impl std::future::Future<Output = ()> + Send + 'static,
    ) {
        #[cfg(not(all(test, feature = "dispatch-load")))]
        let serial = false;
        #[cfg(all(test, feature = "dispatch-load"))]
        let serial = sample::SERIAL.load(std::sync::atomic::Ordering::Relaxed);
        loop {
            let same_account = self.accounts.values().any(|a| a == &account);
            match research_offer_action(candidates, self.tasks.len(), same_account, serial) {
                OfferAction::Inline => return job.await,
                OfferAction::Spawn => {
                    let id = self.tasks.spawn(job).id();
                    self.accounts.insert(id, account);
                    return;
                }
                OfferAction::Wait => {
                    // Joining by task ID also releases a slot on panic.
                    let id = match self.tasks.join_next_with_id().await {
                        Some(Ok((id, ()))) => id,
                        Some(Err(error)) => error.id(),
                        None => unreachable!("waiting requires an active offer"),
                    };
                    self.accounts.remove(&id);
                }
            }
        }
    }
}

// Compact event identifiers keep even the largest public snapshot in one RPC.
#[derive(Serialize, Deserialize)]
struct Request {
    route: Route,
    events: Vec<String>,
    #[serde(default)]
    confirmed: HashMap<String, i32>,
    #[cfg(all(test, feature = "dispatch-load"))]
    #[serde(skip)]
    enqueued: Option<std::time::Instant>,
}

impl Actor for Scheduler {
    type Args = Self;
    type Error = Infallible;

    // verus-boundary b3614d2da84f9baedb1255f274f468df9ff68f99eedadba105a599f3e5f531b5 Initialize the Kameo mailbox with its weak store handle and host identity.
    async fn on_start(args: Self, _: ActorRef<Self>) -> std::result::Result<Self, Infallible> {
        Ok(args)
    }

    // verus-boundary d563a32f1fb053f4f087f0e996c72ede471f4f08c489cad90f50ae04a66f1f22 Join all delegated MongoDB operations before the actor reports shutdown.
    async fn on_stop(
        &mut self,
        _: WeakActorRef<Self>,
        _: kameo::error::ActorStopReason,
    ) -> std::result::Result<(), Infallible> {
        while self.offers.tasks.join_next().await.is_some() {}
        Ok(())
    }
}

#[remote_message]
impl Message<Request> for Scheduler {
    type Reply = DelegatedReply<std::result::Result<Option<Delivery>, ()>>;

    // verus-boundary c1bd3c5c4bc0fcffd0b39ae22f24ecfe903962eb7a991f7112de402b8f9a3dcc Route the Kameo reply through the scheduled operation after the ledger responds.
    async fn handle(&mut self, msg: Request, ctx: &mut Context<Self, Self::Reply>) -> Self::Reply {
        let (deferred, reply) = ctx.reply_sender();
        let app = self.app.clone();
        let id = self.id.clone();
        self.offers
            .run(msg.route.account.clone(), msg.events.len(), async move {
                let result = execute(app, id, msg).await;
                if let Some(tx) = reply {
                    tx.send(result);
                }
            })
            .await;
        deferred
    }
}

// verus-boundary dfb4ae68e9d1ecfe33ef30acb1c24b9817d47efa7b08b52bfff56b3aac68e12a Renew the conditional MongoDB owner lease and decode Kameo event identifiers for the time-fenced ledger call.
async fn execute(
    app: Weak<Application>,
    id: String,
    msg: Request,
) -> std::result::Result<Option<Delivery>, ()> {
    #[cfg(all(test, feature = "dispatch-load"))]
    let _owner = sample::start("owner");
    #[cfg(all(test, feature = "dispatch-load"))]
    if let Some(start) = msg.enqueued {
        sample::observe("queue", start.elapsed());
    }
    let app = app.upgrade().ok_or(())?;
    #[cfg(all(test, feature = "dispatch-load"))]
    let lease = sample::start("lease");
    let row = app
        .store
        .durable_collection("researchDispatch")
        .find_one_and_update(
            doc! {"_id":OWNER,"instance":&id,"$expr":{"$gt":["$until","$$NOW"]}},
            // Check ownership on every offer, but avoid a second journaled
            // write for each arrival in a burst while the lease is fresh.
            vec![doc! {"$set":{"until":{"$cond":[
                {"$lte":["$until",{"$add":["$$NOW",LEASE_MS / 2]}]},
                {"$add":["$$NOW",LEASE_MS]},"$until"
            ]}}}],
        )
        .return_document(ReturnDocument::After)
        .await
        .map_err(|_| ())?
        .ok_or(())?;
    let until = *row.get_datetime("until").map_err(|_| ())?;
    #[cfg(all(test, feature = "dispatch-load"))]
    drop(lease);
    let mut choices = Vec::with_capacity(msg.events.len());
    for event_id in msg.events {
        let mut parts = event_id.split(':');
        let task = parts.next().ok_or(())?.to_owned();
        let id = parts.next().ok_or(())?.to_owned();
        choices.push(Candidate { task, id, event_id });
    }
    #[cfg(all(test, feature = "dispatch-load"))]
    let _ledger = sample::start("ledger");
    ledger::offer_with_findings(&app, &msg.route, &choices, &msg.confirmed, until)
        .await
        .map_err(|_| ())
}
impl Coordinator {
    // verus-boundary 5e8ca7e680c83711e6bce332b168a01f567b8c1d7f6e6348786523faed718578 Stop and join this application’s private Kameo mailbox.
    pub(crate) async fn shutdown(&self) -> Result<()> {
        if let Some(node) = self.0.get() {
            let result = node.actor.stop_gracefully().await;
            // Mailbox closure alone can precede the join in on_stop.
            if !matches!(
                node.actor.wait_for_shutdown_result().await,
                Ok(kameo::error::ActorStopReason::Normal)
            ) {
                return Err(DOWN);
            }
            result.map_err(|_| DOWN)?;
        }
        Ok(())
    }
}

impl Node {
    // verus-boundary 35420fcd40da85cc249a65d1d59d1463e67495c6fd9517db55c038a62bcc568a Prepare the ledger index and publish the private actor reference through the existing Kameo peer.
    async fn start(app: &App) -> Result<Self> {
        ledger::prepare(app).await?;
        let peer = app.actor_network.peer().await.map_err(|_| DOWN)?;
        let id = uuid::Uuid::new_v4().to_string();
        let actor = Scheduler::spawn(Scheduler {
            app: Arc::downgrade(app),
            id: id.clone(),
            offers: Offers::default(),
        });
        let mut endpoint = peer.endpoint(&actor).await.map_err(|_| DOWN)?;
        endpoint.insert("instance", &id);
        endpoint.insert("_id", OWNER);
        endpoint.insert("until", doc! {"$add":["$$NOW", LEASE_MS]});
        Ok(Self {
            id,
            actor,
            endpoint,
            claim: tokio::sync::Mutex::new(()),
        })
    }

    // verus-boundary 299ee89bc69b68b292ae2e531b2354ec8307dc5392e4cb84a799593949c30f4e Select the current MongoDB endpoint or atomically replace an expired lease using server time.
    async fn owner(&self, app: &App) -> Result<Document> {
        let directory = app.store.durable_collection("researchDispatch");
        let current = || directory.find_one(doc! {"_id":OWNER,"$expr":{"$gt":["$until","$$NOW"]}});
        if let Some(row) = current().await? {
            return Ok(row);
        }
        // A cold burst can observe the same missing lease. Only the first
        // waiter needs to attempt the upsert if another request has won.
        let _claim = self.claim.lock().await;
        if let Some(row) = current().await? {
            return Ok(row);
        }
        // A competing insertion may win. Compare the current deadline inside
        // the atomic update, even if an earlier read observed an expired host.
        let claim = doc! {"$replaceWith":{"$cond":[
            {"$lte":[{"$ifNull":["$until",DateTime::from_millis(0)]},"$$NOW"]},
            &self.endpoint,"$$ROOT"
        ]}};
        match directory
            .find_one_and_update(doc! {"_id":OWNER}, vec![claim])
            .upsert(true)
            .return_document(ReturnDocument::After)
            .await
        {
            Ok(row) => row.ok_or(DOWN),
            Err(e) if crate::store::duplicate_key(&e) => {
                directory.find_one(doc! {"_id":OWNER}).await?.ok_or(DOWN)
            }
            Err(e) => Err(e.into()),
        }
    }

    // verus-boundary 7b1ed97ec3cccc1de03d93b8d4641692b3cf6c40f738df768c85085056ae8549 Send directly or decode and dial the MongoDB-selected Kameo reference and relay the reply.
    async fn send(&self, app: &App, owner: &Document, msg: &Request) -> Result<Option<Delivery>> {
        if owner.get_str("instance").map_err(|_| DOWN)? == self.id {
            return self
                .actor
                .ask(Request {
                    route: msg.route.clone(),
                    events: msg.events.clone(),
                    confirmed: msg.confirmed.clone(),
                    #[cfg(all(test, feature = "dispatch-load"))]
                    enqueued: Some(std::time::Instant::now()),
                })
                .await
                .map_err(|_| DOWN);
        }
        let peer = app.actor_network.peer().await.map_err(|_| DOWN)?;
        let target: RemoteActorRef<Scheduler> =
            rmp_serde::from_slice(owner.get_binary_generic("actor").map_err(|_| DOWN)?)
                .map_err(|_| DOWN)?;
        let address = owner
            .get_str("address")
            .map_err(|_| DOWN)?
            .parse::<libp2p::Multiaddr>()
            .map_err(|_| DOWN)?;
        peer.connect(*target.id().peer_id().ok_or(DOWN)?, address)
            .await
            .map_err(|_| UNREACHABLE)?;
        target.ask(msg).await.map_err(|_| DOWN)
    }
}

const UNREACHABLE: ApiError =
    ApiError(StatusCode::SERVICE_UNAVAILABLE, "research_host_unreachable");

// verus-boundary 4e073eb8b9e20a4acb83479a03887604a5cf6991adc7b451386cbeb606dd8fa4 Initialize a single mailbox, relay offers, and read the durable ledger after an uncertain transport reply.
pub(super) async fn offer(
    app: &App,
    route: &Route,
    choices: Vec<Candidate>,
    confirmed: HashMap<String, i32>,
) -> Result<Option<Delivery>> {
    let cell = &app.research_coordinator.0;
    if cell.get().is_none() {
        let cell = cell.clone();
        let app = app.clone();
        tokio::spawn(async move { cell.get_or_try_init(|| Node::start(&app)).await.map(|_| ()) })
            .await
            .map_err(|_| DOWN)??;
    }
    let node = cell.get().ok_or(DOWN)?;
    let msg = Request {
        route: route.clone(),
        events: choices.into_iter().map(|c| c.event_id).collect(),
        confirmed,
        #[cfg(all(test, feature = "dispatch-load"))]
        enqueued: None,
    };
    #[cfg(all(test, feature = "dispatch-load"))]
    let lookup = sample::start("lookup");
    let owner = node.owner(app).await?;
    #[cfg(all(test, feature = "dispatch-load"))]
    drop(lookup);
    let result = match node.send(app, &owner, &msg).await {
        // Dial failed before sending anything. Wait out that incarnation's
        // maximum lease exactly once, then use the winning endpoint.
        Err(e) if e.1 == UNREACHABLE.1 => {
            tokio::time::sleep(Duration::from_millis(LEASE_MS as u64)).await;
            node.send(app, &node.owner(app).await?, &msg).await
        }
        other => other,
    };
    match result {
        Ok(delivery) => Ok(delivery),
        Err(e) => ledger::current(app, route).await?.map(Some).ok_or(e),
    }
}

#[cfg(all(test, feature = "dispatch-load"))]
pub(crate) use sample::{begin_sample, end_sample};

// In-process load experiment only. No timestamps cross the RPC boundary.
#[cfg(test)]
#[cfg(feature = "dispatch-load")]
pub(crate) mod sample {
    use serde_json::{json, Value};
    use std::{
        collections::BTreeMap,
        sync::{
            atomic::{AtomicBool, Ordering},
            Mutex,
        },
        time::{Duration, Instant},
    };

    pub(super) static SERIAL: AtomicBool = AtomicBool::new(false);
    type Samples = BTreeMap<&'static str, Vec<u64>>;
    static TIMES: Mutex<Option<Samples>> = Mutex::new(None);

    pub(crate) fn begin_sample(parallelism: usize) {
        assert!(matches!(parallelism, 1 | 8));
        assert!(TIMES.lock().unwrap().replace(Samples::new()).is_none());
        SERIAL.store(parallelism == 1, Ordering::Relaxed);
    }

    pub(crate) fn end_sample() -> Value {
        SERIAL.store(false, Ordering::Relaxed);
        let mut summary = json!({});
        for (name, mut times) in TIMES.lock().unwrap().take().unwrap() {
            times.sort_unstable();
            let p = |pct: usize| times[(times.len() * pct).div_ceil(100) - 1];
            summary[name] = json!({"n":times.len(),"p50_us":p(50),"p95_us":p(95),
                "p99_us":p(99),"sum_us":times.iter().sum::<u64>()});
        }
        summary
    }

    pub(super) fn observe(name: &'static str, elapsed: Duration) {
        if let Some(times) = TIMES.lock().unwrap().as_mut() {
            times
                .entry(name)
                .or_default()
                .push(elapsed.as_micros() as u64);
        }
    }

    pub(crate) struct Timer(&'static str, Instant);

    pub(crate) fn start(name: &'static str) -> Timer {
        Timer(name, Instant::now())
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            observe(self.0, self.1.elapsed());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paper_dispatch::tests::Peer;
    use mongodb::bson::oid::ObjectId;
    use serde_json::{json, Value};
    use std::{collections::HashSet, io::BufRead, time::Instant};

    #[tokio::test]
    async fn independent_offers_overlap_but_conflicts_and_capacity_wait() {
        use futures_util::FutureExt;
        use tokio::sync::oneshot;

        let mut offers = Offers::default();
        let mut permits = Vec::new();
        for i in 0..8 {
            let (release, held) = oneshot::channel();
            let (started, ready) = oneshot::channel();
            offers
                .run(i.to_string(), 1, async move {
                    started.send(()).unwrap();
                    held.await.unwrap();
                })
                .now_or_never()
                .expect("independent offer was serialized");
            ready.await.unwrap();
            permits.push(release);
            assert!(offers.run("0".into(), 1, async {}).now_or_never().is_none());
            assert!(offers
                .run("other".into(), 2, async {})
                .now_or_never()
                .is_none());
        }
        assert!(offers.run("8".into(), 1, async {}).now_or_never().is_none());
        permits.pop().unwrap().send(()).unwrap();
        offers.run("8".into(), 1, async {}).await;
        for permit in permits {
            permit.send(()).unwrap();
        }
        let (release, held) = oneshot::channel();
        let (started, ready) = oneshot::channel();
        let mut exclusive = std::pin::pin!(offers.run("0".into(), 2, async {
            started.send(()).unwrap();
            held.await.unwrap();
        }));
        tokio::select! {
            _ = &mut exclusive => panic!("multi-candidate offer returned before its write"),
            _ = ready => {}
        }
        release.send(()).unwrap();
        exclusive.await;
    }

    fn proofs() -> Vec<Candidate> {
        (0..ledger::proof_limit())
            .map(|i| {
                let id = format!("L4H-20261207-120000-{i:04}-{}", "A".repeat(75));
                Candidate {
                    task: "proof".into(),
                    event_id: format!("proof:{id}"),
                    id,
                }
            })
            .collect()
    }

    fn serve(database: String) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let env = crate::Settings::from([
            ("MONGODB_DATABASE".into(), database),
            (
                "MONGODB_URI".into(),
                std::env::var("TEST_MONGODB_URI").unwrap(),
            ),
        ]);
        let app = runtime
            .block_on(Application::new(crate::auth::tests::defaults(), &env))
            .unwrap();
        let node = runtime
            .block_on(
                app.research_coordinator
                    .0
                    .get_or_try_init(|| Node::start(&app)),
            )
            .unwrap();
        println!("PEER {}", node.id);
        for line in std::io::stdin().lock().lines() {
            let line = line.unwrap();
            if line == "stop" {
                break;
            }
            let data = runtime.block_on(async {
                match line.as_str() {
                    "leader" => json!(
                        node.owner(&app).await.unwrap().get_str("instance").unwrap() == node.id
                    ),
                    "left" | "right" => {
                        let offset = if line == "left" { 0 } else { 50 };
                        let rows = futures_util::future::join_all((offset..offset + 50).map(|i| {
                            let app = &app;
                            async move {
                                let account = format!("user-{i}");
                                let route = ledger::test_route(&account);
                                ledger::register(app, &route, async || Ok(900_000))
                                    .await
                                    .unwrap();
                                let start = Instant::now();
                                let result = offer(app, &route, proofs(), HashMap::new())
                                    .await
                                    .unwrap()
                                    .unwrap();
                                let elapsed = start.elapsed().as_micros();
                                assert_eq!(
                                    ledger::current(app, &route).await.unwrap().as_ref(),
                                    Some(&result)
                                );
                                json!([result.delivery_id, result.candidate.id, elapsed])
                            }
                        }))
                        .await;
                        json!(rows)
                    }
                    "max" => {
                        let mut choices = proofs();
                        for i in 0..4096 {
                            let id = format!("{i:024x}");
                            choices.push(Candidate {
                                task: "review".into(),
                                event_id: format!("review:{id}:adjudicating"),
                                id: id.clone(),
                            });
                            choices.push(Candidate {
                                task: "revision".into(),
                                event_id: format!("revision:{id}"),
                                id,
                            });
                        }
                        // Exercise full-size remote input while recovering a real delivery.
                        json!(
                            offer(
                                &app,
                                &ledger::test_route("user-0"),
                                choices,
                                (0..4096).map(|i| (format!("{i:024x}"), 1)).collect()
                            )
                            .await
                            .unwrap()
                            .unwrap()
                            .delivery_id
                        )
                    }
                    account => json!(
                        offer(&app, &ledger::test_route(account), proofs(), HashMap::new())
                            .await
                            .unwrap()
                            .unwrap()
                            .delivery_id
                    ),
                }
            });
            println!("RESULT {data}");
        }
        runtime
            .block_on(app.research_coordinator.shutdown())
            .unwrap();
        runtime.block_on(app.actor_network.shutdown());
    }

    #[test]
    #[ignore = "requires TEST_MONGODB_URI"]
    fn two_replicas_share_a_mailbox_and_recover_after_owner_exit() {
        if let Ok(database) = std::env::var("L4H_DISPATCH_TEST_PEER") {
            return serve(database);
        }
        const CASE: &str =
            "live::coordinator::tests::two_replicas_share_a_mailbox_and_recover_after_owner_exit";
        let db = format!("research_coordinator_{}", ObjectId::new().to_hex());
        let mut a = Peer::start_with(&db, CASE, &[]);
        let mut b = Peer::start_with(&db, CASE, &[]);
        a.send("left");
        b.send("right");
        let left = a.result();
        let right = b.result();
        let rows: Vec<&Value> = left
            .as_array()
            .unwrap()
            .iter()
            .chain(right.as_array().unwrap())
            .collect();
        let unique = |index: usize| {
            rows.iter()
                .map(|r| r[index].as_str().unwrap())
                .collect::<HashSet<_>>()
                .len()
        };
        assert_eq!((unique(0), unique(1)), (100, 100));
        let mut times: Vec<_> = rows.iter().map(|r| r[2].as_u64().unwrap()).collect();
        times.sort_unstable();
        println!(
            "research actors: 100 accounts, 100 distinct proofs, p95={}us",
            times[94]
        );
        assert!(times[94] < 2_000_000);
        a.send("leader");
        b.send("leader");
        let owner = a.result().as_bool().unwrap();
        assert_ne!(b.result(), owner);
        let (primary, other) = if owner {
            (&mut a, &mut b)
        } else {
            (&mut b, &mut a)
        };
        primary.send("user-0");
        other.send("max");
        let id = primary.result();
        assert_eq!(id, rows[0][0]);
        assert_eq!(other.result(), id);
        let start = Instant::now();
        primary.crash();
        other.send("user-0");
        assert_eq!(other.result(), id);
        other.send("leader");
        assert_eq!(other.result(), true);
        println!(
            "research actors: owner takeover and original id in {:?}",
            start.elapsed()
        );
        assert!(start.elapsed() < Duration::from_secs(30));
        other.stop();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let client =
                    mongodb::Client::with_uri_str(std::env::var("TEST_MONGODB_URI").unwrap())
                        .await
                        .unwrap();
                client.database(&db).drop().await.unwrap();
            });
    }
}
