//! One private Kameo swarm serves the application's remote actor mailboxes.
use futures_util::StreamExt;
use kameo::{prelude::*, remote::RemoteActor};
use libp2p::{
    core::upgrade, identity, noise, pnet, swarm::SwarmEvent, tcp, yamux, Multiaddr, PeerId, Swarm,
    Transport,
};
use mongodb::{
    bson::{doc, Binary, Document},
    options::ReturnDocument,
    Collection,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, OnceCell};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
type Address = (PeerId, Multiaddr, oneshot::Sender<bool>);

#[derive(Clone)]
pub(crate) struct ActorNetwork {
    directory: Collection<Document>,
    peer: Arc<OnceCell<Peer>>,
}

impl ActorNetwork {
    pub(crate) fn new(directory: Collection<Document>) -> Self {
        Self {
            directory,
            peer: Default::default(),
        }
    }

    pub(crate) async fn peer(&self) -> Result<&Peer, ()> {
        self.peer
            .get_or_try_init(|| Peer::start(&self.directory))
            .await
    }

    pub(crate) async fn shutdown(&self) {
        if let Some(peer) = self.peer.get() {
            let task = peer.network.lock().unwrap().take();
            if let Some(task) = task {
                task.abort();
                let _ = task.await;
            }
        }
    }
}

pub(crate) struct Peer {
    address: Option<Multiaddr>,
    addresses: Option<mpsc::Sender<Address>>,
    network: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        if let Some(network) = self.network.get_mut().unwrap().take() {
            network.abort();
        }
    }
}

async fn network_key(collection: &Collection<Document>) -> Result<pnet::PreSharedKey, ()> {
    let mut bytes = [0u8; 32];
    SystemRandom::new().fill(&mut bytes).map_err(|_| ())?;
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
        .await
        .map_err(|_| ())?
        .ok_or(())?;
    let bytes = key
        .get_binary_generic("key")
        .map_err(|_| ())?
        .as_slice()
        .try_into()
        .map_err(|_| ())?;
    Ok(pnet::PreSharedKey::new(bytes))
}

fn listen_ip() -> Result<IpAddr, ()> {
    let Ok(host) = std::env::var("KUBERNETES_SERVICE_HOST") else {
        return Ok(Ipv4Addr::LOCALHOST.into());
    };
    let host: IpAddr = host.parse().map_err(|_| ())?;
    // UDP connect selects the pod interface for the cluster route without sending a packet.
    let socket = UdpSocket::bind(if host.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    })
    .map_err(|_| ())?;
    socket.connect(SocketAddr::new(host, 443)).map_err(|_| ())?;
    Ok(socket.local_addr().map_err(|_| ())?.ip())
}

impl Peer {
    async fn start(directory: &Collection<Document>) -> Result<Self, ()> {
        #[cfg(test)]
        if std::env::var_os("L4H_DISPATCH_TEST_PEER").is_none() {
            return Ok(Self {
                address: None,
                addresses: None,
                network: Default::default(),
            });
        }
        let membership = pnet::PnetConfig::new(network_key(directory).await?);
        let identity = identity::Keypair::generate_ed25519();
        let peer = identity.public().to_peer_id();
        let transport = tcp::tokio::Transport::new(tcp::Config::default().nodelay(true))
            .and_then(move |socket, _| membership.handshake(socket))
            .upgrade(upgrade::Version::V1)
            .authenticate(noise::Config::new(&identity).map_err(|_| ())?)
            .multiplex(yamux::Config::default())
            .boxed();
        let mut swarm = Swarm::new(
            transport,
            kameo::remote::Behaviour::new(
                peer,
                kameo::remote::messaging::Config::default()
                    .with_request_timeout(Duration::from_secs(30))
                    .with_request_size_maximum(6 * 1024 * 1024),
            ),
            peer,
            libp2p::swarm::Config::with_tokio_executor(),
        );
        let address = Multiaddr::from(listen_ip()?).with(libp2p::multiaddr::Protocol::Tcp(0));
        let listener = swarm.listen_on(address).map_err(|_| ())?;
        let address = tokio::time::timeout(CONNECT_TIMEOUT, async {
            loop {
                match swarm.next().await {
                    Some(SwarmEvent::NewListenAddr {
                        listener_id,
                        address,
                    }) if listener_id == listener => return Ok(address),
                    Some(SwarmEvent::ListenerClosed { .. }) | None => return Err(()),
                    _ => {}
                }
            }
        })
        .await
        .map_err(|_| ())??;
        swarm.behaviour().try_init_global().map_err(|_| ())?;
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
        Ok(Self {
            address: Some(address),
            addresses: Some(addresses),
            network: std::sync::Mutex::new(Some(network)),
        })
    }

    pub(crate) async fn endpoint<A: Actor + RemoteActor>(
        &self,
        actor: &ActorRef<A>,
    ) -> Result<Document, ()> {
        let Some(address) = &self.address else {
            return Ok(Document::new());
        };
        let reference = actor.into_remote_ref().await;
        Ok(
            doc! {"actor":Binary { subtype: mongodb::bson::spec::BinarySubtype::Generic,
            bytes:rmp_serde::to_vec(&reference).map_err(|_| ())? }, "address":address.to_string()},
        )
    }

    pub(crate) async fn connect(&self, peer: PeerId, address: Multiaddr) -> Result<(), ()> {
        let (tx, rx) = oneshot::channel();
        let dial = async {
            self.addresses
                .as_ref()
                .ok_or(())?
                .send((peer, address, tx))
                .await
                .map_err(|_| ())?;
            if rx.await == Ok(true) {
                Ok(())
            } else {
                Err(())
            }
        };
        tokio::time::timeout(CONNECT_TIMEOUT, dial)
            .await
            .map_err(|_| ())?
    }
}
