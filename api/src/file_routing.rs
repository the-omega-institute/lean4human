//! Route pinned-file reads to one Kameo mailbox per GitHub App installation.
//! MongoDB owns placement. Only the caller that received a ticket performs the GET.
use crate::{actor_network::ActorNetwork, provisioning::file_reads::FileActor};
use kameo::prelude::*;
use mongodb::{
    bson::{doc, Document},
    options::ReturnDocument,
    Collection,
};
use std::sync::Arc;
use tokio::sync::OnceCell;

#[derive(Clone)]
pub(crate) enum FileOwner {
    Local(ActorRef<FileActor>),
    Remote(RemoteActorRef<FileActor>),
}

pub(crate) struct FileRoutes {
    pub(crate) cache: Option<crate::stats_redis::SiteRedis>,
    installation: String,
    directory: Collection<Document>,
    network: ActorNetwork,
    incarnation: String,
    host: OnceCell<(ActorRef<FileActor>, Document)>,
}

// An owner receives a full lease before each request. The ticket and wire
// deadlines fit inside this period, including when a follower renews it.
const LEASE_MS: i64 = 120_000;

impl FileRoutes {
    // verus-boundary 1f671d559cd325efba8e7203224e2a5f55d25f0359e2d9b9a912897145bae8fb Bind MongoDB and actor handles to a new UUID for this installation.
    pub(crate) fn new(
        app_id: &str,
        installation: &str,
        directory: Collection<Document>,
        network: ActorNetwork,
        cache: Option<crate::stats_redis::SiteRedis>,
    ) -> Arc<Self> {
        Arc::new(Self {
            cache,
            installation: format!("{app_id}:{installation}"),
            directory,
            network,
            incarnation: uuid::Uuid::new_v4().to_string(),
            host: OnceCell::new(),
        })
    }

    // verus-boundary 847e3273cba58287c9e825a255b1d919fae6928d0c8df166dda50337178292f6 Acquire or renew the placement lease in MongoDB and resolve the named Kameo peer.
    pub(crate) async fn owner(&self) -> Result<FileOwner, ()> {
        let peer = self.network.peer().await?;
        let (actor, endpoint) = self
            .host
            .get_or_try_init(|| async {
                let actor = FileActor::spawn(());
                let endpoint = peer.endpoint(&actor).await?;
                Ok::<_, ()>((actor, endpoint))
            })
            .await?;
        #[cfg(test)]
        if endpoint.is_empty() {
            return Ok(FileOwner::Local(actor.clone()));
        }

        let mut candidate = endpoint.clone();
        candidate.insert("incarnation", &self.incarnation);
        let take_or_renew = vec![
            doc! {"$set": {"placement": {"$cond":[
                {"$lte":[{"$ifNull":["$until",null]},"$$NOW"]},
                {"$literal":candidate}, "$placement"
            ]}}},
            doc! {"$set":{"until": {"$cond":[
                {"$eq":["$placement.incarnation",&self.incarnation]},
                {"$add":["$$NOW",LEASE_MS]}, "$until"
            ]}}},
        ];
        let id = doc! {"_id": &self.installation};
        let update = |insert| {
            self.directory
                .find_one_and_update(id.clone(), take_or_renew.clone())
                .upsert(insert)
                .return_document(ReturnDocument::After)
        };
        let row = match update(true).await {
            Err(e) if crate::store::duplicate_key(&e) => update(false).await,
            result => result,
        }
        .map_err(|_| ())?
        .ok_or(())?;
        let placement = row.get_document("placement").map_err(|_| ())?;
        let holder = placement.get_str("incarnation").map_err(|_| ())?;
        if holder == self.incarnation {
            return Ok(FileOwner::Local(actor.clone()));
        }
        let remote: RemoteActorRef<FileActor> =
            rmp_serde::from_slice(placement.get_binary_generic("actor").map_err(|_| ())?)
                .map_err(|_| ())?;
        peer.connect(
            *remote.id().peer_id().ok_or(())?,
            placement
                .get_str("address")
                .map_err(|_| ())?
                .parse()
                .map_err(|_| ())?,
        )
        .await?;
        let renewed = self
            .directory
            .update_one(
                doc! {"_id":&self.installation,"placement.incarnation":holder,
                "$expr":{"$gt":["$until","$$NOW"]}},
                vec![doc! {"$set":{"until":{"$add":["$$NOW",LEASE_MS]}}}],
            )
            .await
            .map_err(|_| ())?;
        if renewed.matched_count == 1 {
            Ok(FileOwner::Remote(remote))
        } else {
            Err(())
        }
    }

    // verus-boundary 6b6cbd40f240c72f3fd20a6dbd06353e5e48696be088ca5e497494eb3d670014 Stop the registered actor and delete this incarnation's placement in MongoDB.
    pub(crate) async fn shutdown(&self) -> Result<(), ()> {
        if let Some((actor, _)) = self.host.get() {
            let stopped = actor.stop_gracefully().await;
            actor.wait_for_shutdown().await;
            stopped.map_err(|_| ())?;
            self.directory
                .delete_one(
                    doc! {"_id":&self.installation, "placement.incarnation":&self.incarnation},
                )
                .await
                .map_err(|_| ())?;
        }
        Ok(())
    }
}
