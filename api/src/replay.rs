use super::*;
use crate::identity::{now, BAD, DOWN};
use mongodb::{
    bson::{doc, oid::ObjectId, DateTime, Document},
    options::{IndexOptions, ReturnDocument},
    Collection, IndexModel,
};
use tokio::sync::OnceCell;

struct MongoClaims {
    claims: Collection<Document>,
    index: OnceCell<()>,
}

impl MongoClaims {
    // verus-boundary 4677c3c0476241c7c36ad55633b2a423a176c2690349d7a66d2f3114041e92fe Opens the shared claim collection with the store's journaled majority write concern.
    pub fn new(db: &mongodb::Database) -> Self {
        Self {
            claims: store::durable_collection(db, "nyxAssertionClaims"),
            index: OnceCell::new(),
        }
    }

    // verus-boundary 856fcb504109e26ed6567e59b93f402ce41ea3b45dd327eb4133e14830b2ca53 Use the existing OnceCell to create the MongoDB TTL index and propagate driver errors.
    async fn prepare(&self) -> Result<()> {
        self.index
            .get_or_try_init(|| async {
                self.claims
                    .create_index(
                        IndexModel::builder()
                            .keys(doc! { "expiresAt": 1 })
                            .options(IndexOptions::builder().expire_after(Duration::ZERO).build())
                            .build(),
                    )
                    .await
                    .map(|_| ())
                    .map_err(|_| DOWN)
            })
            .await?;
        Ok(())
    }

    // verus-boundary dc82332127e8ef83b6e3c19218568ef70d3734d48e13c070210d5b9138b9e80d Ensure the TTL index exists, execute the atomic MongoDB claim and apply claimed_assertion to its receipt and clocks.
    pub async fn claim(&self, scope: &Document, id: &str, expires: u64) -> Result<()> {
        self.prepare().await?;
        let expires_millis =
            i64::try_from(expires.checked_mul(1000).ok_or(BAD)?).map_err(|_| BAD)?;
        let deadline = DateTime::from_millis(expires_millis);
        let receipt = ObjectId::new();
        // Compare on the database clock, also used by MongoDB TTL. The TTL sweep may lag.
        // Return the winning receipt in the same atomic operation, including on driver retries.
        let update = doc! {
            "$replaceWith": { "$cond": [
                { "$gt": ["$expiresAt", "$$NOW"] },
                "$$ROOT",
                { "_id": "$_id", "expiresAt": deadline, "claimedAt": "$$NOW", "receipt": receipt }
            ] }
        };
        let written = self
            .claims
            .find_one_and_update(doc! { "_id": { "scope": scope, "jti": id } }, vec![update])
            .upsert(true)
            .return_document(ReturnDocument::After)
            .await
            .map_err(|error| {
                if store::duplicate_key(&error) {
                    BAD
                } else {
                    DOWN
                }
            })?
            .ok_or(DOWN)?;
        let accepted = access_policy::claimed_assertion(
            written.get_object_id("receipt").map_err(|_| DOWN)? == receipt,
            written
                .get_datetime("claimedAt")
                .map_err(|_| DOWN)?
                .timestamp_millis(),
            expires_millis,
            now(),
            expires,
        );
        accepted.then_some(()).ok_or(BAD)
    }
}

// Redis TIME and SET run as one script so an already expired assertion cannot
// be accepted even when the API clock trails the store's clock.
const REDIS_CLAIM: &str = r#"
if tonumber(redis.call('TIME')[1]) >= tonumber(ARGV[1]) then return 0 end
if redis.call('SET', KEYS[1], '1', 'NX', 'EXAT', ARGV[1]) then return 1 end
return 0
"#;

struct RedisClaims {
    connection: redis::aio::ConnectionManager,
    database: String,
    replicas: u64,
}

enum Backend {
    Redis(RedisClaims),
    Mongo(MongoClaims),
}

pub struct ReplayGuard {
    backend: Backend,
    bindings: Collection<Document>,
    ready: OnceCell<()>,
}

