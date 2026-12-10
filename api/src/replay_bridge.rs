//! During a rolling upgrade, bridge replicas must win the original stream and
//! the keyed claim before accepting a live assertion. Once every old replica
//! has drained and its last assertion has expired, keyed replicas can take over.
use super::*;
use crate::identity::{now, BAD, DOWN};
use chrono_kameo_es::{Aggregate, CommandError, Entity, Journal, StoreResult, Stores};
use kameo::{
    actor::{ActorRef, Spawn},
    error::SendError,
    message::{Context, Message},
    Actor,
};
use mongodb::bson::Document;
use serde::{Deserialize, Serialize};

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
struct LegacyGuard {
    entity: Entity<Projection>,
}

impl LegacyGuard {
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
impl Message<ClaimAssertion> for LegacyGuard {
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

pub struct ReplayScope {
    key: Document,
    legacy: Option<ActorRef<LegacyGuard>>,
}

impl ReplayScope {
    // verus-boundary 58607a2a54c2d1c1eb4cdc44a93f5409333f25bcb15fff617832fbfbcec93655 Constructs the original namespace and provider when the deployer enables the bridge and retains the keyed scope for every mode.
    pub fn new(
        db: &mongodb::Database,
        env: &Settings,
        key: Document,
        namespace: &[&str],
    ) -> std::result::Result<Self, Box<dyn Error>> {
        let bridge = option_env!("LEAN4HUMAN_BUILD_REPLAY_BRIDGE").is_some()
            || env
                .get("NYXID_REPLAY_BRIDGE")
                .map_or(Ok(false), |value| value.parse())?;
        let legacy = if bridge {
            let stores = chrono_kameo_es::providers(db, &serde_json::to_string(namespace)?, env)
                .map_err(|e| e as Box<dyn Error>)?;
            let prune = env
                .get("NYXID_REPLAY_PRUNE_LOGS")
                .map_or(Ok(false), |value| value.parse())?;
            Some(LegacyGuard::start(stores, prune))
        } else {
            None
        };
        Ok(Self { key, legacy })
    }

    // verus-boundary 09cc056cb3ee3cfe60270ad49fc8472e4d72f049bc26f919d172a52e5b5ec416 Awaits the original stream claim when enabled and then awaits the keyed store, propagating both providers' errors.
    pub async fn claim(
        &self,
        keyed: &crate::replay::ReplayGuard,
        id: &str,
        expires: u64,
    ) -> Result<()> {
        if let Some(actor) = &self.legacy {
            LegacyGuard::claim(actor, id, expires).await?;
        }
        keyed.claim(&self.key, id, expires).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::ReplayGuard;
    use mongodb::bson::{doc, oid::ObjectId};

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn mongo_legacy_bridge_and_keyed_replicas_share_live_claims() {
        verify_generations(false).await;
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI and TEST_REDIS_URL"]
    async fn redis_legacy_bridge_and_keyed_replicas_share_live_claims() {
        verify_generations(true).await;
    }

    async fn verify_generations(redis: bool) {
        let database = format!("bridge_{}", ObjectId::new());
        let mut env: Settings = [
            (
                "MONGODB_URI".into(),
                std::env::var("TEST_MONGODB_URI").unwrap(),
            ),
            ("MONGODB_DATABASE".into(), database.clone()),
            ("NYXID_REPLAY_BRIDGE".into(), "true".into()),
        ]
        .into();
        if redis {
            env.insert("EVENT_STORE_PROVIDER".into(), "redis".into());
            env.insert("REDIS_URL".into(), std::env::var("TEST_REDIS_URL").unwrap());
        }
        let store = store::Store::new(&env).await.unwrap();
        let keyed_guard = ReplayGuard::new(&store.db, &env).unwrap();
        let issuer = format!("https://{database}.test");
        let mut keyed_env = env.clone();
        keyed_env.remove("NYXID_REPLAY_BRIDGE");
        for (namespace, key) in [
            (
                vec!["nyxReplay", &issuer, "aud", "service"],
                doc! {"issuer": &issuer, "audience": "aud", "service":"service"},
            ),
            (vec!["nyxPersonalReplay", &issuer], doc! {"issuer": &issuer}),
        ] {
            let stores = chrono_kameo_es::providers(
                &store.db,
                &serde_json::to_string(&namespace).unwrap(),
                &env,
            )
            .unwrap();
            let legacy = LegacyGuard::start(stores, false);
            let bridge = ReplayScope::new(&store.db, &env, key.clone(), &namespace).unwrap();
            let keyed = ReplayScope::new(&store.db, &keyed_env, key, &namespace).unwrap();
            assert!(keyed.legacy.is_none());
            let exp = now() + 60;

            LegacyGuard::claim(&legacy, "accepted-by-old", exp)
                .await
                .unwrap();
            assert_eq!(
                bridge
                    .claim(&keyed_guard, "accepted-by-old", exp)
                    .await
                    .unwrap_err()
                    .0,
                BAD.0
            );

            bridge
                .claim(&keyed_guard, "accepted-by-bridge", exp)
                .await
                .unwrap();
            assert_eq!(
                LegacyGuard::claim(&legacy, "accepted-by-bridge", exp)
                    .await
                    .unwrap_err()
                    .0,
                BAD.0
            );
            assert_eq!(
                keyed
                    .claim(&keyed_guard, "accepted-by-bridge", exp)
                    .await
                    .unwrap_err()
                    .0,
                BAD.0
            );

            keyed
                .claim(&keyed_guard, "accepted-by-new", exp)
                .await
                .unwrap();
            assert_eq!(
                bridge
                    .claim(&keyed_guard, "accepted-by-new", exp)
                    .await
                    .unwrap_err()
                    .0,
                BAD.0
            );
        }
        store.db.drop().await.unwrap();
    }
}
