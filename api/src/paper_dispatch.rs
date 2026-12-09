//! One paper assignment mailbox shared by the API replicas. MongoDB publishes
//! the current Kameo reference and fences its ticket writes with server time.
use crate::actor_network::ActorNetwork;
use crate::{logging::timed_result, papers, ApiError, App, Application, Result, StatusCode};
use kameo::prelude::*;
use libp2p::Multiaddr;
use mongodb::{
    bson::{doc, DateTime, Document},
    options::ReturnDocument,
    Collection,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::sync::OnceCell;

const DOWN: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "paper_dispatch_unavailable",
);
const NO_HOST: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "paper_dispatch_host_unavailable",
);
const LEASE_MS: i64 = 15_000;
const OWNER: &str = "assignment-owner";

#[derive(Default)]
pub(crate) struct Dispatch {
    node: Arc<OnceCell<Node>>,
}

mod scheduler;
use scheduler::AssignmentActor;
pub(crate) use scheduler::PENDING_LIMIT;

#[derive(Serialize, Deserialize)]
struct Assign(String);

#[derive(Debug, Clone, Serialize, Deserialize)]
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

impl Dispatch {
    pub(crate) async fn shutdown(&self, app: &App) -> Result<()> {
        let Some(node) = self.node.get() else {
            return Ok(());
        };
        let stopped = node.actor.stop_gracefully().await;
        node.actor.wait_for_shutdown().await;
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

struct Node {
    incarnation: String,
    actor: ActorRef<AssignmentActor>,
    endpoint: Document,
    network: ActorNetwork,
}

impl Node {
    async fn start(app: &App) -> Result<Self> {
        let incarnation = uuid::Uuid::new_v4().to_string();
        let network = app.actor_network.clone();
        let peer = network.peer().await.map_err(|_| DOWN)?;
        let actor = AssignmentActor::spawn((Arc::downgrade(app), incarnation.clone()));
        let endpoint = peer.endpoint(&actor).await.map_err(|_| DOWN)?;
        Ok(Self {
            incarnation,
            actor,
            endpoint,
            network,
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
        self.network
            .peer()
            .await
            .map_err(|_| DOWN)?
            .connect(peer, address)
            .await
            .map_err(|_| NO_HOST)?;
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
pub(crate) mod tests;
