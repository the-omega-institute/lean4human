//! A signed NyxID identity opens one short-lived private research connection.

use crate::{auth, auth_policy, identity, stats_redis::SiteRedis, ApiError, App, Result};
use axum::{
    extract::{ws::WebSocketUpgrade, RawQuery, State},
    http::{HeaderMap, Method, StatusCode},
    response::Response,
    Json,
};
use uuid::Uuid;

const UNAVAILABLE: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "dispatch_unavailable");
const BAD_TICKET: ApiError = ApiError(StatusCode::UNAUTHORIZED, "invalid_dispatch_ticket");
const TICKET_SECONDS: u32 = 30;
const CONNECTION_SECONDS: u32 = 900;

#[derive(serde::Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResearchAccess {
    version: u32,
    subject: String,
    service_id: String,
    session: String,
    ticket: String,
    expires_in: u32,
}

pub(crate) struct Binding {
    pub(crate) account: String,
    pub(super) session: Uuid,
    pub(super) route: String,
    pub(super) presence_id: Uuid,
    pub(super) redis: SiteRedis,
    pub(super) generation: String,
}

// Only a ticket for the same account and session supersedes an unspent one.
// The active socket keeps its lease until the replacement actually redeems.
const ISSUE: &str = r#"
redis.call('SET', KEYS[1], ARGV[1], 'EX', ARGV[3])
redis.call('SET', KEYS[2], ARGV[2], 'EX', ARGV[3])
-- A missing claim is neutral. A verified clear also fences tickets still in flight.
if ARGV[5] ~= '1' then return {'skipped', 'unchanged'} end
local writer = redis.pcall('SET', KEYS[4], ARGV[2], 'EX', ARGV[3])
local fence = 'stored'
if writer.err then
    -- An older ticket must not republish a name after a failed writer update.
    local revoked = redis.pcall('DEL', KEYS[4])
    fence = type(revoked) == 'number' and 'write_error_revoked' or 'write_error'
    if fence == 'write_error' then
        -- If the writer key is unavailable for writes, discard only the
        -- optional name on its outstanding same-account ticket in this slot.
        local prior = redis.pcall('GET', KEYS[4])
        if type(prior) == 'string' and #prior == 43 and string.match(prior, '^[%w_-]+$') then
            local target = redis.pcall('GET', string.sub(KEYS[1], 1, -#ARGV[2]-1) .. prior)
            local account = string.match(ARGV[1], '^[^:]+:')
            if account and type(target) == 'string' and string.sub(target, 1, #account) == account then
                local removed = redis.pcall('DEL', string.sub(KEYS[3], 1, -#ARGV[2]-1) .. prior)
                if type(removed) == 'number' then fence = 'write_error_ticket_cleared' end
            end
        end
    end
end
if ARGV[4] == '' then
    local cleared = redis.pcall('DEL', KEYS[5])
    return {fence, type(cleared) == 'number' and 'cleared' or 'clear_error'}
end
local saved = redis.pcall('SET', KEYS[3], ARGV[4], 'EX', ARGV[3])
return {fence, saved.err and 'write_error' or 'stored'}
"#;
const REDEEM: &str = r#"
if redis.call('GET', KEYS[1]) ~= ARGV[1] or redis.call('GET', KEYS[2]) ~= ARGV[2] then return nil end
redis.call('DEL', KEYS[1], KEYS[2])
redis.call('SET', KEYS[3], ARGV[3], 'EX', ARGV[4])
-- Only the winning socket receives this ticket's optional verified name.
local name = redis.pcall('GETDEL', KEYS[7])
local ticket_read, binding, shared = 'hit', 'stored', 'skipped'
if type(name) == 'string' then
    local active = redis.pcall('SET', KEYS[8], name, 'EX', ARGV[4])
    if active.err then binding = 'write_error' end
    local writer = redis.pcall('GET', KEYS[9])
    if writer == ARGV[2] then
        local saved = redis.pcall('SET', KEYS[10], name, 'EX', ARGV[4])
        shared = saved.err and 'write_error' or 'stored'
    else
        shared = type(writer) == 'table' and 'writer_read_error' or 'fenced'
    end
else
    ticket_read = type(name) == 'table' and 'read_error' or 'missing'
    local link = redis.pcall('SET', KEYS[11], ARGV[6], 'EX', ARGV[4])
    binding = link.err and 'link_write_error' or 'fallback_linked'
end
-- Invalidate the old observation before the new socket can subscribe.
-- A broken monitoring key must not invalidate the credential exchange.
local route = ARGV[5]
redis.pcall('HDEL', KEYS[4], route)
redis.pcall('ZREM', KEYS[5], route)
redis.pcall('ZREM', KEYS[6], route)
return {ticket_read, binding, shared}
"#;
const RELEASE: &str = r#"
redis.pcall('DEL', KEYS[2], KEYS[3])
if redis.call('GET', KEYS[1]) == ARGV[1] then return redis.call('DEL', KEYS[1]) end
return 0
"#;

// verus-boundary 331caa41d8551c2255fd740766887ab68b0086b6d608d12e958e8230b5547994 Issue the scoped ticket and log only the two fixed writer and update outcomes from the Redis script.
async fn issue(
    redis: &SiteRedis,
    account: &str,
    session: Uuid,
    name: Option<&str>,
) -> Result<String> {
    let ticket = Uuid::new_v4().to_string();
    let digest = auth::sha256(&ticket);
    let target = format!("{account}:{session}");
    let (writer, action) = redis
        .execute_as::<(String, String)>(
            "session",
            redis::cmd("EVAL")
                .arg(ISSUE)
                .arg(5)
                .arg(redis.dispatch_key("ticket", &digest))
                .arg(redis.dispatch_key("pending", &auth::sha256(&target)))
                .arg(redis.dispatch_key("ticket-name", &digest))
                .arg(redis.dispatch_key("name-writer", account))
                .arg(redis.dispatch_key("account-name", account))
                .arg(target)
                .arg(digest)
                .arg(TICKET_SECONDS)
                .arg(name.unwrap_or_default())
                .arg(u8::from(name.is_some())),
        )
        .await
        .map_err(|_| UNAVAILABLE)?;
    let _scope = summer::tracing::info_span!(parent: None, "name_issue").entered();
    summer::tracing::info!(event = "research_name_issue", writer, action);
    Ok(ticket)
}

/// Issue one short-lived WebSocket credential bound to this account and session.
#[utoipa::path(get, path="/api/v1/research/access", operation_id="getResearchAccess",
    params(("session" = String, Query, description = "Stable lowercase UUIDv4 for this research session")),
    security(("NyxIDProxy"=[])),
    responses((status=200,description="One-use bearer for the private research WebSocket, never put it in a URL",body=ResearchAccess),
    (status=400,description="Exactly one canonical session UUIDv4 is required"),
    (status=401,description="Invalid assertion"),(status=403,description="Individual account required"),
    (status=503,description="Identity or dispatch unavailable")))]
// verus-boundary 4b92450d9dd426895e9f42be551cd33bb1b653619380e350b46016531dca282e Validate the receiver and issue a one-use ticket with the verified optional update.
pub(crate) async fn access(
    State(app): State<App>,
    method: Method,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Result<Json<ResearchAccess>> {
    if method != Method::GET {
        return Err(crate::invalid("invalid_access_request"));
    }
    let session = query
        .as_deref()
        .and_then(|s| s.strip_prefix("session="))
        .and_then(canonical_uuid)
        .ok_or_else(|| crate::invalid("invalid_access_request"))?;
    let (c, name) = auth::research_identity(&app, &headers).await?;
    if !auth_policy::paper_account(true, c["sa"] == true, true) {
        return Err(crate::DENIED);
    }
    let issuer = c["iss"].as_str().ok_or(crate::LOGIN)?;
    let subject = c["sub"].as_str().ok_or(crate::LOGIN)?;
    let service_id = c["nyx_service_id"].as_str().ok_or(crate::LOGIN)?;
    let account = auth::account_key(issuer, subject);
    let redis = app.public_stats.redis().ok_or(UNAVAILABLE)?;
    Ok(Json(ResearchAccess {
        version: 2,
        subject: subject.into(),
        service_id: service_id.into(),
        session: session.to_string(),
        ticket: issue(&redis, &account, session, name.as_deref()).await?,
        expires_in: TICKET_SECONDS,
    }))
}

// verus-boundary 359778e6662fdbdf28589377581ba4abc8938417be18601999a13ed928215942 Decode the exact hyphenated, lowercase RFC 4122 UUIDv4 wire format using the UUID parser.
fn canonical_uuid(value: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(value).ok()?;
    (id.get_version_num() == 4
        && id.get_variant() == uuid::Variant::RFC4122
        && id.to_string() == value)
        .then_some(id)
}

// verus-boundary 709f8824ec084465627b2afd5a170c8437311cfc6b060d956069576f1c65def6 Decode the unique HTTP authorization field and canonical UUIDv4 with the UUID parser.
fn bearer(headers: &HeaderMap) -> Result<&str> {
    let token = identity::one(headers, "authorization")?
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(BAD_TICKET)?;
    canonical_uuid(token).ok_or(BAD_TICKET)?;
    Ok(token)
}

// verus-boundary d4cee03d97aedefbbe0697ca711cb61e336a7a2ef15811b9576c823121da62cf Bind the winning generation and report only the Redis script’s fixed outcomes for the optional name.
async fn redeem(redis: &SiteRedis, ticket: &str) -> Result<Binding> {
    let digest = auth::sha256(ticket);
    let key = redis.dispatch_key("ticket", &digest);
    // The first read discovers the other keys. The script rechecks everything
    // on the same Redis shard before publishing the new connection generation.
    let target = redis
        .execute_as::<Option<String>>("session", redis::cmd("GET").arg(&key))
        .await
        .map_err(|_| UNAVAILABLE)?
        .ok_or(BAD_TICKET)?;
    let (account, session) = target.rsplit_once(':').ok_or(BAD_TICKET)?;
    let session = canonical_uuid(session).ok_or(BAD_TICKET)?;
    let route = auth::sha256(&target);
    // The shared anonymous presence API accepts UUIDv4 identifiers. Scope its
    // internal key to the account as well, even if two clients reuse a UUID.
    let hash = ring::digest::digest(&ring::digest::SHA256, route.as_bytes());
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash.as_ref()[..16]);
    let presence_id = uuid::Builder::from_random_bytes(bytes).into_uuid();
    let generation = Uuid::new_v4().to_string();
    let (ticket_read, binding, shared) = redis
        .execute_as::<Option<(String, String, String)>>(
            "session",
            redis::cmd("EVAL")
                .arg(REDEEM)
                .arg(11)
                .arg(key)
                .arg(redis.dispatch_key("pending", &route))
                .arg(redis.dispatch_key("active", &route))
                .arg(&super::observation::keys(redis)[..])
                .arg(redis.dispatch_key("ticket-name", &digest))
                .arg(redis.dispatch_key("active-name", &generation))
                .arg(redis.dispatch_key("name-writer", account))
                .arg(redis.dispatch_key("account-name", account))
                .arg(redis.dispatch_key("active-account", &generation))
                .arg(&target)
                .arg(digest)
                .arg(&generation)
                .arg(CONNECTION_SECONDS)
                .arg(&route)
                .arg(account),
        )
        .await
        .map_err(|_| UNAVAILABLE)?
        .ok_or(BAD_TICKET)?;
    let _scope = summer::tracing::info_span!(parent: None, "name_redeem").entered();
    summer::tracing::info!(event = "research_name_redeem", ticket_read, binding, shared);
    Ok(Binding {
        account: account.to_owned(),
        session,
        route,
        presence_id,
        redis: redis.clone(),
        generation,
    })
}

// verus-boundary 6a5087ac6b910f921270d202d4885f6bdb09686c80f68b5426fca515da7a8226 Pass an authenticated binding from the Redis redemption operation to the Axum WebSocket upgrade.
pub(crate) async fn upgrade(
    State(app): State<App>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Result<Response> {
    if query.is_some() {
        return Err(crate::invalid("invalid_query"));
    }
    let ticket = bearer(&headers)?;
    let redis = app.public_stats.redis().ok_or(UNAVAILABLE)?;
    let binding = redeem(&redis, ticket).await?;
    super::open_research(app, upgrade, binding)
}

impl Binding {
    // verus-boundary c89455bc7368d692caba05f52508078c4658cead0eb7948a7f666a367bb4ba46 Read the active Redis generation, distinguishing missing evidence from a verified takeover.
    pub(crate) async fn valid(&self) -> Option<bool> {
        let key = self.redis.dispatch_key("active", &self.route);
        self.redis
            .execute_as::<Option<String>>("session", redis::cmd("GET").arg(key))
            .await
            .ok()
            .flatten()
            .map(|current| current == self.generation)
    }

    // verus-boundary 5e3d37dda9dc506939e14e1d51cabc092fcb32017545bccb97e975f2d2fe3288 Delete the generation-specific references and conditionally release the Redis owner.
    pub(crate) async fn release(&self) {
        let _ = self
            .redis
            .execute_as::<()>(
                "session",
                redis::cmd("EVAL")
                    .arg(RELEASE)
                    .arg(3)
                    .arg(self.redis.dispatch_key("active", &self.route))
                    .arg(self.redis.dispatch_key("active-name", &self.generation))
                    .arg(self.redis.dispatch_key("active-account", &self.generation))
                    .arg(&self.generation),
            )
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL and TEST_MONGODB_URI"]
    async fn monitor_pages_preserve_active_totals_and_survive_observation_failure() {
        use super::super::{history, ledger, monitor, observation};
        use crate::auth::tests::{defaults, mongo_fixture};
        use futures_util::TryStreamExt;
        use mongodb::bson::{doc, DateTime};
        use serde_json::json;
        use std::time::Instant;
        let (mut env, db) = mongo_fixture().await;
        crate::test_http::public_stats::enable_redis(&mut env);
        let app = crate::Application::new(defaults(), &env).await.unwrap();
        let redis = app.public_stats.redis().unwrap();
        history::prepare(&app).await.unwrap();
        ledger::prepare(&app).await.unwrap();
        crate::papers::collection(&app).await.unwrap();
        app.public_problems
            .evidence_collection(&app.store)
            .await
            .unwrap();
        let tasks = vec![String::from("proof")];
        let start = Instant::now();
        for i in 0..100 {
            let account = auth::account_key("issuer", &format!("user-{i}"));
            let binding = redeem(
                &redis,
                &issue(&redis, &account, Uuid::new_v4(), None).await.unwrap(),
            )
            .await
            .unwrap();
            let choice = ledger::Candidate {
                task: "proof".into(),
                id: format!("p{i}"),
                event_id: format!("proof:p{i}"),
            };
            let delivery = ledger::offer(&app, &account, &[choice])
                .await
                .unwrap()
                .unwrap();
            observation::Tracker::new()
                .write(&binding, &tasks, Some(&delivery), "decision")
                .await;
        }
        println!(
            "100 sequential bindings, offers and observations: {:?}",
            start.elapsed()
        );
        let sample = |page| {
            monitor::sample(
                &app,
                "admin".into(),
                serde_json::from_value(json!({"page":page})).unwrap(),
                async { Ok(json!({})) },
            )
        };
        let mut aliases = std::collections::HashSet::new();
        for page in [1, 5] {
            let start = Instant::now();
            let data = serde_json::to_value(sample(page).await.unwrap()).unwrap();
            println!(
                "monitor page {page}: {:?}, {} bytes",
                start.elapsed(),
                data.to_string().len()
            );
            assert_eq!(data["subscriptions"]["total"], 100);
            assert_eq!(data["deliveries"]["proof"]["offered"], 100);
            assert_eq!(
                data["history"]["tasks"][3]["offered"],
                json!({"events":100,"accounts":100})
            );
            let rows = data["subscriptions"]["rows"].as_array().unwrap();
            assert_eq!(rows.len(), 20);
            for row in rows {
                assert!(aliases.insert(row["alias"].as_str().unwrap().to_owned()));
            }
        }
        let rows = app.store.durable_collection(ledger::COLLECTION);
        let bytes = rows.aggregate([doc!{"$group":{"_id":null,"extra":{"$sum":{"$subtract":[
            {"$bsonSize":"$$ROOT"},{"$bsonSize":{"$unsetField":{"field":"dispatchEvents","input":"$$ROOT"}}}
        ]}}}}]).await.unwrap().try_next().await.unwrap().unwrap();
        println!("100 offers, incremental BSON bytes: {bytes}");
        for filter in [
            doc! {"dispatchEvents.at":{"$gte":DateTime::from_millis(DateTime::now().timestamp_millis() - 93_600_000)}},
            doc! {"delivery.state":{"$in":["offered","received","accepted"]}},
        ] {
            let plan = db.run_command(doc!{"explain":{"find":ledger::COLLECTION,"filter":filter},"verbosity":"executionStats"}).await.unwrap();
            let stats = plan.get_document("executionStats").unwrap();
            println!(
                "monitor index scan {}, documents {}, keys {}",
                stats.to_string().contains("IXSCAN"),
                stats.get_i32("totalDocsExamined").unwrap(),
                stats.get_i32("totalKeysExamined").unwrap()
            );
        }
        let first = auth::account_key("issuer", "user-0");
        let before = ledger::current(&app, &ledger::test_route(&first))
            .await
            .unwrap()
            .unwrap();
        let extra = redeem(
            &redis,
            &issue(&redis, &first, Uuid::new_v4(), None).await.unwrap(),
        )
        .await
        .unwrap();
        let route = ledger::Route {
            account: first.clone(),
            session: extra.route.clone(),
            generation: extra.generation.clone(),
        };
        ledger::bind(&app, &route).await.unwrap();
        let choice = ledger::Candidate {
            task: "proof".into(),
            id: "sibling".into(),
            event_id: "proof:sibling".into(),
        };
        let work = ledger::fenced_offer(&app, &route, &[choice], DateTime::MAX)
            .await
            .unwrap()
            .unwrap();
        observation::Tracker::new()
            .write(&extra, &tasks, Some(&work), "decision")
            .await;
        let with_sibling = serde_json::to_value(sample(1).await.unwrap()).unwrap();
        assert_eq!(with_sibling["subscriptions"]["total"], 101);
        assert_eq!(with_sibling["deliveries"]["proof"]["offered"], 101);
        assert_eq!(
            with_sibling["history"]["tasks"][3]["offered"],
            json!({"events":101,"accounts":100})
        );
        let key = &observation::keys(&redis)[0];
        redis
            .execute::<String>(redis::cmd("SET").arg(key).arg("invalid").arg("EX").arg(60))
            .await
            .unwrap();
        let partial = serde_json::to_value(sample(1).await.unwrap()).unwrap();
        assert!(partial["subscriptions"].is_null());
        assert_eq!(partial["deliveries"]["proof"]["offered"], 101);
        assert_eq!(
            ledger::offer(&app, &first, &[]).await.unwrap(),
            Some(before)
        );
        db.drop().await.unwrap();
    }

    async fn age_heartbeat(redis: &SiteRedis, route: &str) {
        const LOST: &str = r#"
            local row = cjson.decode(redis.call('HGET',KEYS[1],ARGV[1]))
            row[4] = row[4] - 120000
            redis.call('HSET',KEYS[1],ARGV[1],cjson.encode(row))
            redis.call('ZADD',KEYS[3],'XX',row[4],ARGV[1])
            return 1
        "#;
        redis
            .execute::<bool>(
                redis::cmd("EVAL")
                    .arg(LOST)
                    .arg(3)
                    .arg(&super::super::observation::keys(redis)[..])
                    .arg(route),
            )
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL and TEST_MONGODB_URI"]
    async fn confirmed_loss_changes_ranking_but_reconnect_keeps_original_delivery() {
        use super::super::{
            ledger::{offer, Candidate},
            observation::{inactive_deliveries, Tracker},
        };
        use crate::auth::tests::{defaults, mongo_fixture};
        let (mut env, db) = mongo_fixture().await;
        crate::test_http::public_stats::enable_redis(&mut env);
        let app = crate::Application::new(defaults(), &env).await.unwrap();
        let redis = app.public_stats.redis().unwrap();
        let account = auth::account_key("issuer", "first");
        let session = Uuid::new_v4();
        let binding = redeem(
            &redis,
            &issue(&redis, &account, session, None).await.unwrap(),
        )
        .await
        .unwrap();
        let candidates = ["a", "b"].map(|id| Candidate {
            task: "proof".into(),
            id: id.into(),
            event_id: format!("proof:{id}"),
        });
        let original = offer(&app, &account, &candidates).await.unwrap().unwrap();
        let tracker = Tracker::new();
        let tasks = vec!["proof".to_string()];
        tracker
            .write(&binding, &tasks, Some(&original), "decision")
            .await;
        tracker
            .write(&binding, &tasks, Some(&original), "pong")
            .await;
        assert_eq!(original.candidate.id, "a");
        assert!(inactive_deliveries(&app).await.is_empty());
        assert_eq!(
            offer(&app, "second", &candidates)
                .await
                .unwrap()
                .unwrap()
                .candidate
                .id,
            "b"
        );
        tracker
            .write(&binding, &tasks, Some(&original), "timed_out")
            .await;
        age_heartbeat(&redis, &binding.route).await;
        assert_eq!(
            inactive_deliveries(&app).await,
            vec![original.delivery_id.clone()]
        );
        // With the original loss, [b,a] chooses a despite b appearing first.
        let reversed = [candidates[1].clone(), candidates[0].clone()];
        let other = offer(&app, "third", &reversed).await.unwrap().unwrap();
        assert_eq!(other.candidate.id, "a");
        assert_ne!(other.delivery_id, original.delivery_id);
        let replacement = redeem(
            &redis,
            &issue(&redis, &account, session, None).await.unwrap(),
        )
        .await
        .unwrap();
        assert!(inactive_deliveries(&app).await.is_empty());
        assert_eq!(
            offer(&app, &account, &candidates).await.unwrap().unwrap(),
            original
        );
        assert_eq!(
            offer(&app, "fourth", &candidates)
                .await
                .unwrap()
                .unwrap()
                .candidate
                .id,
            "b"
        );
        replacement.release().await;
        db.drop().await.unwrap();
    }

    #[test]
    fn only_one_canonical_bearer_is_accepted() {
        let ticket = Uuid::new_v4().to_string();
        let mut h = HeaderMap::new();
        assert!(bearer(&h).is_err());
        for invalid in [
            ticket.clone(),
            format!("Bearer {}", ticket.replace('-', "")),
            "Bearer 00000000-0000-0000-0000-000000000000".into(),
            "Bearer user-id".into(),
        ] {
            h.insert("authorization", invalid.parse().unwrap());
            assert!(bearer(&h).is_err());
        }
        let value = format!("Bearer {ticket}");
        h.insert("authorization", value.parse().unwrap());
        assert_eq!(bearer(&h).unwrap(), ticket);
        h.append("authorization", value.parse().unwrap());
        assert!(bearer(&h).is_err());
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn redis_observation_only_releases_confirmed_lost_delivery_for_current_generation() {
        use super::super::{
            ledger::{Candidate, Delivery},
            observation::{read, Tracker},
        };
        let db = Uuid::new_v4().to_string();
        let url = std::env::var("TEST_REDIS_URL").unwrap();
        let ca = std::env::var("TEST_REDIS_CA_FILE").ok();
        let a = SiteRedis::new(&url, &db, ca.as_deref()).unwrap();
        let b = SiteRedis::new(&url, &db, ca.as_deref()).unwrap();
        let account = auth::account_key("issuer", "subscriber");
        let session = Uuid::new_v4();
        let binding = redeem(&b, &issue(&a, &account, session, None).await.unwrap())
            .await
            .unwrap();
        let mut tracker = Tracker::new();
        tracker.reason = "ineligible";
        let tasks = vec!["review".to_string(), "proof".to_string()];
        tracker.write(&binding, &tasks, None, "decision").await;
        let row = read(&a, "all").await.unwrap().pop().unwrap().0;
        assert_eq!(row.tasks, tasks);
        assert_eq!(row.state, "waiting");
        assert_eq!(row.reason, "ineligible");
        assert_eq!(row.heartbeat_at, None);
        let mut delivery = Delivery {
            delivery_id: Uuid::new_v4().to_string(),
            candidate: Candidate {
                task: "proof".into(),
                id: "a".into(),
                event_id: "proof:a".into(),
            },
            expires_at: crate::identity::now() as i64 + 7200,
            state: "accepted".into(),
        };
        tracker
            .write(&binding, &tasks, Some(&delivery), "decision")
            .await;
        tracker
            .write(&binding, &tasks, Some(&delivery), "pong")
            .await;
        let row = read(&a, "all").await.unwrap().pop().unwrap().0;
        assert!(row.heartbeat_at.is_some());
        assert_eq!(row.state, "accepted");
        for secret in [
            &account,
            &binding.generation,
            &binding.route,
            &session.to_string(),
            &delivery.delivery_id,
        ] {
            assert!(!serde_json::to_string(&row).unwrap().contains(secret));
        }
        tracker
            .write(&binding, &tasks, Some(&delivery), "timed_out")
            .await;
        // Move just the verified heartbeat back with the same Redis clock.
        age_heartbeat(&a, &binding.route).await;
        let row = read(&a, "inactive").await.unwrap().pop().unwrap();
        assert_eq!(row.0.reason, "released");
        assert_eq!(row.1.as_ref(), Some(&delivery.delivery_id));
        delivery.delivery_id = Uuid::new_v4().to_string();
        tracker
            .write(&binding, &tasks, Some(&delivery), "decision")
            .await;
        assert!(read(&a, "inactive").await.unwrap().is_empty());
        tracker
            .write(&binding, &tasks, Some(&delivery), "disconnected")
            .await;
        assert_eq!(read(&a, "all").await.unwrap()[0].0.reason, "disconnected");
        let successor = redeem(&a, &issue(&b, &account, session, None).await.unwrap())
            .await
            .unwrap();
        tracker
            .write(&binding, &tasks, Some(&delivery), "pong")
            .await;
        assert!(read(&b, "all").await.unwrap().is_empty());
        tracker
            .write(&successor, &tasks, Some(&delivery), "decision")
            .await;
        tracker
            .write(&binding, &tasks, Some(&delivery), "pong")
            .await;
        binding.release().await;
        let latest = read(&b, "all").await.unwrap().pop().unwrap();
        assert_eq!(latest.0.state, "accepted");
        assert_eq!(latest.0.heartbeat_at, None);
        assert_eq!(latest.1, None);
        successor.release().await;
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn name_diagnostics_distinguish_optional_failures_without_exposing_credentials() {
        use serde_json::json;
        let url = std::env::var("TEST_REDIS_URL").unwrap();
        let ca = std::env::var("TEST_REDIS_CA_FILE").ok();
        let redis = SiteRedis::new(&url, &Uuid::new_v4().to_string(), ca.as_deref()).unwrap();
        let account = auth::account_key("issuer", "private-subject");
        let session = Uuid::new_v4();
        let ((), records) = crate::logging::tests::capture(async {
            let _span = summer::tracing::info_span!("outer", subject = "private-subject").entered();
            let ticket = issue(&redis, &account, session, Some("private-name"))
                .await
                .unwrap();
            let key = redis.dispatch_key("ticket-name", &auth::sha256(&ticket));
            redis
                .execute::<()>(redis::cmd("DEL").arg(&key))
                .await
                .unwrap();
            redis
                .execute::<()>(redis::cmd("HSET").arg(key).arg("private").arg("value"))
                .await
                .unwrap();
            let bound = redeem(&redis, &ticket).await.unwrap();
            assert_eq!(bound.valid().await, Some(true));
            assert!(redeem(&redis, &ticket).await.is_err());
            let ticket = issue(&redis, &account, session, None).await.unwrap();
            redeem(&redis, &ticket).await.unwrap();
            let named = issue(&redis, &account, session, Some("private-name"))
                .await
                .unwrap();
            let clear = issue(&redis, &account, Uuid::new_v4(), Some(""))
                .await
                .unwrap();
            redeem(&redis, &named).await.unwrap();
            redeem(&redis, &clear).await.unwrap();
            let last = issue(&redis, &account, session, Some("private-name"))
                .await
                .unwrap();
            redeem(&redis, &last).await.unwrap();
        })
        .await;
        for record in &records {
            if matches!(
                record["fields"]["event"].as_str(),
                Some("research_name_issue" | "research_name_redeem")
            ) {
                let json = record.to_string();
                assert!(!json.contains("private-subject"));
                assert!(!json.contains(&account));
                assert!(!json.contains("private-name"));
            }
        }
        let fields: Vec<_> = records
            .iter()
            .map(|r| &r["fields"])
            .filter(|f| f["event"] == "research_name_issue" || f["event"] == "research_name_redeem")
            .collect();
        let issued = |writer: &str, action: &str| {
            json!({
                "event":"research_name_issue","writer":writer,"action":action
            })
        };
        let redeemed = |ticket_read: &str, binding: &str, shared: &str| {
            json!({
                "event":"research_name_redeem","ticket_read":ticket_read,"binding":binding,"shared":shared
            })
        };
        assert_eq!(
            json!(fields),
            json!([
                issued("stored", "stored"),
                redeemed("read_error", "fallback_linked", "skipped"),
                issued("skipped", "unchanged"),
                redeemed("missing", "fallback_linked", "skipped"),
                issued("stored", "stored"),
                issued("stored", "cleared"),
                redeemed("hit", "stored", "fenced"),
                redeemed("missing", "fallback_linked", "skipped"),
                issued("stored", "stored"),
                redeemed("hit", "stored", "stored")
            ])
        );
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn concurrent_ticket_replays_emit_one_private_name_result_per_winner() {
        use std::time::Instant;
        let url = std::env::var("TEST_REDIS_URL").unwrap();
        let ca = std::env::var("TEST_REDIS_CA_FILE").ok();
        let site = SiteRedis::new(&url, &Uuid::new_v4().to_string(), ca.as_deref()).unwrap();
        let redis = &site;
        let session = Uuid::new_v4();
        let started = Instant::now();
        let ((), records) = crate::logging::tests::capture(async {
            for _ in 0..8 {
                futures_util::future::join_all((0..32).map(|i| async move {
                    let name = format!("private-name-{i}");
                    let account = auth::account_key("issuer", &name);
                    let ticket = issue(redis, &account, session, Some(&name)).await.unwrap();
                    let (x, y) = tokio::join!(redeem(redis, &ticket), redeem(redis, &ticket));
                    let winner = match (x, y) {
                        (Ok(winner), Err(err)) | (Err(err), Ok(winner))
                            if err.0 == StatusCode::UNAUTHORIZED =>
                        {
                            winner
                        }
                        _ => panic!("expected one winning binding and one rejected replay"),
                    };
                    assert_eq!(winner.account, account);
                    let key = redis.dispatch_key("active-name", &winner.generation);
                    assert_eq!(
                        redis
                            .execute::<String>(redis::cmd("GET").arg(key))
                            .await
                            .unwrap(),
                        name
                    );
                }))
                .await;
            }
        })
        .await;
        let elapsed = started.elapsed();
        for event in ["research_name_issue", "research_name_redeem"] {
            let events: Vec<_> = records
                .iter()
                .filter(|v| v["fields"]["event"] == event)
                .collect();
            assert_eq!(events.len(), 256);
            let json = serde_json::to_string(&events).unwrap();
            assert!(!json.contains("private-name-"));
            assert!(!json.contains(&session.to_string()));
            eprintln!("{event} 256 events, {} JSON bytes", json.len());
        }
        eprintln!("8 batches of 32 ticket races plus readback: {elapsed:?}");
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn research_names_follow_verified_accounts_across_live_sessions() {
        use crate::stats_redis::{ResearchLease, ResearchOwner};
        let url = std::env::var("TEST_REDIS_URL").unwrap();
        let ca = std::env::var("TEST_REDIS_CA_FILE").ok();
        let database = Uuid::new_v4().to_string();
        let replica = |site: &str| SiteRedis::new(&url, site, ca.as_deref()).unwrap();
        let a = replica(&database);
        let b = replica(&database);
        let other = replica(&format!("{database}-other"));
        let alice = auth::account_key("issuer", "alice");
        let session = Uuid::new_v4();
        async fn online(redis: &SiteRedis, account: &str, session: Uuid) -> Binding {
            let ticket = issue(redis, account, session, None).await.unwrap();
            let binding = redeem(redis, &ticket).await.unwrap();
            let owner = ResearchOwner::new(&binding.route, &binding.generation, session, account);
            assert!(redis
                .research_lease(
                    binding.presence_id,
                    &owner,
                    ResearchLease::Register,
                    false,
                    "gpt"
                )
                .await
                .unwrap());
            binding
        }
        async fn name(redis: &SiteRedis, session: Uuid) -> Option<String> {
            redis
                .admin_research_presence(0, 20)
                .await
                .unwrap()
                .2
                .into_iter()
                .find(|row| row.0 == session.to_string())
                .unwrap()
                .4
        }
        let live = online(&a, &alice, session).await;
        let _elsewhere = online(&other, &alice, session).await;
        let mut tracker = super::super::observation::Tracker::new();
        let tasks = ["review".to_owned()];
        tracker.client_version = Some("0.10.3".to_owned());
        tracker.write(&live, &tasks, None, "decision").await;
        assert_eq!(
            b.admin_research_presence(0, 20).await.unwrap().2[0]
                .5
                .as_deref(),
            Some("0.10.3")
        );
        assert_eq!(
            other.admin_research_presence(0, 20).await.unwrap().2[0].5,
            None
        );
        tracker.client_version = None;
        tracker.write(&live, &tasks, None, "decision").await;
        assert_eq!(b.admin_research_presence(0, 20).await.unwrap().2[0].5, None);
        tracker.client_version = Some("0.10.4".into());
        tracker.write(&live, &tasks, None, "decision").await;
        let _replacement = online(&b, &alice, session).await;
        tracker.write(&live, &tasks, None, "pong").await;
        assert_eq!(a.admin_research_presence(0, 20).await.unwrap().2[0].5, None);
        let bob = online(&b, &auth::account_key("issuer", "bob"), Uuid::new_v4()).await;
        let foreign = online(&a, &auth::account_key("other", "alice"), Uuid::new_v4()).await;
        let ticket = issue(&a, &alice, Uuid::new_v4(), Some("Alice"))
            .await
            .unwrap();
        assert_eq!(name(&b, session).await, None);
        let named = redeem(&b, &ticket).await.unwrap();
        assert_eq!(name(&a, session).await.as_deref(), Some("Alice"));
        assert_eq!(name(&b, bob.session).await, None);
        assert_eq!(name(&b, foreign.session).await, None);
        assert_eq!(name(&other, session).await, None);
        named.release().await;
        let reconnected = online(&b, &alice, Uuid::new_v4()).await;
        assert_eq!(
            name(&a, reconnected.session).await.as_deref(),
            Some("Alice")
        );
        let key = a.dispatch_key("account-name", &alice);
        let deadline = || async {
            a.execute::<i64>(redis::cmd("PEXPIRETIME").arg(&key))
                .await
                .unwrap()
        };
        let expiry = deadline().await;
        assert!(expiry > 0);
        assert_eq!(name(&b, session).await.as_deref(), Some("Alice"));
        assert_eq!(deadline().await, expiry);
        let older = issue(&a, &alice, Uuid::new_v4(), Some("Older"))
            .await
            .unwrap();
        let newer = issue(&b, &alice, Uuid::new_v4(), Some("New"))
            .await
            .unwrap();
        redeem(&a, &newer).await.unwrap();
        redeem(&b, &older).await.unwrap();
        assert_eq!(name(&b, session).await.as_deref(), Some("New"));
        let same_name = issue(&b, &bob.account, Uuid::new_v4(), Some("New"))
            .await
            .unwrap();
        redeem(&a, &same_name).await.unwrap();
        let delayed = issue(&b, &alice, Uuid::new_v4(), Some("Delayed"))
            .await
            .unwrap();
        let clear = issue(&a, &alice, Uuid::new_v4(), Some("")).await.unwrap();
        redeem(&a, &clear).await.unwrap();
        redeem(&b, &delayed).await.unwrap();
        assert_eq!(name(&b, session).await, None);
        assert_eq!(name(&b, bob.session).await.as_deref(), Some("New"));
        // Deny individual optional operations without requiring ACL privileges.
        for (denial, expected, expected_clear) in [
            ("set", "write_error_revoked", "cleared"),
            ("writer", "write_error_ticket_cleared", "cleared"),
            ("clear", "stored", "clear_error"),
        ] {
            let late = issue(&b, &alice, Uuid::new_v4(), Some("Late"))
                .await
                .unwrap();
            let denied = r#"
local driver = redis
local redis = {call = driver.call, pcall = function(command, key, ...)
    if (ARGV[6] == 'set' and command == 'SET' and key == KEYS[4]) or
       (ARGV[6] == 'writer' and command ~= 'GET' and key == KEYS[4]) or
       (ARGV[6] == 'clear' and command == 'DEL' and key == KEYS[5]) then
        return {err = 'test denial'}
    end
    return driver.pcall(command, key, ...)
end}
"#;
            let result = a
                .execute::<(String, String)>(
                    redis::cmd("EVAL")
                        .arg(format!("{denied}{ISSUE}"))
                        .arg(5)
                        .arg(a.dispatch_key("ticket", "test"))
                        .arg(a.dispatch_key("pending", "test"))
                        .arg(a.dispatch_key("ticket-name", "test"))
                        .arg(a.dispatch_key("name-writer", &alice))
                        .arg(&key)
                        .arg(format!("{alice}:{session}"))
                        .arg("test")
                        .arg(TICKET_SECONDS)
                        .arg("")
                        .arg(1)
                        .arg(denial),
                )
                .await
                .unwrap();
            redeem(&b, &late).await.unwrap();
            assert_eq!(name(&a, session).await, None);
            assert_eq!(result, (expected.into(), expected_clear.into()));
        }
        a.execute::<()>(redis::cmd("HSET").arg(&key).arg("bad").arg("type"))
            .await
            .unwrap();
        assert_eq!(name(&b, session).await, None);
        let restored = issue(&b, &alice, Uuid::new_v4(), Some("Restored"))
            .await
            .unwrap();
        redeem(&a, &restored).await.unwrap();
        assert_eq!(name(&b, session).await.as_deref(), Some("Restored"));
        a.execute::<()>(redis::cmd("PEXPIREAT").arg(&key).arg(1))
            .await
            .unwrap();
        assert_eq!(name(&b, session).await, None);
        assert_eq!(a.research_presence().await.unwrap().online, 4);
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn tickets_are_single_use_and_takeover_fences_stale_connections() {
        let url = std::env::var("TEST_REDIS_URL").unwrap();
        let ca = std::env::var("TEST_REDIS_CA_FILE").ok();
        let database = Uuid::new_v4().to_string();
        let replica = |name: &str| SiteRedis::new(&url, name, ca.as_deref()).unwrap();
        let a = replica(&database);
        let b = replica(&database);
        let other = replica(&format!("{database}-other"));
        let alice = auth::account_key("issuer", "alice");
        let bob = auth::account_key("issuer", "bob");
        let session = Uuid::new_v4();
        let stale = issue(&a, &alice, session, Some("Superseded"))
            .await
            .unwrap();
        let ticket = issue(&a, &alice, session, Some("First")).await.unwrap();
        let sibling_ticket = issue(&b, &alice, Uuid::new_v4(), None).await.unwrap();
        assert!(redeem(&b, &stale).await.is_err());
        assert!(redeem(&other, &ticket).await.is_err());
        let (left, right) = tokio::join!(redeem(&a, &ticket), redeem(&b, &ticket));
        assert_ne!(left.is_ok(), right.is_ok());
        let old = left.or(right).unwrap();
        let read_name = |binding: &Binding| {
            let key = b.dispatch_key("active-name", &binding.generation);
            let reader = &b;
            async move {
                reader
                    .execute::<Option<String>>(redis::cmd("GET").arg(key))
                    .await
                    .unwrap()
            }
        };
        assert_eq!(read_name(&old).await.as_deref(), Some("First"));
        assert!(!a
            .execute::<bool>(
                redis::cmd("EXISTS").arg(a.dispatch_key("ticket-name", &auth::sha256(&ticket)))
            )
            .await
            .unwrap());
        assert_eq!(old.account, alice);
        assert_eq!(old.valid().await, Some(true));
        assert_eq!(old.session, session);
        let sibling = redeem(&b, &sibling_ticket).await.unwrap();
        assert_ne!(sibling.route, old.route);
        assert_ne!(sibling.presence_id, old.presence_id);
        use super::super::observation::{read, Tracker};
        let tracker = Tracker::new();
        let proof = vec!["proof".to_owned()];
        let review = vec!["review".to_owned()];
        tracker.write(&old, &proof, None, "decision").await;
        Tracker::new().write(&sibling, &review, None, "pong").await;
        let rows = read(&b, "all").await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_ne!(rows[0].0.alias, rows[1].0.alias);
        let different = redeem(&a, &issue(&b, &bob, session, None).await.unwrap())
            .await
            .unwrap();
        assert_eq!(different.account, bob);
        assert_ne!(different.route, old.route);
        assert_ne!(different.presence_id, old.presence_id);
        let next = issue(&b, &alice, session, Some("Updated")).await.unwrap();
        assert_eq!(old.valid().await, Some(true));
        let active = redeem(&a, &next).await.unwrap();
        assert_eq!(active.route, old.route);
        assert_eq!(active.presence_id, old.presence_id);
        assert_ne!(active.generation, old.generation);
        assert_eq!(old.valid().await, Some(false));
        tracker.write(&old, &proof, None, "disconnected").await;
        let rows = read(&a, "all").await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0.tasks, review);
        assert!(rows[0].0.heartbeat_at.is_some());
        old.release().await;
        assert!(read_name(&old).await.is_none());
        assert_eq!(read_name(&active).await.as_deref(), Some("Updated"));
        assert_eq!(active.valid().await, Some(true));
        assert_eq!(different.valid().await, Some(true));
        let timed_out = issue(&b, &alice, session, None).await.unwrap();
        let key = a.dispatch_key("ticket", &auth::sha256(&timed_out));
        let ttl = a
            .execute::<i64>(redis::cmd("PTTL").arg(&key))
            .await
            .unwrap();
        assert!((1..=30_000).contains(&ttl));
        a.execute::<()>(redis::cmd("PEXPIRE").arg(&key).arg(0))
            .await
            .unwrap();
        assert!(redeem(&a, &timed_out).await.is_err());
        active.release().await;
        assert!(read_name(&active).await.is_none());
        assert_eq!(active.valid().await, None);
        assert_eq!(different.valid().await, Some(true));
        assert_eq!(sibling.valid().await, Some(true));
        different.release().await;
        sibling.release().await;
    }
}
