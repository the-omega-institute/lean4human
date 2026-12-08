//! One paper assignment mailbox shared by the API replicas. MongoDB publishes
//! the current Kameo reference and fences its ticket writes with server time.
use crate::{logging::timed_result, papers, ApiError, App, Application, Result, StatusCode};
use futures_util::StreamExt;
use kameo::prelude::*;
use libp2p::{
    core::upgrade, identity, noise, pnet, swarm::SwarmEvent, tcp, yamux, Multiaddr, PeerId, Swarm,
    Transport,
};
use mongodb::{
    bson::{doc, Binary, DateTime, Document},
    options::ReturnDocument,
    Collection,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, OnceCell};

const DOWN: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "paper_dispatch_unavailable",
);
const NO_HOST: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "paper_dispatch_host_unavailable",
);
const LEASE_MS: i64 = 15_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const OWNER: &str = "assignment-owner";

#[derive(Default)]
pub(crate) struct Dispatch {
    node: Arc<OnceCell<Node>>,
}

#[derive(Actor, RemoteActor)]
struct AssignmentActor {
    app: Weak<Application>,
    incarnation: String,
}

#[derive(Serialize, Deserialize)]
struct Assign(String);

#[derive(Debug, Serialize, Deserialize)]
enum Failure {
    Restricted,
    Unavailable,
}

impl From<Failure> for ApiError {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Restricted => {
                ApiError(StatusCode::FORBIDDEN, "paper_participation_restricted")
            }
            Failure::Unavailable => DOWN,
        }
    }
}

#[remote_message]
impl Message<Assign> for AssignmentActor {
    type Reply = std::result::Result<Value, Failure>;
    async fn handle(
        &mut self,
        Assign(account): Assign,
        _: &mut Context<Self, Self::Reply>,
    ) -> Self::Reply {
        let app = self.app.upgrade().ok_or(Failure::Unavailable)?;
        let lease = directory(&app)
            .find_one_and_update(
                doc! {"_id":OWNER,"incarnation":&self.incarnation},
                vec![renew()],
            )
            .return_document(ReturnDocument::After)
            .await
            .map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::Unavailable)?;
        summer::tracing::debug!(event="paper_dispatch_processing", holder=%self.incarnation);
        let until = *lease
            .get_datetime("until")
            .map_err(|_| Failure::Unavailable)?;
        #[cfg(test)]
        tests::HANDLED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let reply = papers::claim_for(&app, &account, until)
            .await
            .map_err(|error| {
                summer::tracing::warn!(event = "paper_dispatch_claim_failed", code = error.1);
                if error.0 == StatusCode::FORBIDDEN {
                    Failure::Restricted
                } else {
                    Failure::Unavailable
                }
            })?;
        summer::tracing::info!(event="paper_dispatch_handled", holder=%self.incarnation,
            assigned=reply.get("assignmentId").is_some());
        Ok(reply)
    }
}

impl Dispatch {
    pub(crate) async fn shutdown(&self, app: &App) -> Result<()> {
        let Some(node) = self.node.get() else {
            return Ok(());
        };
        let stopped = node.actor.stop_gracefully().await;
        node.actor.wait_for_shutdown().await;
        let task = node.network.lock().unwrap().take();
        if let Some(network) = task {
            network.abort();
            let _ = network.await;
        }
        stopped.map_err(|_| DOWN)?;
        directory(app)
            .delete_one(doc! {"_id":OWNER,"incarnation":&node.incarnation})
            .await?;
        Ok(())
    }
}

fn directory(app: &App) -> Collection<Document> {
    app.store.durable_collection("paperDispatch")
}

async fn find_owner(collection: &Collection<Document>) -> mongodb::error::Result<Option<Document>> {
    timed_result(
        "dispatch.owner_lookup",
        collection.find_one(doc! {"_id": OWNER}),
    )
    .await
}

fn renew() -> Document {
    doc! {"$set":{"until":{"$add":["$$NOW",LEASE_MS]}}}
}

type Address = (PeerId, Multiaddr, oneshot::Sender<bool>);

struct Node {
    incarnation: String,
    actor: ActorRef<AssignmentActor>,
    endpoint: Document,
    addresses: Option<mpsc::Sender<Address>>,
    network: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Drop for Node {
    fn drop(&mut self) {
        if let Some(network) = self.network.get_mut().unwrap().take() {
            network.abort();
        }
    }
}

async fn network_key(collection: &Collection<Document>) -> Result<pnet::PreSharedKey> {
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| DOWN)?;
    let binary = Binary {
        subtype: mongodb::bson::spec::BinarySubtype::Generic,
        bytes: bytes.to_vec(),
    };
    let key = collection
        .find_one_and_update(
            doc! {"_id":"swarm-key"},
            doc! {"$setOnInsert":{"key":binary}},
        )
        .upsert(true)
        .return_document(ReturnDocument::After)
        .await?
        .ok_or(DOWN)?;
    let bytes = key
        .get_binary_generic("key")
        .map_err(|_| DOWN)?
        .as_slice()
        .try_into()
        .map_err(|_| DOWN)?;
    Ok(pnet::PreSharedKey::new(bytes))
}

