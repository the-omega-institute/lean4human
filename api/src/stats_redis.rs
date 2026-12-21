//! Rebuildable public statistics. One Redis hash holds each published snapshot
//! and its pending work. A second, expiring key fences the active MongoDB reader.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use futures_util::StreamExt;
use redis::{
    aio::{ConnectionManager, ConnectionManagerConfig},
    Client, RedisError, RedisResult,
};
use serde::{Deserialize, Serialize};
use std::{io, time::Duration};
use uuid::Uuid;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(1);
const LEASE: Duration = Duration::from_secs(15);
const MAX_VOTE_IDS: usize = 64;

// Only these labels can become public. Their lowercase names are the wire IDs.
const RESEARCH_FAMILIES: &[&str] = &[
    "GPT",
    "Claude",
    "Gemini",
    "DeepSeek",
    "Qwen",
    "GLM",
    "Kimi",
    "MiniMax",
    "Grok",
    "Llama",
    "Mistral",
    "Codestral",
    "Devstral",
    "Gemma",
    "Phi",
    "Command",
    "Nova",
    "Nemotron",
    "Granite",
    "gpt-oss",
    "Doubao",
    "Seed",
    "ERNIE",
    "Hunyuan",
    "Step",
    "MiMo",
    "Yi",
    "InternLM",
    "Baichuan",
    "Ling",
    "Ring",
    "LongCat",
    "DeepSeekMath",
];

#[derive(Clone, Copy)]
pub(crate) enum ResearchLease {
    Register,
    Renew,
    Release,
}

pub(crate) type OnlineResearchSession = (String, String, bool, i64, Option<String>, Option<String>);

pub(crate) struct ResearchOwner {
    route: String,
    generation: String,
    session: Uuid,
    account_ref: String,
}

