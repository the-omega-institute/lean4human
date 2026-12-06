use super::*;
use crate::identity::{now, BAD, DOWN};
use chrono_kameo_es::{Aggregate, CommandError, Entity, Journal, StoreResult, Stores};
use kameo::{
    actor::{ActorRef, Spawn},
    error::SendError,
    message::{Context, Message},
    Actor,
};
use serde::{Deserialize, Serialize};

const LIMIT: usize = 10_000;

struct ClaimAssertion {
    id: String,
    expires: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type")]
enum ReplayEvent {
    AssertionClaimed { id: String, at: u64, expires: u64 },
}

#[derive(Default, Serialize, Deserialize)]
struct Projection {
    clock: u64,
    active: HashMap<String, u64>,
}

impl Projection {
    fn decide(&self, claim: &ClaimAssertion) -> Result<ReplayEvent> {
        let at = now().max(self.clock);
        if !access_policy::fresh_claim(claim.expires, at, self.active.get(&claim.id).copied()) {
            return Err(BAD);
        }
        if self.active.len() >= LIMIT
            && self.active.values().filter(|exp| **exp > at).count() >= LIMIT
        {
            return Err(DOWN);
        }
        Ok(ReplayEvent::AssertionClaimed {
            id: claim.id.clone(),
            at,
            expires: claim.expires,
        })
    }
}

impl Aggregate for Projection {
    type Event = ReplayEvent;

    // Both confirmed appends and replay use the same event timestamp and fold.
    fn apply(&mut self, event: ReplayEvent) -> StoreResult<()> {
        let ReplayEvent::AssertionClaimed { id, at, expires } = event;
        if !access_policy::replayable_event(self.clock, at, expires) {
            return Err("invalid assertion event timestamp".into());
        }
        if self.clock != at {
            self.active.retain(|_, expiry| *expiry > at);
            self.clock = at;
        }
        self.active.insert(id, expires);
        Ok(())
    }
}

#[derive(Actor)]
pub struct ReplayGuard {
    entity: Entity<Projection>,
}

impl ReplayGuard {
    pub fn start(stores: Stores, prune: bool) -> ActorRef<Self> {
        Self::spawn(Self {
            entity: Entity::open(Journal(stores), prune),
        })
    }
    pub async fn claim(actor: &ActorRef<Self>, id: &str, expires: u64) -> Result<()> {
        actor
            .ask(ClaimAssertion {
                id: id.into(),
                expires,
            })
            .await
            .map_err(|e| match e {
                SendError::HandlerError(reason) => reason,
                _ => DOWN,
            })
    }
}
impl Message<ClaimAssertion> for ReplayGuard {
    type Reply = Result<()>;
    async fn handle(
        &mut self,
        claim: ClaimAssertion,
        _: &mut Context<Self, Self::Reply>,
    ) -> Self::Reply {
        self.entity
            .execute(|state| state.decide(&claim))
            .await
            .map_err(|error| match error {
                CommandError::Rejected(reason) => reason,
                CommandError::Unavailable(_) => DOWN,
            })?;
        if claim.expires <= now() {
            return Err(BAD);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(n: u64, at: u64) -> ReplayEvent {
        ReplayEvent::AssertionClaimed {
            id: n.to_string(),
            at,
            expires: at + 60,
        }
    }

    #[test]
    fn projection_expires_and_bounds_live_ids() {
        let at = now();
        let mut p = Projection::default();
        for n in 1..=LIMIT as u64 {
            p.apply(event(n, at)).unwrap();
        }
        let cmd = |id: &str| ClaimAssertion {
            id: id.into(),
            expires: at + 60,
        };
        assert!(matches!(
            p.decide(&cmd("1")),
            Err(ApiError(StatusCode::UNAUTHORIZED, _))
        ));
        assert!(matches!(
            p.decide(&cmd("fresh")),
            Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, _))
        ));
        p.apply(event(0, at + 61)).unwrap();
        assert_eq!(p.active.len(), 1);
    }
    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn idle_guard_snapshots_prunes_and_rejects_replay_after_restart() {
        let client = mongodb::Client::with_uri_str(std::env::var("TEST_MONGODB_URI").unwrap())
            .await
            .unwrap();
        let db = client.database(&format!(
            "test_idle_{}",
            mongodb::bson::oid::ObjectId::new()
        ));
        let stores = chrono_kameo_es::providers(&db, "idle", &Settings::new()).unwrap();
        let actor = ReplayGuard::start(stores.clone(), true);
        let expires = now() + 60;
        ReplayGuard::claim(&actor, "claimed", expires)
            .await
            .unwrap();
        tokio::time::sleep(chrono_kameo_es::IDLE + Duration::from_secs(1)).await;
        assert_eq!(stores.states.load().await.unwrap().unwrap().revision, 1);
        assert!(stores.events.read(0, 1).await.unwrap().is_empty());
        drop(actor);
        let restarted = ReplayGuard::start(stores, true);
        assert!(matches!(
            ReplayGuard::claim(&restarted, "claimed", expires).await,
            Err(ApiError(StatusCode::UNAUTHORIZED, _))
        ));
        drop(restarted);
        db.drop().await.unwrap();
    }
}