fn listen_ip() -> Result<IpAddr> {
    let Ok(host) = std::env::var("KUBERNETES_SERVICE_HOST") else {
        return Ok(Ipv4Addr::LOCALHOST.into());
    };
    let host: IpAddr = host.parse().map_err(|_| DOWN)?;
    // UDP connect selects the pod interface for the cluster route without sending a packet.
    let socket = UdpSocket::bind(if host.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })
    .map_err(|_| DOWN)?;
    socket
        .connect(SocketAddr::new(host, 443))
        .map_err(|_| DOWN)?;
    Ok(socket.local_addr().map_err(|_| DOWN)?.ip())
}

impl Node {
    async fn start(app: &App) -> Result<Self> {
        let incarnation = uuid::Uuid::new_v4().to_string();
        let args = || AssignmentActor {
            app: Arc::downgrade(app),
            incarnation: incarnation.clone(),
        };
        // The HTTP test harness runs many independent app/database fixtures in the same
        // process. Kameo's wire swarm is process-global. Cluster tests start actual peers.
        #[cfg(test)]
        if std::env::var_os("L4H_DISPATCH_TEST_PEER").is_none() {
            return Ok(Self {
                actor: AssignmentActor::spawn(args()),
                incarnation,
                endpoint: Document::new(),
                addresses: None,
                network: Default::default(),
            });
        }
        let membership = pnet::PnetConfig::new(network_key(&directory(app)).await?);
        let identity = identity::Keypair::generate_ed25519();
        let peer = identity.public().to_peer_id();
        let transport = tcp::tokio::Transport::new(tcp::Config::default().nodelay(true))
            .and_then(move |socket, _| membership.handshake(socket))
            .upgrade(upgrade::Version::V1)
            .authenticate(noise::Config::new(&identity).map_err(|_| DOWN)?)
            .multiplex(yamux::Config::default())
            .boxed();
        let mut swarm = Swarm::new(
            transport,
            kameo::remote::Behaviour::new(peer, Default::default()),
            peer,
            libp2p::swarm::Config::with_tokio_executor(),
        );
        let address = Multiaddr::from(listen_ip()?).with(libp2p::multiaddr::Protocol::Tcp(0));
        let listener = swarm.listen_on(address).map_err(|_| DOWN)?;
        let address = tokio::time::timeout(CONNECT_TIMEOUT, async {
            loop {
                match swarm.next().await {
                    Some(SwarmEvent::NewListenAddr {
                        listener_id,
                        address,
                    }) if listener_id == listener => return Ok(address),
                    Some(SwarmEvent::ListenerClosed { .. }) | None => return Err(DOWN),
                    _ => {}
                }
            }
        })
        .await
        .map_err(|_| DOWN)??;
        swarm.behaviour().try_init_global().map_err(|_| DOWN)?;
        let (addresses, mut incoming) = mpsc::channel::<Address>(32);
        let network = tokio::spawn(async move {
            let mut dialing =
                std::collections::HashMap::<PeerId, Vec<oneshot::Sender<bool>>>::new();
            loop {
                tokio::select! {
                    address = incoming.recv() => match address {
                        Some((peer, address, ready)) => {
                            if swarm.is_connected(&peer) {
                                let _ = ready.send(true);
                            } else if let Some(waiters) = dialing.get_mut(&peer) {
                                waiters.push(ready);
                            } else if swarm.dial(address.with(libp2p::multiaddr::Protocol::P2p(peer))).is_ok() {
                                dialing.insert(peer, vec![ready]);
                            } else { let _ = ready.send(false); }
                        }
                        None => break,
                    },
                    event = swarm.next() => {
                        let (peer, connected) = match event {
                            Some(SwarmEvent::ConnectionEstablished { peer_id,.. }) => (peer_id,true),
                            Some(SwarmEvent::OutgoingConnectionError { peer_id:Some(peer_id),.. }) => (peer_id,false),
                            None => break,
                            _ => continue,
                        };
                        for ready in dialing.remove(&peer).unwrap_or_default() {
                            let _ = ready.send(connected);
                        }
                    },
                }
            }
        });
        summer::tracing::info!(event="paper_dispatch_peer_started", entry=%incarnation);
        let actor = AssignmentActor::spawn(args());
        let remote = actor.into_remote_ref().await;
        let endpoint = doc! {"actor":Binary { subtype: mongodb::bson::spec::BinarySubtype::Generic, bytes: rmp_serde::to_vec(&remote).map_err(|_| DOWN)? },
        "address":address.to_string()};
        Ok(Self {
            incarnation,
            actor,
            endpoint,
            addresses: Some(addresses),
            network: std::sync::Mutex::new(Some(network)),
        })
    }

