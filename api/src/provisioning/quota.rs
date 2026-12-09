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

    fn apply(&mut self, event: Pause) -> StoreResult<()> {
        let clock = match event.bucket {
            Bucket::Core => &mut self.core,
            Bucket::Graphql => &mut self.graphql,
            Bucket::Installation => &mut self.installation,
        };
        *clock = (*clock).max(event.until);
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
    pub fn start(database: &Database, installation: &str) -> StoreResult<ActorRef<Self>> {
        let journal = Journal::mongo(database, &format!("github-quota/{installation}"))?;
        Ok(Self::spawn(Self {
            entity: Entity::open(journal, true),
            pending: Vec::new(),
        }))
    }
    async fn persist(&mut self) -> Result<(), ()> {
        while let Some(pause) = self.pending.last().copied() {
            match self
                .entity
                .execute(|state| {
                    (pause.until > state.deadline(pause.bucket))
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

    async fn handle(&mut self, pause: Pause, _: &mut Context<Self, Self::Reply>) -> Self::Reply {
        if let Some(previous) = self
            .pending
            .iter_mut()
            .find(|item| item.bucket == pause.bucket)
        {
            previous.until = previous.until.max(pause.until);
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
}

impl Gate {
    pub fn new(actor: &ActorRef<Quota>, bucket: Bucket) -> Self {
        Self {
            actor: actor.clone(),
            bucket,
        }
    }

    pub async fn deadline(&self) -> Result<Option<i64>, ()> {
        self.actor.ask(Admit(self.bucket)).await.map_err(|_| ())
    }

    pub async fn pause(&self, pause: Pause) -> Result<(), ()> {
        self.actor.ask(pause).await.map_err(|_| ())
    }

    pub fn bucket(&self) -> Bucket {
        self.bucket
    }
}