impl ResearchOwner {
    // verus-boundary b75041158176ff14c2b17981a5eb60089c07d929ee05bd248236dd65b7e1ff98 Encode the authenticated account with the admin presence SHA-256 domain and keep only its short base64url reference.
    pub(crate) fn new(route: &str, generation: &str, session: Uuid, account: &str) -> Self {
        Self {
            route: route.to_owned(),
            generation: generation.to_owned(),
            session,
            account_ref: crate::auth::sha256(&format!("admin-research-presence/{account}"))[..16]
                .to_owned(),
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResearchPresence {
    pub(crate) online: u64,
    pub(crate) working: u64,
    pub(crate) waiting: u64,
    pub(crate) observed_at: String,
    pub(crate) families_observed_at: String,
    pub(crate) listed_families: &'static [&'static str],
    pub(crate) families: Vec<FamilyCount>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct FamilyCount {
    pub(crate) family: String,
    pub(crate) sessions: u64,
}

// The owner and its admin-only fields expire together. Check the authenticated
// generation in the same script, including delayed first registrations.
const RESEARCH_LEASE: &str = r#"
local session, owner, action, working, family = unpack(ARGV)
local ttl = tonumber(ARGV[#ARGV])
local order = #KEYS - 1
if action == 'release' then
    -- The connection actor releases its dispatch key before its presence.
    local current = redis.call('GET', KEYS[1])
    if not current or string.sub(current, 1, #owner + 1) ~= owner .. ':' then return 0 end
    redis.call('SET', KEYS[1], 'closed:' .. owner, 'PX', ttl)
    for i = 2, order do redis.call('ZREM', KEYS[i], session) end
    return 1
end
if redis.call('GET', KEYS[#KEYS]) ~= owner then return 0 end
if action == 'renew' and redis.call('GET', KEYS[1]) == 'closed:' .. owner then return 0 end
local clock = redis.call('TIME')
local now = tonumber(clock[1]) * 1000 + math.floor(tonumber(clock[2]) / 1000)
local expires = now + ttl
-- Bound the sweep independently of churn. Reads always filter by deadline.
local stale = redis.call('ZRANGEBYSCORE', KEYS[2], '-inf', now, 'LIMIT', 0, 16)
for i = 2, order do
    if #stale > 0 then redis.call('ZREM', KEYS[i], unpack(stale)) end
    if i == order or i == 2 or (i == 3 and working == '1') or (i >= 4 and ARGV[i + 2] == family) then
        redis.call('ZADD', KEYS[i], i == order and 0 or expires, session)
        redis.call('PEXPIRE', KEYS[i], ttl)
    else
        redis.call('ZREM', KEYS[i], session)
    end
end
redis.call('SET', KEYS[1], owner .. ':' .. ARGV[#ARGV - 1] .. ':' .. working, 'PXAT', expires)
return 1
"#;

const RESEARCH_TTL_MS: i64 = 60_000;

// Equal scores give the order index a stable lexicographic rank on renewal.
// Until the bounded sweep catches up, use only live IDs in the same order.
const ADMIN_RESEARCH_PRESENCE: &str = r#"
local offset, limit, ttl = tonumber(ARGV[1]), tonumber(ARGV[2]), tonumber(ARGV[3])
if limit < 1 or limit > 20 then return redis.error_reply('invalid presence page') end
local clock = redis.call('TIME')
local now = tonumber(clock[1]) * 1000 + math.floor(tonumber(clock[2]) / 1000)
local online = redis.call('ZCOUNT', KEYS[1], '(' .. now, '+inf')
local rows = {}
local active, fallback, no_mapping, cache_miss, read_error = 0, 0, 0, 0, 0
local function page()
    return {{now, online, rows}, {active, fallback, no_mapping + cache_miss, read_error, no_mapping, cache_miss}}
end
if offset >= online then return page() end
local ids
if redis.call('ZCARD', KEYS[1]) == online and redis.call('ZCARD', KEYS[3]) == online then
    ids = redis.call('ZRANGE', KEYS[3], offset, offset + limit - 1)
else
    -- Same fallback bound as dispatch observations. Never return a truncated count.
    if online > 8192 then return redis.error_reply('presence limit') end
    ids = redis.call('ZRANGEBYSCORE', KEYS[1], '(' .. now, '+inf', 'LIMIT', 0, 8192)
    table.sort(ids)
    ids = {unpack(ids, offset + 1, math.min(offset + limit, online))}
end
local prefix = string.sub(KEYS[1], 1, -string.len('online') - 1)
for _, id in ipairs(ids) do
    local key = prefix .. id
    local detail = redis.call('GET', key)
    if not detail then return redis.error_reply('missing presence') end
    local owner, session, ref, state = string.match(detail, '^([^:]+):([^:]+):([%w_-]+):([01])$')
    if not session or #ref ~= 16 then return redis.error_reply('invalid presence') end
    local expires = tonumber(redis.call('ZSCORE', KEYS[1], id))
    local working = tonumber(redis.call('ZSCORE', KEYS[2], id))
    if not expires or expires <= now or expires ~= redis.call('PEXPIRETIME', key) or expires > now + ttl
        or (state == '1' and working ~= expires)
        or (state == '0' and working) then return redis.error_reply('inconsistent presence') end
    table.insert(rows, session)
    table.insert(rows, ref)
    table.insert(rows, tonumber(state))
    table.insert(rows, expires - ttl)
    local name = redis.pcall('GET', ARGV[4] .. owner)
    -- GET misses are false. A pcall error is a table and must not trigger fallback.
    if type(name) == 'string' then
        active = active + 1
    elseif not name then
        local account = redis.pcall('GET', ARGV[5] .. owner)
        if not account then
            no_mapping = no_mapping + 1
        elseif type(account) == 'string' and #account == 43 and string.match(account, '^[%w_-]+$') then
            name = redis.pcall('GET', ARGV[6] .. account)
            if type(name) == 'string' then
                fallback = fallback + 1
            elseif not name then
                cache_miss = cache_miss + 1
            else
                read_error = read_error + 1
            end
        else
            read_error = read_error + 1
        end
    else
        read_error = read_error + 1
    end
    table.insert(rows, type(name) == 'string' and name or false)
    local version = redis.pcall('GET', ARGV[7] .. owner)
    table.insert(rows, type(version) == 'string' and version or false)
end
return page()
"#;

// Numbers of online and working sessions are current. Model families use the
// first sample in each UTC minute, keeping exact counts only for groups of five or more.
const RESEARCH_SAMPLE: &str = r#"
local clock = redis.call('TIME')
local now = tonumber(clock[1]) * 1000 + math.floor(tonumber(clock[2]) / 1000)
local function count(i)
    return redis.call('ZCOUNT', KEYS[i], '(' .. now, '+inf')
end
local snapshot = redis.call('GET', KEYS[1])
local families
if snapshot then
    families = cjson.decode(snapshot)
else
    families = {now}
    for i = 4, #KEYS do
        local sessions = count(i)
        if sessions >= 5 then
            table.insert(families, ARGV[i - 3])
            table.insert(families, sessions)
        end
    end
    redis.call('SET', KEYS[1], cjson.encode(families), 'PX', 60000 - now % 60000)
end
local observed = table.remove(families, 1)
local online, working = count(2), count(3)
return {online, working, online - working, now, observed, families}
"#;

pub(crate) use crate::catalog_policy::FeedKind;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum Notice {
    #[serde(skip)]
    Connected,
    Receipts,
    Invalidated(FeedKind),
    Published(FeedKind),
}

impl Notice {
    // verus-boundary be66915a1dc1dbd34bb5974f43b23a9ae02c4ca600f9dd6cdc0dee61b5ffcd47 Encode the fixed Redis notification using its Serde wire representation.
    fn encode(self) -> RedisResult<String> {
        serde_json::to_string(&self).map_err(|_| invalid_reply())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SharedSnapshot {
    pub epoch: String,
    pub revision: u64,
    pub failed_revision: Option<u64>,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub(crate) struct Ticket {
    kind: FeedKind,
    owner: String,
    epoch: String,
    pub previous: Option<SharedSnapshot>,
    pub vote_ids: Option<Vec<String>>,
}

#[derive(Debug)]
pub(crate) enum Claim {
    Current(SharedSnapshot),
    Build(Ticket),
    Busy(Duration, bool),
}

#[derive(Clone)]
pub(crate) struct SiteRedis {
    client: Client,
    commands: ConnectionManager,
    channel: String,
    pub(crate) file_prefix: String,
}

// '*' invalidates the complete view. A bounded JSON array of distinct problem IDs
// allows the hot board to reread just the committed vote totals. The pending marker
// shares a hash with the snapshot so eviction cannot lose just the invalidation.
const INVALIDATE: &str = r#"
local pending = redis.call('HGET', KEYS[1], 'pending')
if pending == '*' then return end
local next_pending = '*'
if ARGV[1] ~= '' and string.len(ARGV[1]) <= tonumber(ARGV[3]) then
    local ids = pending and cjson.decode(pending) or {}
    for _, id in ipairs(ids) do
        if id == ARGV[1] then return end
    end
    if #ids < tonumber(ARGV[2]) then
        table.insert(ids, ARGV[1])
        next_pending = cjson.encode(ids)
    end
end
redis.call('HSET', KEYS[1], 'pending', next_pending)
if not pending then redis.call('PUBLISH', ARGV[4], ARGV[5]) end
"#;

// Elect exactly one recalibration initiator per feed per UTC window. Replica restarts and Redis reconnects use invalidate for immediate recovery.
const CALIBRATE: &str = r#"
local last = redis.call('HGET', KEYS[1], 'window')
if last and tonumber(last) >= tonumber(ARGV[1]) then return 0 end
redis.call('HSET', KEYS[1], 'window', ARGV[1])
if ARGV[2] == '1' then redis.call('HSET', KEYS[1], 'pending', '*') end
redis.call('PUBLISH', ARGV[3], ARGV[4])
return 1
"#;

// 'building' survives an expired lease. Taking over abandoned work always performs
// a full rebuild because the old owner's captured vote IDs are no longer pending.
type ClaimReply = (
    String,
    u64,
    String,
    u64,
    Option<Vec<u8>>,
    Vec<String>,
    Option<u64>,
);

const CLAIM: &str = r#"
local ttl = redis.call('PTTL', KEYS[2])
local failed = redis.call('HGET', KEYS[1], 'failedRevision')
if ttl >= 0 then return {'busy', math.max(ttl,1), '', 0, false, {}, failed or false} end
local values = redis.call('HMGET', KEYS[1], 'epoch', 'revision', 'body', 'pending', 'building')
local epoch, revision, body, pending, building = unpack(values)
if body and epoch and revision and not pending and not building then
    return {'current', 0, epoch, revision, body, {}, failed or false}
end
if not epoch then
    epoch = ARGV[1]
    redis.call('HSET', KEYS[1], 'epoch', epoch)
end
redis.call('SET', KEYS[2], ARGV[1], 'PX', ARGV[2])
redis.call('HSET', KEYS[1], 'building', ARGV[1])
redis.call('HDEL', KEYS[1], 'pending')
if body and revision and pending and pending ~= '*' and not building then
    return {'build', 0, epoch, revision, body, cjson.decode(pending), failed or false}
end
return {'build', 0, epoch, revision or 0, body or false, {}, failed or false}
"#;

// Only a live build can extend its own lease. Keep this independent of pending
// writes so a new batch arriving during a slow read cannot starve it.
const RENEW: &str = r#"
if redis.call('GET', KEYS[2]) ~= ARGV[1] or
   redis.call('HGET', KEYS[1], 'building') ~= ARGV[1] or
   redis.call('HGET', KEYS[1], 'epoch') ~= ARGV[2] then return 0 end
return redis.call('PEXPIRE', KEYS[2], ARGV[3])
"#;

// Keep any new 'pending' batch, including one that arrived while this owner
// awaited MongoDB. Redis serializes the lease check, replacement and notification.
const PUBLISH: &str = r#"
if redis.call('GET', KEYS[2]) ~= ARGV[1] or
   redis.call('HGET', KEYS[1], 'building') ~= ARGV[1] or
   redis.call('HGET', KEYS[1], 'epoch') ~= ARGV[2] then return 0 end
if ARGV[6] ~= '0' then
    local revision = redis.call('HGET', KEYS[1], 'revision') or '0'
    local old = redis.call('HGET', KEYS[1], 'failedRevision')
    redis.call('HSET', KEYS[1], 'failedRevision', revision)
    redis.call('PEXPIRE', KEYS[2], ARGV[6])
    if old ~= revision then redis.call('PUBLISH', ARGV[4], ARGV[5]) end
    return 1
end
redis.call('HINCRBY', KEYS[1], 'revision', 1)
redis.call('HSET', KEYS[1], 'body', ARGV[3])
redis.call('HDEL', KEYS[1], 'building', 'failedRevision')
redis.call('DEL', KEYS[2])
redis.call('PUBLISH', ARGV[4], ARGV[5])
return 1
"#;

// verus-boundary a457419fe3ce4bf32bbc5262bcb85601fcbc84addf209330d826472b7d4ba028 Opens the configured Redis TLS client and builds a bounded, lazy connection manager shared by the site's Redis consumers.
pub(crate) fn redis_connection(
    url: &str,
    ca_file: Option<&str>,
    timeout: Duration,
) -> RedisResult<(Client, ConnectionManager)> {
    let client = match ca_file {
        Some(path) => Client::build_with_tls(
            url,
            redis::TlsCertificates {
                client_tls: None,
                root_cert: Some(std::fs::read(path)?),
            },
        )?,
        None => Client::open(url)?,
    };
    if matches!(
        client.get_connection_info().addr(),
        redis::ConnectionAddr::TcpTls { insecure: true, .. }
    ) {
        return Err((
            redis::ErrorKind::InvalidClientConfig,
            "Redis TLS certificate verification is required",
        )
            .into());
    }
    let config = ConnectionManagerConfig::new()
        .set_connection_timeout(Some(timeout))
        .set_response_timeout(Some(timeout))
        .set_number_of_retries(0);
    let commands = ConnectionManager::new_lazy_with_config(client.clone(), config)?;
    Ok((client, commands))
}

impl SiteRedis {
    // verus-boundary 0475d9a3762c53a7f4e4241c2a1bc1a73c2552ab957e7be248f25751dbf6e819 Construct the namespaced Redis client and connection manager with bounded network deadlines.
    pub(crate) fn new(url: &str, database: &str, ca_file: Option<&str>) -> RedisResult<Self> {
        let (client, commands) = redis_connection(url, ca_file, COMMAND_TIMEOUT)?;
        let index = client.get_connection_info().redis_settings().db();
        // Redis logical databases share Pub/Sub. Include both databases in the
        // channel and use a cluster hash tag to keep a feed's two keys together.
        let name = URL_SAFE_NO_PAD.encode(database);
        let channel = format!("lean4human:stats:v1:{{{index}:{name}}}");
        Ok(Self {
            client,
            commands,
            channel,
            file_prefix: format!("lean4human:github:files:v1:{index}:{name}"),
        })
    }

    // verus-boundary f4b7d4a5d4b0a46f0b68cc3a5206bc05efa98db1f2f91a102507abd0bee611d6 Build the feed hash key from the encoded database namespace and fixed feed name.
    fn key(&self, kind: FeedKind) -> String {
        format!("{}:{kind:?}", self.channel)
    }

    // verus-boundary d66ccefe3e85a0a2a40d1fc34c033f1e41a5180a7bc3fa6716f24393379677c3 Encode a private dispatch key in the site's Redis database and cluster hash slot.
    pub(crate) fn dispatch_key(&self, kind: &str, id: &str) -> String {
        format!("{}:dispatch:v2:{kind}:{id}", self.channel)
    }

    // verus-boundary ce71bff8d54b13236f93f3274d3fd72ea9450221b4a974f85770e573b0840728 Samples the existing deployment-wide browser and submission activity key.
    pub(crate) async fn presence(&self, owner: Option<&str>) -> RedisResult<(u64, i64)> {
        self.recent_accounts("presence", owner).await
    }

    // verus-boundary b9ffaab4216adaa2c4eeed105175a14c4790a0b8dc479282cb7e5f9b48417ce6 Samples the independent review-agent activity key.
    pub(crate) async fn review_presence(&self, owner: Option<&str>) -> RedisResult<(u64, i64)> {
        self.recent_accounts("review-agents", owner).await
    }

    // verus-boundary 40c63170820acdbb006ceba93bfb0016bc49ec9dbfcafec8a2760912a376240d Route all per-session and aggregate keys to this deployment's existing Redis hash tag.
    fn research_command(&self, script: &str, suffix: &str, route: Option<&str>) -> redis::Cmd {
        let mut cmd = redis::cmd("EVAL");
        cmd.arg(script)
            .arg(3 + RESEARCH_FAMILIES.len() + if route.is_some() { 2 } else { 0 });
        for key in [suffix, "online", "working"]
            .into_iter()
            .chain(RESEARCH_FAMILIES.iter().copied())
        {
            cmd.arg(format!(
                "{}:research:{}",
                self.channel,
                key.to_ascii_lowercase()
            ));
        }
        if let Some(route) = route {
            cmd.arg(format!("{}:research:order", self.channel))
                .arg(self.dispatch_key("active", route));
        }
        cmd
    }

    // verus-boundary 428caa2742c416539ef5d89587e474d327d03cbe97601659e302181f7778ddcf Encode the socket operation and invoke the atomic Redis owner check and lease update.
    pub(crate) async fn research_lease(
        &self,
        session: Uuid,
        owner: &ResearchOwner,
        action: ResearchLease,
        working: bool,
        family: &str,
    ) -> RedisResult<bool> {
        let session = session.to_string();
        self.execute_as(
            "presence",
            self.research_command(RESEARCH_LEASE, &session, Some(&owner.route))
                .arg(&session)
                .arg(&owner.generation)
                .arg(match action {
                    ResearchLease::Register => "register",
                    ResearchLease::Renew => "renew",
                    ResearchLease::Release => "release",
                })
                .arg(u8::from(working))
                .arg(
                    RESEARCH_FAMILIES
                        .iter()
                        .copied()
                        .find(|label| label.eq_ignore_ascii_case(family.trim()))
                        .unwrap_or(""),
                )
                .arg(RESEARCH_FAMILIES)
                .arg(format!("{}:{}", owner.session, owner.account_ref))
                .arg(RESEARCH_TTL_MS),
        )
        .await
    }

    // verus-boundary 3482d5b7618207007a1c4f74aac4084a2c4175fe4f1be5b04063e12a022806f3 Decode the two Redis-clock samples into public counts and RFC3339 observation times.
    pub(crate) async fn research_presence(&self) -> RedisResult<ResearchPresence> {
        type Sample = (u64, u64, u64, i64, i64, Vec<(String, u64)>);
        let (online, working, waiting, now, sampled, families): Sample = self
            .execute_as(
                "presence",
                self.research_command(RESEARCH_SAMPLE, "families:exact", None)
                    .arg(RESEARCH_FAMILIES),
            )
            .await?;
        let timestamp = |ms| {
            bson::DateTime::from_millis(ms)
                .try_to_rfc3339_string()
                .map_err(|_| invalid_reply())
        };
        Ok(ResearchPresence {
            online,
            working,
            waiting,
            observed_at: timestamp(now)?,
            families_observed_at: timestamp(sampled)?,
            listed_families: RESEARCH_FAMILIES,
            families: families
                .into_iter()
                // A sample cached during rollout can still contain a retired group.
                .filter(|(family, _)| {
                    RESEARCH_FAMILIES
                        .iter()
                        .any(|label| label.eq_ignore_ascii_case(family))
                })
                .map(|(family, sessions)| FamilyCount {
                    family: family.to_ascii_lowercase(),
                    sessions,
                })
                .collect(),
        })
    }

    // verus-boundary aff8df6722833ce46bb10a11fc03551665a51df47877e096c2d1112dc5dff908 Decode a Redis-clock page and its Lua name counters, validate session identifiers and log only the aggregate outcome.
    pub(crate) async fn admin_research_presence(
        &self,
        offset: usize,
        limit: usize,
    ) -> RedisResult<(i64, u64, Vec<OnlineResearchSession>)> {
        type Page = (i64, u64, Vec<OnlineResearchSession>);
        type Counts = (u64, u64, u64, u64, u64, u64);
        let result = self
            .execute_as(
                "presence",
                redis::cmd("EVAL_RO")
                    .arg(ADMIN_RESEARCH_PRESENCE)
                    .arg(3)
                    .arg(format!("{}:research:online", self.channel))
                    .arg(format!("{}:research:working", self.channel))
                    .arg(format!("{}:research:order", self.channel))
                    .arg(offset)
                    .arg(limit)
                    .arg(RESEARCH_TTL_MS)
                    .arg(self.dispatch_key("active-name", ""))
                    .arg(self.dispatch_key("active-account", ""))
                    .arg(self.dispatch_key("account-name", ""))
                    .arg(self.dispatch_key("active-version", "")),
            )
            .await
            .and_then(|(sample, counts): (Page, Counts)| {
                for (session, ..) in &sample.2 {
                    let id = Uuid::parse_str(session).map_err(|_| invalid_reply())?;
                    if id.get_version_num() != 4
                        || id.get_variant() != uuid::Variant::RFC4122
                        || id.to_string() != *session
                    {
                        return Err(invalid_reply());
                    }
                }
                Ok((sample, counts))
            });
        // The JSON formatter also includes the current span for parentless events.
        let _scope = summer::tracing::warn_span!(parent: None, "roster").entered();
        let (sample, (active, fallback, missing, read_error, no_mapping, cache_miss)) = result
            .inspect_err(|_| {
                summer::tracing::warn!(event = "research_name_roster", outcome = "read_failed");
            })?;
        summer::tracing::info!(
            event = "research_name_roster",
            outcome = "ok",
            active,
            fallback,
            missing,
            read_error,
            no_mapping,
            cache_miss
        );
        Ok(sample)
    }

    #[cfg(test)]
    pub(crate) async fn clear_review_presence(&self) {
        self.execute_as::<()>(
            "presence",
            redis::cmd("DEL").arg(format!("{}:review-agents", self.channel)),
        )
        .await
        .unwrap();
    }

    // verus-boundary 08f30d773aa4a42efb7593f21a59e2f4792673ccaa7a14c30d0fb9a3f3991c47 Runs an atomic expiry and distinct-account observation on the deployment-scoped Redis clock.
    async fn recent_accounts(&self, scope: &str, owner: Option<&str>) -> RedisResult<(u64, i64)> {
        const SAMPLE: &str = r#"
local clock = redis.call('TIME')
local now = tonumber(clock[1]) * 1000 + math.floor(tonumber(clock[2]) / 1000)
local window = tonumber(ARGV[1]) * 1000
redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', now - window)
if ARGV[2] then
    redis.call('ZADD', KEYS[1], now, ARGV[2])
    redis.call('PEXPIRE', KEYS[1], window)
end
return {redis.call('ZCARD', KEYS[1]), now}
"#;
        let mut cmd = redis::cmd("EVAL");
        cmd.arg(SAMPLE)
            .arg(1)
            .arg(format!("{}:{scope}", self.channel))
            .arg(crate::presence::WINDOW_SECONDS);
        if let Some(member) = owner {
            cmd.arg(member);
        }
        self.execute_as("presence", &mut cmd).await
    }

    // verus-boundary 4637f90da72b52714402d11473676fed2ebb9af561788a421b397ce49dff3709 Forwards general Redis calls with a fixed operation purpose.
    pub(crate) async fn execute<T: redis::FromRedisValue>(
        &self,
        cmd: &mut redis::Cmd,
    ) -> RedisResult<T> {
        self.execute_as("other", cmd).await
    }

    // verus-boundary b0c5a5b6b9019b96bdf7866a1025fe364dbc9153cf7e12cb94182652029b8933 Run a Redis driver command through the shared connection manager under an outer deadline.
    pub(crate) async fn execute_as<T: redis::FromRedisValue>(
        &self,
        purpose: &'static str,
        cmd: &mut redis::Cmd,
    ) -> RedisResult<T> {
        use summer::tracing::Instrument as _;
        let operation = crate::telemetry::redis_command(cmd);
        let started = std::time::Instant::now();
        let result =
            tokio::time::timeout(COMMAND_TIMEOUT, cmd.query_async(&mut self.commands.clone()))
                .instrument(crate::telemetry::redis_span(operation))
                .await
                .map_err(|_| redis::RedisError::from(io::Error::from(io::ErrorKind::TimedOut)))
                .and_then(|result| result);
        crate::telemetry::redis(operation, purpose, result.is_err(), started.elapsed());
        result
    }

    // verus-boundary 67c4113764763c9f7708fe52cb500e611daf8e359a80c015a203ff5d484d97b0 Signal receipt window changes over the deployment-scoped Redis channel.
    pub(crate) async fn receipts_changed(&self) -> RedisResult<()> {
        self.execute_as::<i64>(
            "coordination",
            redis::cmd("PUBLISH")
                .arg(&self.channel)
                .arg(Notice::Receipts.encode()?),
        )
        .await
        .map(drop)
    }

    // verus-boundary 4ae89f6a28db61af91d342537f5ec6c13ef2d57a7f2051907d930f9d57f31c9f Publish the catalog notification or mark the shared feed dirty according to shared_stats_payload.
    pub(crate) async fn invalidate(&self, kind: FeedKind) -> RedisResult<()> {
        if !crate::catalog_policy::shared_stats_payload(kind) {
            let notice = Notice::Invalidated(kind).encode()?;
            return self
                .execute_as(
                    "coordination",
                    redis::cmd("PUBLISH").arg(&self.channel).arg(notice),
                )
                .await;
        }
        self.invalidate_id(kind, "").await
    }

    // verus-boundary 790ea16afb21d5b09e9e01716b59192d1004d5cc5e85755183bb7914aa480ba0 Use Redis server-side comparison to elect one refresh initiator for this feed and UTC window.
    pub(crate) async fn calibrate(&self, kind: FeedKind, window: i64) -> RedisResult<bool> {
        self.execute_as(
            "coordination",
            redis::cmd("EVAL")
                .arg(CALIBRATE)
                .arg(1)
                .arg(self.key(kind))
                .arg(window)
                .arg(u8::from(crate::catalog_policy::shared_stats_payload(kind)))
                .arg(&self.channel)
                .arg(Notice::Invalidated(kind).encode()?),
        )
        .await
    }

    // verus-boundary 56545a415f2201b80f347c4269b4f2e5b17c5995f37f30ba3eba771ef7d6595e Pass the durable vote identifier to the Redis batch for the hot board.
    pub(crate) async fn invalidate_vote(&self, problem_id: &str) -> RedisResult<()> {
        self.invalidate_id(FeedKind::Hot, problem_id).await
    }

    // verus-boundary 377cd08f859149a425e27229da102d9db7c2a38acaff20b8febaaf04fb5cf5f1 Atomically merge bounded changed IDs in Redis and signal the first dirty transition.
    async fn invalidate_id(&self, kind: FeedKind, id: &str) -> RedisResult<()> {
        self.execute_as(
            "coordination",
            redis::cmd("EVAL")
                .arg(INVALIDATE)
                .arg(1)
                .arg(self.key(kind))
                .arg(id)
                .arg(MAX_VOTE_IDS)
                .arg(crate::problem_ids::MAX_ID_BYTES)
                .arg(&self.channel)
                .arg(Notice::Invalidated(kind).encode()?),
        )
        .await
    }

    // verus-boundary b16c2b6571fda5aa73289157f17854295ca4803b5198013ca8f5286978c12423 Claim the Redis lease and decode its complete snapshot, pending work, or remaining lease duration.
    pub(crate) async fn claim(&self, kind: FeedKind) -> RedisResult<Claim> {
        let key = self.key(kind);
        let owner = Uuid::new_v4().to_string();
        let (status, wait, epoch, revision, bytes, ids, failed_revision): ClaimReply = self
            .execute_as(
                "coordination",
                redis::cmd("EVAL")
                    .arg(CLAIM)
                    .arg(2)
                    .arg(&key)
                    .arg(format!("{key}:lease"))
                    .arg(&owner)
                    .arg(LEASE.as_millis() as u64),
            )
            .await?;
        let previous = bytes.map(|bytes| SharedSnapshot {
            epoch: epoch.clone(),
            revision,
            failed_revision,
            bytes,
        });
        match status.as_str() {
            "busy" => Ok(Claim::Busy(
                Duration::from_millis(wait),
                failed_revision.is_some(),
            )),
            "current" => previous.map(Claim::Current).ok_or_else(invalid_reply),
            "build" => Ok(Claim::Build(Ticket {
                kind,
                owner,
                epoch,
                previous,
                vote_ids: (!ids.is_empty()).then_some(ids),
            })),
            _ => Err(invalid_reply()),
        }
    }

    // verus-boundary be3b631885df5bc0ff3f3d0e15f22ce1a54110372455f593bf1da7c2efd36209 Atomically extend the Redis lease for its matching active owner and epoch.
    pub(crate) async fn renew(&self, ticket: &Ticket) -> RedisResult<bool> {
        let key = self.key(ticket.kind);
        self.execute_as(
            "coordination",
            redis::cmd("EVAL")
                .arg(RENEW)
                .arg(2)
                .arg(&key)
                .arg(format!("{key}:lease"))
                .arg(&ticket.owner)
                .arg(&ticket.epoch)
                .arg(LEASE.as_millis() as u64),
        )
        .await
    }

    // verus-boundary cfb6b5c089ac7342063084c4ebbd87301902fce863d14e49d5c4e9b5790e3d0f Maintain the current lease with a bounded Redis operation until the enclosing source read completes or ownership is lost.
    pub(crate) async fn until_lease_lost(&self, ticket: &Ticket) {
        loop {
            tokio::time::sleep(LEASE / 3).await;
            if !matches!(self.renew(ticket).await, Ok(true)) {
                return;
            }
        }
    }

    // verus-boundary 442af3992f7ea139863ee93ea2832d58169047b8f7a8bd630e1ea7f1cb633e63 Atomically compare the Redis token and epoch before replacing the result, releasing the lease and notifying subscribers.
    pub(crate) async fn publish(&self, ticket: &Ticket, bytes: &[u8]) -> RedisResult<bool> {
        self.finish(ticket, bytes, 0).await
    }

    // verus-boundary 8045d29212c6d1cbbdae17c48d43e150f81109e0d72cba7477ddb6aea0ddfd73 Record a failed MongoDB read for the current owner and retain the lease through the shared retry interval.
    pub(crate) async fn failed(&self, ticket: &Ticket) -> RedisResult<bool> {
        self.finish(ticket, &[], LEASE.as_millis() as u64).await
    }

    // verus-boundary a1c0d288598836b0699cad2026522cf51bafa566b6480a22854146f9b05161d7 Commit a success or failure through the same token and epoch comparison and Redis publication channel.
    async fn finish(&self, ticket: &Ticket, bytes: &[u8], cooldown_ms: u64) -> RedisResult<bool> {
        let key = self.key(ticket.kind);
        self.execute_as(
            "coordination",
            redis::cmd("EVAL")
                .arg(PUBLISH)
                .arg(2)
                .arg(&key)
                .arg(format!("{key}:lease"))
                .arg(&ticket.owner)
                .arg(&ticket.epoch)
                .arg(bytes)
                .arg(&self.channel)
                .arg(Notice::Published(ticket.kind).encode()?)
                .arg(cooldown_ms),
        )
        .await
    }

    // verus-boundary 7fa929c50db7f5c6264670fe8ec40bd9ea75dd7526ee48f5573a2a75a808bfa4 Read the Redis hash fields in one command and validate the snapshot wire shape.
    pub(crate) async fn latest(&self, kind: FeedKind) -> RedisResult<Option<SharedSnapshot>> {
        let (epoch, revision, body, failed_revision): (
            Option<String>,
            Option<u64>,
            Option<Vec<u8>>,
            Option<u64>,
        ) = self
            .execute_as(
                "statistics",
                redis::cmd("HMGET").arg(self.key(kind)).arg(&[
                    "epoch",
                    "revision",
                    "body",
                    "failedRevision",
                ]),
            )
            .await?;
        match (epoch, revision, body) {
            (Some(epoch), Some(revision), Some(bytes)) => Ok(Some(SharedSnapshot {
                epoch,
                revision,
                failed_revision,
                bytes,
            })),
            (_, None, None) => Ok(None),
            _ => Err(invalid_reply()),
        }
    }

    // verus-boundary b9c3a48cb76b47310f945ed4c5ade0b8422e7143995942ca4a46347018d70706 Subscribe to the Redis channel with bounded connection attempts and emit decoded frames and reconnection signals.
    pub(crate) async fn listen(&self, mut notify: impl FnMut(Notice)) {
        let mut backoff = Duration::from_millis(250);
        loop {
            let opening = async {
                let mut sub = self.client.get_async_pubsub().await?;
                sub.subscribe(&self.channel).await?;
                Ok::<_, RedisError>(sub)
            };
            if let Ok(Ok(mut sub)) = tokio::time::timeout(COMMAND_TIMEOUT, opening).await {
                backoff = Duration::from_millis(250);
                notify(Notice::Connected);
                let mut messages = sub.on_message();
                while let Some(message) = messages.next().await {
                    if let Ok(notice) = serde_json::from_slice(message.get_payload_bytes()) {
                        notify(notice);
                    }
                }
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(5));
        }
    }
}

// verus-boundary 0ea3551bbf641ea2f819fcc7c8e8f12ac118ad6022967c1f1ddf3c804b77ef70 Construct the Redis driver error for an incomplete or unsupported wire response.
fn invalid_reply() -> RedisError {
    (
        redis::ErrorKind::UnexpectedReturnType,
        "incomplete shared statistics response",
    )
        .into()
}

#[cfg(test)]
impl SiteRedis {
    pub(crate) async fn fixture_bytes(&self, kind: FeedKind) -> usize {
        self.execute(redis::cmd("MEMORY").arg("USAGE").arg(self.key(kind)))
            .await
            .unwrap()
    }

    pub(crate) async fn clear_fixture(&self, kind: FeedKind) {
        let key = self.key(kind);
        self.execute::<()>(redis::cmd("DEL").arg(&key).arg(format!("{key}:lease")))
            .await
            .unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::stream;
    use std::time::Instant;
    use tokio::sync::mpsc;

    fn replicas() -> (SiteRedis, SiteRedis) {
        let url = std::env::var("TEST_REDIS_URL").expect("isolated Redis");
        let name = Uuid::new_v4().to_string();
        let ca = std::env::var("TEST_REDIS_CA_FILE").ok();
        (
            SiteRedis::new(&url, &name, ca.as_deref()).unwrap(),
            SiteRedis::new(&url, &name, ca.as_deref()).unwrap(),
        )
    }

    async fn ticket(redis: &SiteRedis, kind: FeedKind) -> Ticket {
        let Claim::Build(ticket) = redis.claim(kind).await.unwrap() else {
            panic!("expected sole producer");
        };
        ticket
    }

    async fn activate(redis: &SiteRedis, account: &str, session: Uuid) -> ResearchOwner {
        let owner = ResearchOwner::new(
            &crate::auth::sha256(&format!("{account}:{session}")),
            &Uuid::new_v4().to_string(),
            session,
            account,
        );
        redis
            .execute::<()>(
                redis::cmd("SET")
                    .arg(redis.dispatch_key("active", &owner.route))
                    .arg(&owner.generation)
                    .arg("EX")
                    .arg(90),
            )
            .await
            .unwrap();
        owner
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn research_session_takeover_fences_old_heartbeats_and_disconnects() {
        use ResearchLease::*;
        let (a, b) = replicas();
        let session = Uuid::new_v4();
        let raw = Uuid::new_v4();
        let first = activate(&a, "alice", raw).await;
        let old = |action| a.research_lease(session, &first, action, false, "gpt");
        assert!(old(Register).await.unwrap());
        let second = activate(&b, "alice", raw).await;
        let new = |action, working| b.research_lease(session, &second, action, working, "claude");
        assert!(new(Register, true).await.unwrap());
        assert!(!old(Register).await.unwrap());
        assert!(!old(Renew).await.unwrap());
        assert!(!old(Release).await.unwrap());
        let sample = a.research_presence().await.unwrap();
        assert_eq!((sample.online, sample.working, sample.waiting), (1, 1, 0));
        assert!(sample.families.is_empty());
        let (now, online, rows) = a.admin_research_presence(0, 20).await.unwrap();
        assert_eq!((online, rows.len()), (1, 1));
        let expires: i64 = b
            .execute(
                redis::cmd("ZSCORE")
                    .arg(format!("{}:research:online", b.channel))
                    .arg(session.to_string()),
            )
            .await
            .unwrap();
        assert!(now < expires && now >= expires - 60_000);
        assert_eq!(
            rows[0],
            (
                raw.to_string(),
                first.account_ref.clone(),
                true,
                expires - 60_000,
                None,
                None
            )
        );
        assert!(new(Renew, false).await.unwrap());
        let sample = a.research_presence().await.unwrap();
        assert_eq!((sample.online, sample.working, sample.waiting), (1, 0, 1));
        let (_, _, rows) = a.admin_research_presence(0, 20).await.unwrap();
        assert!(!rows[0].2);
        assert!(new(Release, false).await.unwrap());
        assert!(!new(Renew, false).await.unwrap());
        assert!(!old(Renew).await.unwrap());
        assert_eq!(a.research_presence().await.unwrap().online, 0);
        let (_, online, rows) = a.admin_research_presence(0, 20).await.unwrap();
        assert_eq!((online, rows.len()), (0, 0));
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn research_session_pages_are_stable_across_renewals_and_account_scoped() {
        use ResearchLease::*;
        let (a, b) = replicas();
        let shared = Uuid::new_v4();
        let mut leases = Vec::new();
        for i in 0..21 {
            let session = if i < 2 { shared } else { Uuid::new_v4() };
            let account = if i == 1 { "bob" } else { "alice" };
            let owner = activate(&a, account, session).await;
            let id = Uuid::new_v4();
            assert!(a
                .research_lease(id, &owner, Register, false, "gpt")
                .await
                .unwrap());
            leases.push((id, owner));
        }
        assert_ne!(leases[0].1.account_ref, leases[1].1.account_ref);
        assert_eq!(leases[0].1.account_ref, leases[2].1.account_ref);
        assert_eq!(leases[0].1.account_ref.len(), 16);
        assert_ne!(leases[0].1.account_ref, crate::auth::sha256("alice")[..16]);
        leases.sort_by_key(|(id, _)| *id);
        let (_, count, mut rows) = b.admin_research_presence(0, 20).await.unwrap();
        assert_eq!((count, rows.len()), (21, 20));
        let mut micros = [0; 100];
        for latency in &mut micros {
            let start = Instant::now();
            let (_, total, page) = b.admin_research_presence(0, 20).await.unwrap();
            *latency = start.elapsed().as_micros();
            assert_eq!((total, &page), (21, &rows));
        }
        micros.sort_unstable();
        println!(
            "21 leases, 100 first pages, us p50={} p95={}",
            micros[49], micros[94]
        );
        let (id, first) = &leases[0];
        assert!(a
            .research_lease(*id, first, Renew, true, "gpt")
            .await
            .unwrap());
        let (result, logs) =
            crate::logging::tests::capture(b.admin_research_presence(20, 20)).await;
        let (_, count, last) = result.unwrap();
        assert_eq!((count, last.len()), (21, 1));
        assert_eq!(logs.len(), 1);
        let totals = &logs[0]["fields"];
        let classified: u64 = ["active", "fallback", "missing", "read_error"]
            .iter()
            .map(|key| totals[*key].as_u64().unwrap())
            .sum();
        assert_eq!(classified, last.len() as u64);
        assert_eq!(totals["no_mapping"], 1);
        rows.extend(last);
        for ((session, account, working, ..), (_, owner)) in rows.iter().zip(&leases) {
            assert_eq!(session, &owner.session.to_string());
            assert_eq!(account, &owner.account_ref);
            assert!(!working);
        }
        let (_, count, empty) = b.admin_research_presence(40, 20).await.unwrap();
        assert_eq!((count, empty.len()), (21, 0));
        assert!(b.admin_research_presence(0, 21).await.is_err());
        assert!(b.admin_research_presence(0, 0).await.is_err());
        // A deadline can pass before the next writer gets a chance to sweep.
        a.execute::<()>(
            redis::cmd("ZADD")
                .arg(format!("{}:research:online", a.channel))
                .arg(0)
                .arg(id.to_string()),
        )
        .await
        .unwrap();
        let (_, count, remaining) = b.admin_research_presence(0, 20).await.unwrap();
        assert_eq!(count, 20);
        assert_eq!(remaining, rows[1..]);
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn research_name_roster_logs_only_page_counts_and_distinguishes_failures() {
        use crate::logging::tests::capture;
        use serde_json::json;
        let (a, b) = replicas();
        let mut expected = Vec::new();
        for case in [
            "active",
            "fallback",
            "unmapped",
            "cold",
            "bad-active",
            "bad-map",
            "bad-cache",
            "invalid",
        ] {
            let account = crate::auth::account_key("issuer", case);
            let owner = activate(&a, &account, Uuid::new_v4()).await;
            assert!(a
                .research_lease(
                    Uuid::new_v4(),
                    &owner,
                    ResearchLease::Register,
                    false,
                    "gpt"
                )
                .await
                .unwrap());
            let active = a.dispatch_key("active-name", &owner.generation);
            let mapping = a.dispatch_key("active-account", &owner.generation);
            let cache = a.dispatch_key("account-name", &account);
            if matches!(case, "fallback" | "cold" | "bad-cache") {
                a.execute::<()>(redis::cmd("SET").arg(&mapping).arg(&account))
                    .await
                    .unwrap();
            }
            let name = match case {
                "active" | "fallback" => {
                    let key = if case == "active" { active } else { cache };
                    a.execute::<()>(redis::cmd("SET").arg(key).arg("private"))
                        .await
                        .unwrap();
                    Some("private")
                }
                "unmapped" | "cold" => None,
                "invalid" => {
                    a.execute::<()>(redis::cmd("SET").arg(mapping).arg("invalid"))
                        .await
                        .unwrap();
                    None
                }
                _ => {
                    let key = match case {
                        "bad-active" => active,
                        "bad-map" => mapping,
                        _ => cache,
                    };
                    a.execute::<()>(redis::cmd("HSET").arg(key).arg("bad").arg("type"))
                        .await
                        .unwrap();
                    None
                }
            };
            expected.push((owner.account_ref, name));
        }
        let (result, logs) = capture(async {
            use summer::tracing::Instrument;
            b.admin_research_presence(0, 20)
                .instrument(summer::tracing::info_span!(
                    "request",
                    request_id = "sensitive"
                ))
                .await
        })
        .await;
        let (_, total, rows) = result.unwrap();
        assert_eq!((total, rows.len()), (8, 8));
        for (account, name) in expected {
            assert_eq!(
                rows.iter()
                    .find(|row| row.1 == account)
                    .unwrap()
                    .4
                    .as_deref(),
                name
            );
        }
        assert_eq!(logs.len(), 1);
        assert!(!logs[0].to_string().contains("sensitive"));
        assert_eq!(
            logs[0]["fields"],
            json!({"event":"research_name_roster","outcome":"ok",
            "active":1,"fallback":1,"missing":2,"read_error":4,"no_mapping":1,"cache_miss":1})
        );
        let (empty, logs) = capture(b.admin_research_presence(20, 20)).await;
        assert!(empty.unwrap().2.is_empty());
        assert_eq!(logs.len(), 1);
        assert_eq!(
            logs[0]["fields"],
            json!({"event":"research_name_roster","outcome":"ok",
            "active":0,"fallback":0,"missing":0,"read_error":0,"no_mapping":0,"cache_miss":0})
        );
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn research_session_missing_legacy_and_failed_reads_recover_on_renewal() {
        use ResearchLease::*;
        let (a, b) = replicas();
        let id = Uuid::new_v4();
        let owner = activate(&a, "alice", Uuid::new_v4()).await;
        let write = |action| a.research_lease(id, &owner, action, true, "gpt");
        assert!(write(Register).await.unwrap());
        let key = format!("{}:research:{id}", a.channel);
        // Old deployments stored only an opaque owner UUID.
        a.execute::<()>(
            redis::cmd("SET")
                .arg(&key)
                .arg(&owner.generation)
                .arg("KEEPTTL"),
        )
        .await
        .unwrap();
        assert_eq!(b.research_presence().await.unwrap().online, 1);
        assert!(b.admin_research_presence(0, 20).await.is_err());
        a.execute::<()>(redis::cmd("DEL").arg(&key)).await.unwrap();
        assert!(b.admin_research_presence(0, 20).await.is_err());
        a.execute::<()>(redis::cmd("HSET").arg(&key).arg("unexpected").arg("type"))
            .await
            .unwrap();
        let (failed, logs) = crate::logging::tests::capture(b.admin_research_presence(0, 20)).await;
        assert!(failed.is_err());
        assert_eq!(logs.len(), 1);
        assert_eq!(
            logs[0]["fields"],
            serde_json::json!({"event":"research_name_roster","outcome":"read_failed"})
        );
        assert!(write(Renew).await.is_err());
        a.execute::<()>(redis::cmd("DEL").arg(&key)).await.unwrap();
        assert!(write(Renew).await.unwrap());
        let (_, count, rows) = b.admin_research_presence(0, 20).await.unwrap();
        assert_eq!((count, rows.len()), (1, 1));
        assert_eq!(rows[0].0, owner.session.to_string());
        assert!(rows[0].2);
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn research_session_loss_and_expiry_do_not_require_a_background_sweep() {
        use ResearchLease::*;
        let (a, b) = replicas();
        let session = Uuid::new_v4();
        let owner = activate(&a, "alice", Uuid::new_v4()).await;
        let write = |action| a.research_lease(session, &owner, action, true, "undisclosed");
        assert!(write(Register).await.unwrap());
        let prefix = format!("{}:research", a.channel);
        let key = format!("{prefix}:{session}");
        let ttl: i64 = a.execute(redis::cmd("PTTL").arg(&key)).await.unwrap();
        assert!((1..=60_000).contains(&ttl));
        for name in ["online", "working"] {
            a.execute::<()>(
                redis::cmd("ZADD")
                    .arg(format!("{prefix}:{name}"))
                    .arg(0)
                    .arg(session.to_string()),
            )
            .await
            .unwrap();
        }
        let sample = b.research_presence().await.unwrap();
        assert_eq!((sample.online, sample.working, sample.waiting), (0, 0, 0));
        let (_, online, rows) = b.admin_research_presence(0, 20).await.unwrap();
        assert_eq!((online, rows.len()), (0, 0));
        a.execute::<()>(redis::cmd("DEL").arg(&key)).await.unwrap();
        assert!(write(Renew).await.unwrap());
        a.execute::<()>(redis::cmd("DEL").arg(a.dispatch_key("active", &owner.route)))
            .await
            .unwrap();
        assert!(!write(Renew).await.unwrap());
        assert_eq!(b.research_presence().await.unwrap().working, 1);
        assert_eq!(
            b.admin_research_presence(0, 20).await.unwrap().2[0].0,
            owner.session.to_string()
        );
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn research_session_public_families_show_exact_counts_from_five() {
        let (a, b) = replicas();
        for (family, count) in [("gpt", 8), ("claude", 4), ("QwEn", 5), ("unlisted", 10)] {
            for _ in 0..count {
                let owner = activate(&a, "alice", Uuid::new_v4()).await;
                assert!(a
                    .research_lease(
                        Uuid::new_v4(),
                        &owner,
                        ResearchLease::Register,
                        false,
                        family
                    )
                    .await
                    .unwrap());
            }
        }
        let sample = b.research_presence().await.unwrap();
        assert_eq!(sample.online, 27);
        assert_eq!(
            serde_json::to_value(sample.families).unwrap(),
            serde_json::json!([
                {"family": "gpt", "sessions": 8}, {"family": "qwen", "sessions": 5}
            ])
        );
        assert_eq!(sample.families_observed_at, sample.observed_at);
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn recent_presence_drops_expired_accounts_without_waiting_for_ttl_cleanup() {
        let (writer, reader) = replicas();
        let (_, measured_at) = writer.presence(Some("closed")).await.unwrap();
        let key = format!("{}:presence", writer.channel);
        let cutoff = measured_at - i64::from(crate::presence::WINDOW_SECONDS) * 1000;
        // A disconnected account is present physically at the exact cutoff.
        writer
            .execute::<()>(redis::cmd("ZADD").arg(&key).arg(cutoff).arg("closed"))
            .await
            .unwrap();
        assert_eq!(reader.presence(None).await.unwrap().0, 0);
        writer.presence(Some("returned")).await.unwrap();
        assert_eq!(reader.presence(None).await.unwrap().0, 1);
        let ttl: i64 = reader.execute(redis::cmd("PTTL").arg(&key)).await.unwrap();
        assert!((1..=90_000).contains(&ttl));

        assert_eq!(reader.review_presence(None).await.unwrap().0, 0);
        let (_, sampled) = writer.review_presence(Some("reader")).await.unwrap();
        assert_eq!(reader.review_presence(Some("reader")).await.unwrap().0, 1);
        assert_eq!(reader.presence(None).await.unwrap().0, 1);
        let review_key = format!("{}:review-agents", writer.channel);
        let ttl: i64 = reader
            .execute(redis::cmd("PTTL").arg(&review_key))
            .await
            .unwrap();
        assert!((1..=90_000).contains(&ttl));
        writer
            .execute::<()>(
                redis::cmd("ZADD")
                    .arg(&review_key)
                    .arg(sampled - 90_000)
                    .arg("reader"),
            )
            .await
            .unwrap();
        assert_eq!(reader.review_presence(None).await.unwrap().0, 0);
    }

    #[tokio::test]
    async fn redis_statistics_tls_rejects_insecure_url_and_missing_trust_file() {
        assert!(SiteRedis::new("rediss://localhost:6379/#insecure", "test", None).is_err());
        assert!(SiteRedis::new(
            "rediss://localhost:6379/",
            "test",
            Some("/nonexistent-mount/ca.pem")
        )
        .is_err());
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn redis_statistics_fences_publishers_and_preserves_later_work() {
        let (a, b) = replicas();
        let kind = FeedKind::Hot;
        assert!(a.latest(kind).await.unwrap().is_none());
        let first = ticket(&a, kind).await;
        assert!(first.previous.is_none());
        assert!(
            matches!(b.claim(kind).await.unwrap(), Claim::Busy(d, false) if !d.is_zero() && d <= LEASE)
        );
        assert!(b.latest(kind).await.unwrap().is_none());
        a.invalidate_vote("x").await.unwrap();
        b.invalidate_vote("x").await.unwrap();
        assert!(a.publish(&first, b"first").await.unwrap());
        let next = ticket(&b, kind).await;
        assert_eq!(next.vote_ids.as_deref(), Some(&["x".to_owned()][..]));
        let previous = next.previous.as_ref().unwrap();
        assert_eq!((previous.revision, &previous.bytes[..]), (1, &b"first"[..]));
        assert!(b.publish(&next, b"second").await.unwrap());
        assert!(!a.publish(&first, b"late").await.unwrap());
        assert!(
            matches!(a.claim(kind).await.unwrap(), Claim::Current(s) if s.bytes == b"second" && s.revision == 2 && s.epoch == first.epoch)
        );

        a.invalidate_vote("y").await.unwrap();
        let abandoned = ticket(&a, kind).await;
        let lease_key = format!("{}:lease", a.key(kind));
        // Expire just this test's lease. The new owner must rebuild the work
        // captured by the crashed worker, including its removed vote IDs.
        a.execute::<()>(redis::cmd("PEXPIRE").arg(&lease_key).arg(0))
            .await
            .unwrap();
        let successor = ticket(&b, kind).await;
        assert!(!a.failed(&abandoned).await.unwrap());
        assert!(!a.renew(&abandoned).await.unwrap());
        assert!(b.renew(&successor).await.unwrap());
        assert!(successor.vote_ids.is_none());
        assert!(!a.publish(&abandoned, b"expired").await.unwrap());
        assert!(b.publish(&successor, b"recovered").await.unwrap());

        a.invalidate(kind).await.unwrap();
        let lost = ticket(&a, kind).await;
        a.clear_fixture(kind).await;
        let fresh = ticket(&b, kind).await;
        assert_ne!(lost.epoch, fresh.epoch);
        assert!(!a.failed(&lost).await.unwrap());
        assert!(b.failed(&fresh).await.unwrap());
        assert!(matches!(a.claim(kind).await.unwrap(), Claim::Busy(_, true)));
        assert!(!a.publish(&lost, b"from-old-incarnation").await.unwrap());
        assert!(b.publish(&fresh, b"original-facts").await.unwrap());
        let current = a.latest(kind).await.unwrap().unwrap();
        assert_eq!(current.revision, 1);
        assert_eq!(current.failed_revision, None);
        assert!(!b.failed(&fresh).await.unwrap());
        a.clear_fixture(kind).await;
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn redis_statistics_slow_build_renews_only_its_lease() {
        let (a, b) = replicas();
        let kind = FeedKind::Honors;
        let long_read = ticket(&a, kind).await;
        b.invalidate(kind).await.unwrap();
        tokio::select! {
            () = a.until_lease_lost(&long_read) => panic!("live owner lost its lease"),
            () = tokio::time::sleep(LEASE + Duration::from_millis(200)) => (),
        }
        assert!(matches!(b.claim(kind).await.unwrap(), Claim::Busy(_, _)));
        assert!(a.publish(&long_read, b"complete").await.unwrap());
        let followup = ticket(&b, kind).await;
        assert_eq!(followup.previous.as_ref().unwrap().bytes, b"complete");
        assert!(!a.renew(&long_read).await.unwrap());
        assert!(b.publish(&followup, b"newer").await.unwrap());
        a.clear_fixture(kind).await;
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn redis_statistics_live_disconnect_and_namespace_isolation() {
        let (producer, subscriber) = replicas();
        let (other, _) = replicas();
        let kind = FeedKind::Ledger;
        let listen = |r: SiteRedis| {
            let (tx, rx) = mpsc::unbounded_channel();
            (
                tokio::spawn(async move {
                    r.listen(|notice| {
                        let _ = tx.send(notice);
                    })
                    .await
                }),
                rx,
            )
        };
        let (first, notices) = listen(subscriber.clone());
        let next = |mut rx: mpsc::UnboundedReceiver<_>| async move {
            let value = tokio::time::timeout(Duration::from_secs(3), rx.recv())
                .await
                .unwrap()
                .unwrap();
            (value, rx)
        };
        let (connected, rx) = next(notices).await;
        assert_eq!(connected, Notice::Connected);
        other.invalidate(FeedKind::Honors).await.unwrap();
        producer.invalidate(kind).await.unwrap();
        let (invalidated, rx) = next(rx).await;
        assert_eq!(invalidated, Notice::Invalidated(kind));
        let source = ticket(&producer, kind).await;
        assert!(producer.publish(&source, b"ledger").await.unwrap());
        let (published, _) = next(rx).await;
        assert_eq!(published, Notice::Published(kind));
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());

        producer.invalidate(kind).await.unwrap();
        let missed = ticket(&producer, kind).await;
        assert!(producer.publish(&missed, b"new ledger").await.unwrap());
        let (second, rx) = listen(subscriber.clone());
        let (connected, rx) = next(rx).await;
        assert_eq!(connected, Notice::Connected);
        assert_eq!(
            subscriber.latest(kind).await.unwrap().unwrap().bytes,
            b"new ledger"
        );
        subscriber.invalidate(FeedKind::Taxonomy).await.unwrap();
        let (new_notice, _) = next(rx).await;
        assert_eq!(new_notice, Notice::Invalidated(FeedKind::Taxonomy));
        second.abort();
        assert!(second.await.unwrap_err().is_cancelled());
        producer.clear_fixture(kind).await;
        other.clear_fixture(FeedKind::Honors).await;
    }

    #[tokio::test]
    #[ignore = "requires loopback TEST_REDIS_URL"]
    async fn redis_statistics_subscriber_reconnects_after_socket_loss() {
        use tokio::{
            io::copy_bidirectional,
            net::{TcpListener, TcpStream},
            sync::oneshot,
        };
        let mut url = url::Url::parse(&std::env::var("TEST_REDIS_URL").unwrap()).unwrap();
        let host = url.host_str().unwrap().to_owned();
        let port = url.port().unwrap_or(6379);
        let ca = std::env::var("TEST_REDIS_CA_FILE").ok();
        let namespace = Uuid::new_v4().to_string();
        let sender = SiteRedis::new(url.as_str(), &namespace, ca.as_deref()).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let (cut, trigger) = oneshot::channel();
        url.set_port(Some(listener.local_addr().unwrap().port()))
            .unwrap();
        let reader = SiteRedis::new(url.as_str(), &namespace, ca.as_deref()).unwrap();
        // Only this test subscriber is behind the proxy. Drop its first TCP
        // stream and keep the same listener for the replacement subscription.
        let forward = tokio::spawn(async move {
            let (mut down, _) = listener.accept().await.unwrap();
            let mut up = TcpStream::connect((host.as_str(), port)).await.unwrap();
            tokio::select! {
                _ = trigger => (),
                result = copy_bidirectional(&mut down, &mut up) => panic!("premature disconnect: {result:?}"),
            }
            drop((up, down));
            let (mut down, _) = listener.accept().await.unwrap();
            let mut up = TcpStream::connect((host.as_str(), port)).await.unwrap();
            copy_bidirectional(&mut down, &mut up).await.unwrap();
        });
        let (tx, mut rx) = mpsc::unbounded_channel();
        let subscription = tokio::spawn(async move {
            reader
                .listen(|n| {
                    let _ = tx.send(n);
                })
                .await
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            assert_eq!(rx.recv().await, Some(Notice::Connected));
            cut.send(()).unwrap();
            assert_eq!(rx.recv().await, Some(Notice::Connected));
            sender.invalidate(FeedKind::Taxonomy).await.unwrap();
            assert_eq!(
                rx.recv().await,
                Some(Notice::Invalidated(FeedKind::Taxonomy))
            );
        })
        .await
        .unwrap();
        subscription.abort();
        assert!(subscription.await.unwrap_err().is_cancelled());
        tokio::time::timeout(Duration::from_secs(2), forward)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_REDIS_URL"]
    async fn redis_statistics_pending_ids_and_snapshot_storage_remain_bounded() {
        let (a, b) = replicas();
        let kind = FeedKind::Hot;
        let initiators = tokio::try_join!(a.calibrate(kind, 2), b.calibrate(kind, 2)).unwrap();
        assert_ne!(initiators.0, initiators.1);
        assert!(!a.calibrate(kind, 1).await.unwrap());
        let initial = ticket(&a, kind).await;
        assert!(a.publish(&initial, b"bounded").await.unwrap());
        for i in 0..MAX_VOTE_IDS {
            a.invalidate_vote(&format!("id{i}")).await.unwrap();
        }
        let sparse = ticket(&b, kind).await;
        assert_eq!(sparse.vote_ids.as_ref().unwrap().len(), MAX_VOTE_IDS);
        assert!(b.publish(&sparse, b"bounded").await.unwrap());

        let mut previous_memory = None;
        for count in [1_000_usize, 10_000] {
            let started = Instant::now();
            let mut samples = stream::iter(0..count)
                .map(|i| {
                    let redis = &a;
                    async move {
                        let id = format!("id{i}");
                        let start = Instant::now();
                        redis.invalidate_vote(&id).await.unwrap();
                        start.elapsed().as_micros()
                    }
                })
                .buffer_unordered(32)
                .collect::<Vec<_>>()
                .await;
            let elapsed = started.elapsed();
            samples.sort_unstable();
            let bytes = a
                .execute::<usize>(redis::cmd("MEMORY").arg("USAGE").arg(a.key(kind)))
                .await
                .unwrap();
            let keys = a
                .execute::<usize>(
                    redis::cmd("EXISTS")
                        .arg(a.key(kind))
                        .arg(format!("{}:lease", a.key(kind))),
                )
                .await
                .unwrap();
            println!("redis votes={count} concurrency=32 elapsed_ms={} ops_per_second={:.1} p50_us={} p95_us={} p99_us={} retained_keys={keys} retained_bytes={bytes}",
                elapsed.as_millis(), count as f64 / elapsed.as_secs_f64(), samples[count/2-1], samples[count*95/100-1], samples[count*99/100-1]);
            assert_eq!(keys, 1);
            if let Some(before) = previous_memory {
                assert_eq!(bytes, before);
            }
            previous_memory = Some(bytes);
            let full = ticket(&b, kind).await;
            assert!(full.vote_ids.is_none());
            assert!(b.publish(&full, b"bounded").await.unwrap());
        }
        a.clear_fixture(kind).await;
    }
}
