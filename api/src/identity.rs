use super::*;
use crate::auth_policy as policy;
use crate::replay::ReplayGuard;
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use kameo::actor::ActorRef;
use std::time::Instant;
use tokio::sync::Mutex;
use url::Url;
pub const BAD: ApiError = ApiError(StatusCode::UNAUTHORIZED, "invalid_identity");
pub const DOWN: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "identity_unavailable");
// verus-boundary 9aafcd70650fa3caed4052ba0c243724dcfbe43510c05a5cbedeb5ebf7d62ec4 Reads the current JWT timestamp from the jsonwebtoken library.
pub fn now() -> u64 {
    jsonwebtoken::get_current_timestamp()
}
// verus-boundary 7027ebbd52b2841e3b21c05fcfc9d7eacee74767eabfb63e3471f56f974de799 Parses a URL, normalizes scheme, loopback and URL components, and enforces trusted_endpoint before returning it.
pub fn endpoint(raw: &str, local: bool) -> std::result::Result<Url, Box<dyn Error>> {
    let u = Url::parse(raw)?;
    let loopback = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !policy::trusted_endpoint(
        u.scheme() == "https",
        u.scheme() == "http",
        local,
        loopback,
        !u.username().is_empty() || u.password().is_some(),
        (u.query().is_some(), u.fragment().is_some()),
        raw.trim() == raw,
    ) {
        return Err("invalid trusted endpoint".into());
    }
    Ok(u)
}
// verus-boundary fed3e0960e10f54fd9eab1126b113ebccae7de88b2ceba67bffac7f6498377fd Supplies the multimap’s first entry and duplicate observation to optional_header before decoding the selected value as HTTP text.
pub fn one<'a>(h: &'a HeaderMap, k: &str) -> Result<Option<&'a str>> {
    let mut values = h.get_all(k).iter();
    let first = values.next();
    policy::optional_header(first, values.next().is_some())
        .ok_or(BAD)?
        .map(|v| v.to_str().map_err(|_| BAD))
        .transpose()
}
// verus-boundary d42e6356be96babca6145a75d00a75ae8836857000852eb71f0d7e45fa91072e Uses Rust's Unicode tables for whitespace/control classification and applies identifier to that result and the UTF-8 byte length.
pub fn ident(s: &str) -> bool {
    policy::identifier(
        s.len(),
        s.chars().any(|c| c.is_control() || c.is_whitespace()),
    )
}
pub struct Keys(Mutex<Option<(Instant, JwkSet)>>);
impl Keys {
    // verus-boundary 9ed4bc6b3e761ad700e53b9a2d4baad6851db13961fbe0ddc62783d3279180a7 Constructs an empty JWKS cache under a Tokio mutex.
    pub fn new() -> Self {
        Self(Mutex::new(None))
    }
    // verus-boundary 44dc9fddcbbefe986261944e5d7bfaa31460d62394f6ad0d7cc65c9b466a56aa Parses the signed header, applies jwt_header, refresh_jwks and matching_key, and invokes jsonwebtoken's RS256 signature, issuer, audience and time validation.
    pub async fn claims(
        &self,
        http: &reqwest::Client,
        uri: &Url,
        issuer: &str,
        audiences: &[&str],
        token: &str,
        proxy: bool,
    ) -> Result<Value> {
        let header = decode_header(token).map_err(|_| BAD)?;
        let kid = header.kid.as_deref();
        if !policy::jwt_header(
            header.alg == Algorithm::RS256,
            proxy,
            header.typ.as_deref() == Some("JWT"),
            kid.map(ident),
        ) {
            return Err(BAD);
        }
        let mut cache = self.0.lock().await;
        if cache.as_ref().is_none_or(|(at, set)| {
            policy::refresh_jwks(
                at.elapsed().as_secs(),
                kid.is_some_and(|k| set.find(k).is_none()),
            )
        }) {
            let set = http
                .get(uri.clone())
                .send()
                .await
                .map_err(|_| DOWN)?
                .error_for_status()
                .map_err(|_| DOWN)?
                .json()
                .await
                .map_err(|_| DOWN)?;
            *cache = Some((Instant::now(), set));
        }
        let keys = &cache.as_ref().unwrap().1.keys;
        let mut matching = keys.iter().filter(|k| {
            policy::matching_key(
                kid.map(|v| k.common.key_id.as_deref() == Some(v)),
                k.common
                    .public_key_use
                    .as_ref()
                    .map(|usage| *usage == jsonwebtoken::jwk::PublicKeyUse::Signature),
                k.common
                    .key_algorithm
                    .map(|a| a == jsonwebtoken::jwk::KeyAlgorithm::RS256),
            )
        });
        let key = DecodingKey::from_jwk(matching.next().ok_or(BAD)?).map_err(|_| BAD)?;
        if matching.next().is_some() {
            return Err(BAD);
        }
        drop(cache);
        let mut v = Validation::new(Algorithm::RS256);
        v.set_issuer(&[issuer]);
        v.set_audience(audiences);
        v.validate_nbf = true;
        v.leeway = 5;
        v.set_required_spec_claims(&["iss", "sub", "aud", "exp"]);
        Ok(decode::<Value>(token, &key, &v).map_err(|_| BAD)?.claims)
    }
}
struct Proxy {
    issuer: String,
    jwks: Url,
    audience: String,
    services: HashMap<String, ActorRef<ReplayGuard>>,
    personal: ActorRef<ReplayGuard>,
}

pub struct Verifier {
    proxy: Option<Proxy>,
    keys: Keys,
}
impl Verifier {
    // verus-boundary 33359b2e6c738638430c4886dc0fbf9f68b1ccb63ba9bb45c5024a3c258b96ed Reads the initialization state of the optional proxy service registry.
    pub fn configured(&self) -> bool {
        self.proxy.is_some()
    }

