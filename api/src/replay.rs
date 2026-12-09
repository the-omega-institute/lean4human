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

#[cfg(test)]
use crate::runtime_policy::CLAIM_LIMIT as LIMIT;
use crate::runtime_policy::{claim_clock, live_at, room_for_claim};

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
    // verus-boundary 7a8d00730a79a4b2d9b905f76c69b2cbbe4ca454874efd18a3640c6a8150dd60 Reads the clock and stored claims, applies claim_clock, fresh_claim, live_at and room_for_claim, and builds the journal event or domain error.
    fn decide(&self, claim: &ClaimAssertion) -> Result<ReplayEvent> {
        let at = claim_clock(now(), self.clock);
        if !access_policy::fresh_claim(claim.expires, at, self.active.get(&claim.id).copied()) {
            return Err(BAD);
        }
        if !room_for_claim(self.active.len())
            && !room_for_claim(
                self.active
                    .values()
                    .filter(|exp| live_at(**exp, at))
                    .count(),
            )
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
    // verus-boundary 544a51a68468cf0403ad3a2c44e6b2bcdb493ef0df6f83e9390b239b6346c1ae Decodes the stored event, gates the projection with replayable_event, and mutates the HashMap using live_at for expiry.
    fn apply(&mut self, event: ReplayEvent) -> StoreResult<()> {
        let ReplayEvent::AssertionClaimed { id, at, expires } = event;
        if !access_policy::replayable_event(self.clock, at, expires) {
            return Err("invalid assertion event timestamp".into());
        }
        if self.clock != at {
            self.active.retain(|_, expiry| live_at(*expiry, at));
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
    // verus-boundary 4e7d99b8f51089bf9fc2f721df8e0665d144f140bd930dcab70a4248fd02643c Opens the event-sourced replay aggregate with the supplied stores and prune configuration, then spawns it.
    pub fn start(stores: Stores, prune: bool) -> ActorRef<Self> {
        Self::spawn(Self {
            entity: Entity::open(Journal(stores), prune),
        })
    }
    // verus-boundary b1c807b240e93b1b8cc55fe888856ce72f397b95a2aa11192ccee079b8f14c4b Sends a claim to the Kameo actor and maps delivery or handler errors to the API.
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
    // verus-boundary 582aef2388f05dbac2280de7694aec83cfdccb8ec91bdadbe9d93d4d99f916ca Executes the persisted aggregate command, maps store errors and applies live_at against the clock after the commit.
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
        if !live_at(claim.expires, now()) {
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