    async fn send(&self, owner: &Document, account: &str) -> Result<Value> {
        let msg = Assign(account.to_owned());
        if owner.get_str("incarnation").ok() == Some(self.incarnation.as_str()) {
            return timed_result("dispatch.local", self.actor.ask(msg))
                .await
                .map_err(|error| match error {
                    kameo::error::SendError::HandlerError(reason) => reason.into(),
                    _ => NO_HOST,
                });
        }
        timed_result("dispatch.remote", self.send_remote(owner, msg)).await
    }

    async fn send_remote(&self, owner: &Document, msg: Assign) -> Result<Value> {
        let target: RemoteActorRef<AssignmentActor> =
            rmp_serde::from_slice(owner.get_binary_generic("actor").map_err(|_| DOWN)?)
                .map_err(|_| DOWN)?;
        let peer = *target.id().peer_id().ok_or(DOWN)?;
        let address = owner
            .get_str("address")
            .map_err(|_| DOWN)?
            .parse::<Multiaddr>()
            .map_err(|_| DOWN)?;
        let (tx, rx) = oneshot::channel();
        let dial = async {
            self.addresses
                .as_ref()
                .ok_or(NO_HOST)?
                .send((peer, address, tx))
                .await
                .map_err(|_| NO_HOST)?;
            if rx.await == Ok(true) {
                Ok(())
            } else {
                Err(NO_HOST)
            }
        };
        tokio::time::timeout(CONNECT_TIMEOUT, dial)
            .await
            .map_err(|_| NO_HOST)??;
        summer::tracing::info!(event="paper_dispatch_forwarded", entry=%self.incarnation,
            holder=owner.get_str("incarnation").map_err(|_| DOWN)?);
        target.ask(&msg).await.map_err(|error| match error {
            kameo::error::RemoteSendError::HandlerError(reason) => reason.into(),
            // A connected request can outlive its caller; a lost response is not
            // evidence that the node died. The next claim reads its saved ticket.
            _ => DOWN,
        })
    }

    fn placement(&self) -> Vec<Document> {
        let mut endpoint = self.endpoint.clone();
        endpoint.insert("incarnation", &self.incarnation);
        vec![doc! {"$set":endpoint}, renew()]
    }
}

pub(crate) async fn claim(app: &App, account: &str) -> Result<Value> {
    // Complete the existing index initialization before publishing or calling a host.
    // Index building on a fresh deployment must not consume message or lease time.
    papers::collection(app).await?;
    let cell = &app.paper_dispatch.node;
    if cell.get().is_none() {
        // A disconnected client cannot cancel startup between global swarm registration
        // and publishing the node to the remaining HTTP handlers.
        let cell = cell.clone();
        let app = app.clone();
        tokio::spawn(async move { cell.get_or_try_init(|| Node::start(&app)).await.map(|_| ()) })
            .await
            .map_err(|_| DOWN)??;
    }
    let node = cell.get().ok_or(DOWN)?;
    let collection = directory(app);
    let owner = find_owner(&collection).await?;
    let previous = match owner {
        Some(ref owner) => match node.send(owner, account).await {
            Ok(result) => return Ok(result),
            Err(error) if error.1 == NO_HOST.1 => {
                Some(owner.get_str("incarnation").map_err(|_| DOWN)?)
            }
            Err(error) => return Err(error),
        },
        None => None,
    };
    // A transport failure cannot revoke a live lease. Losing a concurrent takeover
    // reads its winning reference. Never replace a newer generation on a stale observation.
    let update = if let Some(prior) = previous {
        collection
            .find_one_and_update(
                doc! {"_id":OWNER,"incarnation":prior,"$expr":{"$lte":["$until","$$NOW"]}},
                node.placement(),
            )
            .return_document(ReturnDocument::After)
            .await?
    } else {
        let mut first = node.endpoint.clone();
        first.insert("_id", OWNER);
        first.insert("incarnation", &node.incarnation);
        first.insert("until", DateTime::from_millis(0));
        match collection.insert_one(&first).await {
            Ok(_) => Some(first),
            Err(e) if crate::store::duplicate_key(&e) => None,
            Err(e) => return Err(e.into()),
        }
    };
    let owner = match update {
        Some(owner) => {
            summer::tracing::info!(event="paper_dispatch_owner_selected",holder=%node.incarnation, takeover=previous.is_some());
            owner
        }
        None => {
            let winner = find_owner(&collection).await?.ok_or(DOWN)?;
            if previous.is_some() && winner.get_str("incarnation").ok() == previous {
                return Err(DOWN);
            }
            winner
        }
    };
    node.send(&owner, account).await
}

#[cfg(test)]
#[path = "../tests/paper_dispatch.rs"]
mod tests;
