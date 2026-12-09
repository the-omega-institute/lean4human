//! Each installation owns one journal. Replicas read its confirmed deadlines
//! before sending authenticated requests. Only an extended deadline is appended.
use chrono_kameo_es::{Aggregate, CommandError, Entity, Journal, StoreResult};
use kameo::{
    actor::{ActorRef, Spawn},
    message::{Context, Message},
    Actor,
};
use mongodb::Database;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(super) enum Bucket {
    Core,
    Graphql,
    Installation,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(super) struct Pause {
    pub bucket: Bucket,
    pub until: i64,
}

#[derive(Default, Deserialize, Serialize)]
struct Deadlines {
    core: i64,
    graphql: i64,
    installation: i64,
}

impl Deadlines {
    // verus-boundary 2f4712ca45af7bc98852c8c6e9bd9430dc204b6c156ea911198e58902c7c2a7d Projects the journal clock corresponding to the serialized quota bucket.
    fn deadline(&self, bucket: Bucket) -> i64 {
        match bucket {
            Bucket::Core => self.core,
            Bucket::Graphql => self.graphql,
            Bucket::Installation => self.installation,
        }
    }
}

impl Aggregate for Deadlines {
    type Event = Pause;

    // verus-boundary c532e556e1c978c995f2b53f9ca2b06b23e90e2abdbf4055f6092aa12e5d92fa Replays a Mongo journal event into its bucket using the proved monotonic latest_reset.
    fn apply(&mut self, event: Pause) -> StoreResult<()> {
        let clock = match event.bucket {
            Bucket::Core => &mut self.core,
            Bucket::Graphql => &mut self.graphql,
            Bucket::Installation => &mut self.installation,
        };
        *clock = crate::repository_policy::latest_reset(Some(*clock), event.until);
        Ok(())
    }
}

#[derive(Actor)]
pub(super) struct Quota {
    entity: Entity<Deadlines>,
    pending: Vec<Pause>,
}

#[derive(Clone, Copy)]
struct Admit(Bucket);

impl Quota {
    // verus-boundary 2faf3af17c2091a175f711f5bbf7f261a3fe4334f1b861f9fdc9606dacb4d98f Opens the installation-specific MongoDB journal and spawns its Kameo quota actor.
    pub fn start(database: &Database, installation: &str) -> StoreResult<ActorRef<Self>> {
        let journal = Journal::mongo(database, &format!("github-quota/{installation}"))?;
        Ok(Self::spawn(Self {
            entity: Entity::open(journal, true),
            pending: Vec::new(),
        }))
    }
    // verus-boundary 6afc49f32855eeedc3e05c841ee3060e46c2b13d5adac9f42dce6af81728632a Appends pauses through the event store only when extend_quota allows an extension.
    async fn persist(&mut self) -> Result<(), ()> {
        while let Some(pause) = self.pending.last().copied() {
            match self
                .entity
                .execute(|state| {
                    crate::repository_policy::extend_quota(
                        state.deadline(pause.bucket),
                        pause.until,
                    )
                    .then_some(pause)
                    .ok_or(())
                })
                .await
            {
                Ok(_) | Err(CommandError::Rejected(())) => {
                    self.pending.pop();
                }
                Err(CommandError::Unavailable(_)) => return Err(()),
            }
        }
        Ok(())
    }
}

impl Message<Admit> for Quota {
    type Reply = Result<Option<i64>, ()>;

    // verus-boundary 4f1c929e2e9cef1b53677ee6206a1002ec5a2662bb30c460ccd63936215849f0 Confirms the verified quota_pause decision against the journal head before answering an actor request.
    async fn handle(
        &mut self,
        Admit(bucket): Admit,
        _: &mut Context<Self, Self::Reply>,
    ) -> Self::Reply {
        self.persist().await?;
        // Durable execute confirms a no-event decision against the journal head and
        // re-decides after a competing append. Ordinary permits leave no journal row.
        match self
            .entity
            .execute(|state| {
                Err(crate::publication_policy::quota_pause(
                    state.installation,
                    state.deadline(bucket),
                    super::github::now_seconds(),
                ))
            })
            .await
        {
            Err(CommandError::Rejected(until)) => Ok(until),
            _ => Err(()),
        }
    }
}

impl Message<Pause> for Quota {
    type Reply = Result<(), ()>;

    // verus-boundary 6068b983a4c1ba8b9db833b6fce9ee6a1a405f2b6e262622691cf78bc92a8f1d Coalesces actor inbox pauses with latest_reset before saving them through the quota journal.
    async fn handle(&mut self, pause: Pause, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        if let Some(previous) = self
            .pending
            .iter_mut()
            .find(|item| item.bucket == pause.bucket)
        {
            previous.until =
                crate::repository_policy::latest_reset(Some(previous.until), pause.until);
        } else {
            self.pending.push(pause);
        }
        self.persist().await
    }
}

#[derive(Clone)]
pub(super) struct Gate {
    actor: ActorRef<Quota>,
    bucket: Bucket,
    pub installation_id: String,
}

impl Gate {
    // verus-boundary 1f802cd5f9324767efe079a200412515f64cf794581e21b1332f313cb22044dc Binds a cloned Kameo actor reference to its installation and quota bucket for request admission.
    pub fn new(actor: &ActorRef<Quota>, bucket: Bucket, installation_id: &str) -> Self {
        Self {
            actor: actor.clone(),
            bucket,
            installation_id: installation_id.to_owned(),
        }
    }

    // verus-boundary 661f898e47fda2de59383e3f6798bd15df3af3c30cfe05a7a204043feda993b8 Sends an Admit message to the installation actor and maps Kameo delivery failures.
    pub async fn deadline(&self) -> Result<Option<i64>, ()> {
        self.actor.ask(Admit(self.bucket)).await.map_err(|_| ())
    }

    // verus-boundary eb6e0b923584e0081a1ab27a8406de2b1454977559b2f584273fb7319f7908c8 Forwards a provider reset to the quota actor and waits for journal confirmation.
    pub async fn pause(&self, pause: Pause) -> Result<(), ()> {
        self.actor.ask(pause).await.map_err(|_| ())
    }

    // verus-boundary e40608aa357465dad5493bae619a9553a7acc123ec1f76a02e24d275a314304e Exposes the quota actor handle's configured bucket to GitHub diagnostics.
    pub fn bucket(&self) -> Bucket {
        self.bucket
    }
}