impl ReplayGuard {
    // verus-boundary 3105e4f8413fdebf389ec43716f3638cd6816ff4eb74ba2dad5da6091abe89e4 Forward startup preparation to the MongoDB backend which owns the TTL index.
    pub(crate) async fn prepare_index(&self, db: &mongodb::Database) -> Result<()> {
        if let Backend::Mongo(store) = &self.backend {
            store.prepare().await?;
            // Create the empty collection only. The first authenticated
            // claim still selects and checks the backend atomically.
            db.create_collection(self.bindings.name())
                .await
                .map_err(|_| DOWN)?;
        }
        Ok(())
    }

    // verus-boundary fc94daf8cf74e80e9cedca52728770326ecb5c84e26670b1476ae95186b49184 Parses the provider and replica acknowledgements, opens the selected MongoDB or Redis client and its journaled provider binding.
    pub fn new(
        db: &mongodb::Database,
        env: &Settings,
    ) -> std::result::Result<Self, Box<dyn Error>> {
        let backend = match env.get("EVENT_STORE_PROVIDER").map(String::as_str) {
            None | Some("mongo") => Backend::Mongo(MongoClaims::new(db)),
            Some("redis") => {
                let url = env.get("REDIS_URL");
                let (_, connection) = crate::stats_redis::redis_connection(
                    url.map(String::as_str)
                        .unwrap_or("redis://127.0.0.1:26379/"),
                    env.get("REDIS_CA_FILE").map(String::as_str),
                    Duration::from_secs(4),
                )?;
                Backend::Redis(RedisClaims {
                    connection,
                    database: db.name().to_owned(),
                    replicas: env.get("REDIS_AOF_REPLICAS").map_or(Ok(0), |n| n.parse())?,
                })
            }
            _ => return Err("invalid EVENT_STORE_PROVIDER".into()),
        };
        Ok(Self {
            backend,
            bindings: store::durable_collection(db, "nyxReplayBindings"),
            ready: OnceCell::new(),
        })
    }

    // verus-boundary 5b0ac52c6f1cf8b159989a8935ce44f15774aedc36b7ed6c6aa1aab683bd0928 Checks Redis durability settings, binds the site's provider with a MongoDB unique-key upsert, then dispatches claims to the selected backend.
    pub async fn claim(&self, scope: &Document, id: &str, expires: u64) -> Result<()> {
        self.ready
            .get_or_try_init(|| async {
                let provider = match &self.backend {
                    Backend::Mongo(_) => "mongo",
                    Backend::Redis(redis) => {
                        let config: HashMap<String, String> = redis::cmd("CONFIG")
                            .arg("GET")
                            .arg("appendonly")
                            .arg("maxmemory-policy")
                            .query_async(&mut redis.connection.clone())
                            .await
                            .map_err(|_| DOWN)?;
                        if !access_policy::persistent_redis(
                            config.get("appendonly").is_some_and(|s| s == "yes"),
                            config
                                .get("maxmemory-policy")
                                .is_some_and(|s| s == "noeviction"),
                        ) {
                            return Err(DOWN);
                        }
                        "redis"
                    }
                };
                let binding = self
                    .bindings
                    .find_one_and_update(
                        doc! {"_id": "assertions-v2"},
                        doc! {"$setOnInsert": {"provider": provider}},
                    )
                    .upsert(true)
                    .return_document(ReturnDocument::After)
                    .await
                    .map_err(|_| DOWN)?
                    .ok_or(DOWN)?;
                (binding.get_str("provider").map_err(|_| DOWN)? == provider)
                    .then_some(())
                    .ok_or(DOWN)
            })
            .await?;
        match &self.backend {
            Backend::Mongo(store) => store.claim(scope, id, expires).await,
            Backend::Redis(redis) => redis.claim(scope, id, expires).await,
        }
    }
}