    // verus-boundary 32837ab9e3d613b7f477e1bffada9adaf70ca0a0696de62a06ec57d83b22d54e Loads environment settings, validates trusted endpoints and identifiers, and starts a persistent replay actor for each distinct service.
    pub fn new(
        env: &Settings,
        db: &mongodb::Database,
        agent_service: Option<&catalog::AgentService>,
    ) -> std::result::Result<Self, Box<dyn Error>> {
        let names = [
            "NYXID_JWT_ISSUER",
            "NYXID_JWKS_URL",
            "NYXID_JWT_AUDIENCE",
            "NYXID_SERVICE_ID",
        ];
        let additional = env.get("NYXID_ADDITIONAL_SERVICE_IDS");
        let proxy = if additional.is_some() || names.iter().any(|n| env.contains_key(*n)) {
            let [issuer, url, aud, svc] =
                names.map(|n| env.get(n).map(String::as_str).unwrap_or(""));
            endpoint(issuer, false)?;
            if aud.trim().is_empty() || !ident(svc) {
                return Err("incomplete NYXID JWT settings".into());
            }
            let mut services = HashMap::new();
            let guard = |namespace| -> std::result::Result<_, Box<dyn Error>> {
                let stores =
                    chrono_kameo_es::providers(db, &serde_json::to_string(&namespace)?, env)
                        .map_err(|e| e as Box<dyn Error>)?;
                Ok(ReplayGuard::start(
                    stores,
                    env.get("NYXID_REPLAY_PRUNE_LOGS")
                        .map_or(Ok(false), |s| s.parse())?,
                ))
            };
            let configured = std::iter::once(svc)
                .chain(agent_service.map(|service| service.id.as_str()))
                .chain(
                    additional
                        .into_iter()
                        .flat_map(|ids| ids.split(',').map(str::trim)),
                );
            for id in configured {
                if !ident(id) {
                    return Err("invalid trusted NyxID service ID".into());
                }
                if services.contains_key(id) {
                    continue;
                }
                services.insert(id.to_owned(), guard(vec!["nyxReplay", issuer, aud, id])?);
            }
            Some(Proxy {
                issuer: issuer.into(),
                jwks: endpoint(url, false)?,
                audience: aud.into(),
                services,
                personal: guard(vec!["nyxPersonalReplay", issuer])?,
            })
        } else {
            None
        };
        Ok(Self {
            proxy,
            keys: Keys::new(),
        })
    }
    // verus-boundary 6353c0d499f708737a3ba8bcd9a7fcb8c2553d878aa3d8b7529fe25c9e8b4a10 Runs verify_connection with registered-service audiences for ordinary proxy requests.
    pub async fn verify(&self, http: &reqwest::Client, h: &HeaderMap) -> Result<Value> {
        Ok(self.verify_connection(http, h, None).await?.0)
    }

    /// Registered services retain their own replay stream. Ordinary account endpoints can also
    /// validate unregistered connections against the portal origin and an online NyxID delegation.
    // verus-boundary 103fbc6edb8fda6c48306e1b34a4e9fa59a616103c96b286d05e2f50475786eb Validates the signed token and its audience, applies assertion and replay_stream, and claims the token ID in the selected persistent replay actor.
    pub(crate) async fn verify_connection(
        &self,
        http: &reqwest::Client,
        h: &HeaderMap,
        personal_origin: Option<&str>,
    ) -> Result<(Value, bool)> {
        let proxy = self.proxy.as_ref().ok_or(ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "identity_not_configured",
        ))?;
        let token = one(h, "x-nyxid-identity-token")?
            .filter(|v| policy::identity_token(v.len()))
            .ok_or(BAD)?;
        let c = self
            .keys
            .claims(
                http,
                &proxy.jwks,
                &proxy.issuer,
                &[&proxy.audience, personal_origin.unwrap_or(&proxy.audience)],
                token,
                true,
            )
            .await?;
        let iat = c["iat"].as_u64().ok_or(BAD)?;
        let exp = c["exp"].as_u64().ok_or(BAD)?;
        let now = now();
        if !policy::assertion(
            c["aud"] == proxy.audience || personal_origin.is_some_and(|origin| c["aud"] == origin),
            c.get("token_type").is_some(),
            c["sub"].as_str().is_some_and(ident),
            access_policy::assertion_time(iat, exp, now),
            c.get("nbf").map(|v| v.as_u64()),
            exp,
        ) {
            return Err(BAD);
        }
        let id = c["jti"].as_str().filter(|v| ident(v)).ok_or(BAD)?;
        let service = c["nyx_service_id"].as_str().ok_or(BAD)?;
        let registered = proxy.services.get(service);
        let guard = match policy::replay_stream(
            registered.is_some(),
            c["aud"] == proxy.audience,
            personal_origin.is_some_and(|origin| c["aud"] == origin),
            permissions::service_account_id(service),
            c["sub"]
                .as_str()
                .is_some_and(permissions::service_account_id),
        ) {
            policy::ReplayStream::Registered => registered.ok_or(BAD)?,
            policy::ReplayStream::Personal => &proxy.personal,
            policy::ReplayStream::Rejected => return Err(BAD),
        };
        ReplayGuard::claim(guard, id, exp).await?;
        Ok((c, registered.is_none()))
    }
}

#[cfg(test)]
impl Verifier {
    pub fn test_key_url(&mut self, url: Url) {
        self.proxy.as_mut().unwrap().jwks = url;
    }
}