impl RedisClaims {
    // verus-boundary ab3bf3f996c0b76054623511c1560b0ad7e62fb1ac91160be939d3672a079054 Encodes the scoped key and executes an atomic expiry-checked Redis SET NX EXAT and WAITAOF on one connection, passing the acknowledgements to redis_claim.
    async fn claim(&self, scope: &Document, id: &str, expires: u64) -> Result<()> {
        let key = format!(
            "nyx:assertion:v2:{}",
            serde_json::to_string(&(&self.database, scope, id)).map_err(|_| DOWN)?
        );
        let (first, (local, replicas)): (bool, (u64, u64)) = redis::pipe()
            .cmd("EVAL")
            .arg(REDIS_CLAIM)
            .arg(1)
            .arg(key)
            .arg(expires)
            .cmd("WAITAOF")
            .arg(1)
            .arg(self.replicas)
            .arg(2000)
            .query_async(&mut self.connection.clone())
            .await
            .map_err(|_| DOWN)?;
        match access_policy::redis_claim(first, expires, now(), local, replicas, self.replicas) {
            access_policy::RedisClaim::Accepted => Ok(()),
            access_policy::RedisClaim::Invalid => Err(BAD),
            access_policy::RedisClaim::Unavailable => Err(DOWN),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{stream, TryStreamExt};
    use std::time::Instant;

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn index_preparation_does_not_bind_and_a_failed_attempt_can_recover() {
        let client = mongodb::Client::with_uri_str(std::env::var("TEST_MONGODB_URI").unwrap())
            .await
            .unwrap();
        let db = client.database(&format!("prepare_claim_{}", ObjectId::new()));
        let guard = ReplayGuard::new(&db, &Settings::new()).unwrap();
        let claims = db.collection::<Document>("nyxAssertionClaims");
        let conflicting = claims
            .create_index(IndexModel::builder().keys(doc! {"expiresAt":1}).build())
            .await
            .unwrap();
        assert!(guard.prepare_index(&db).await.is_err());
        assert_eq!(guard.bindings.count_documents(doc! {}).await.unwrap(), 0);
        assert_eq!(claims.count_documents(doc! {}).await.unwrap(), 0);
        claims.drop_index(conflicting.index_name).await.unwrap();
        let scope = doc! {"service":"prepare"};
        let until = now() + 60;
        guard.claim(&scope, "once", until).await.unwrap();
        assert_eq!(
            guard.claim(&scope, "once", until).await.unwrap_err().1,
            BAD.1
        );
        assert_eq!(claims.count_documents(doc! {}).await.unwrap(), 1);
        db.drop().await.unwrap();
        let fresh = ReplayGuard::new(&db, &Settings::new()).unwrap();
        fresh.prepare_index(&db).await.unwrap();
        fresh.prepare_index(&db).await.unwrap();
        assert!(db
            .list_collection_names()
            .await
            .unwrap()
            .contains(&fresh.bindings.name().to_owned()));
        assert_eq!(fresh.bindings.count_documents(doc! {}).await.unwrap(), 0);
        assert_eq!(claims.count_documents(doc! {}).await.unwrap(), 0);
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn mongo_replicas_claim_live_assertions_and_reject_every_replay() {
        replica_contract(false).await;
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI and TEST_REDIS_URL"]
    async fn redis_replicas_claim_live_assertions_and_reject_every_replay() {
        replica_contract(true).await;
    }

    async fn replica_contract(redis: bool) {
        const COUNT: usize = 15_001;
        let mut settings: Settings = [
            (
                "MONGODB_URI".into(),
                std::env::var("TEST_MONGODB_URI").unwrap(),
            ),
            (
                "MONGODB_DATABASE".into(),
                format!("test_assertions_{}", ObjectId::new()),
            ),
        ]
        .into();
        if redis {
            settings.insert("EVENT_STORE_PROVIDER".into(), "redis".into());
            settings.insert("REDIS_URL".into(), std::env::var("TEST_REDIS_URL").unwrap());
            if let Ok(ca) = std::env::var("TEST_REDIS_CA_FILE") {
                settings.insert("REDIS_CA_FILE".into(), ca);
            }
        }
        let a = store::Store::new(&settings).await.unwrap();
        let b = store::Store::new(&settings).await.unwrap();
        let c = store::Store::new(&settings).await.unwrap();
        let guards = [&a, &b, &c].map(|s| ReplayGuard::new(&s.db, &settings).unwrap());
        let scope = doc! { "issuer": "test" };
        let started = Instant::now();
        let expires = now() + 60;
        stream::iter((0..COUNT).map(Ok))
            .try_for_each_concurrent(96, |n| {
                let winner = &guards[n % guards.len()];
                let other = &guards[(n + 1) % guards.len()];
                let scope = &scope;
                async move {
                    let id = n.to_string();
                    winner.claim(scope, &id, expires).await?;
                    let error = other
                        .claim(scope, &id, expires)
                        .await
                        .expect_err("duplicate");
                    assert_eq!(error.0, StatusCode::UNAUTHORIZED);
                    Ok::<_, ApiError>(())
                }
            })
            .await
            .unwrap();
        assert!(
            now() < expires,
            "a replay test must complete before the assertions expire"
        );
        println!(
            "{COUNT} fresh and {COUNT} duplicate claims across 3 clients in {:?}",
            started.elapsed()
        );

        let restarted = ReplayGuard::new(&a.db, &settings).unwrap();
        assert_eq!(
            restarted.claim(&scope, "0", expires).await.unwrap_err().0,
            StatusCode::UNAUTHORIZED
        );
        let other_scope = doc! { "issuer": "test", "audience": "aud", "service": "registered" };
        restarted.claim(&other_scope, "0", expires).await.unwrap();

        assert_eq!(
            restarted
                .claim(&scope, "expired", now())
                .await
                .unwrap_err()
                .0,
            StatusCode::UNAUTHORIZED,
        );
        if redis {
            // The fixture is a single primary. Redis may have consumed the key even
            // though the request cannot receive its required replica acknowledgement.
            let mut replicated = settings.clone();
            replicated.insert("REDIS_AOF_REPLICAS".into(), "1".into());
            let replicated = ReplayGuard::new(&a.db, &replicated).unwrap();
            let expiry = now() + 60;
            assert_eq!(
                replicated
                    .claim(&scope, "unconfirmed", expiry)
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::SERVICE_UNAVAILABLE
            );
            assert_eq!(
                restarted
                    .claim(&scope, "unconfirmed", expiry)
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::UNAUTHORIZED
            );
            let mut conflicting = settings.clone();
            conflicting.insert("EVENT_STORE_PROVIDER".into(), "mongo".into());
            let conflicting = ReplayGuard::new(&a.db, &conflicting).unwrap();
            assert_eq!(
                conflicting
                    .claim(&scope, "conflict", expires)
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::SERVICE_UNAVAILABLE
            );
        }

        if let Backend::Mongo(mongo) = &restarted.backend {
            // Keep this expired row physically present, as occurs between TTL passes.
            mongo
                .claims
                .insert_one(doc! {
                    "_id": { "scope": &scope, "jti": "reused" },
                    "expiresAt": DateTime::from_millis(0),
                })
                .await
                .unwrap();
            restarted.claim(&scope, "reused", expires).await.unwrap();
            assert_eq!(
                restarted
                    .claim(&scope, "reused", expires)
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::UNAUTHORIZED
            );
            // A collection-validation fault makes MongoDB reject the write.
            a.db.run_command(doc! {
                "collMod": "nyxAssertionClaims",
                "validator": { "unavailableTestField": { "$exists": true } },
            })
            .await
            .unwrap();
            assert_eq!(
                restarted
                    .claim(&scope, "unavailable", expires)
                    .await
                    .unwrap_err()
                    .0,
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
        a.db.drop().await.unwrap();
    }
}
