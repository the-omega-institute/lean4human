use super::*;
use crate::replay::ReplayGuard;
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use kameo::actor::ActorRef;
use std::time::Instant;
use tokio::sync::Mutex;
use url::Url;
pub const BAD: ApiError = ApiError(StatusCode::UNAUTHORIZED, "invalid_identity");
pub const DOWN: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "identity_unavailable");
pub fn now() -> u64 {
    jsonwebtoken::get_current_timestamp()
}
pub fn endpoint(raw: &str, local: bool) -> std::result::Result<Url, Box<dyn Error>> {
    let u = Url::parse(raw)?;
    let loopback = matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (u.scheme() != "https" && !(local && loopback && u.scheme() == "http"))
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
        || raw.trim() != raw
    {
        return Err("invalid trusted endpoint".into());
    }
    Ok(u)
}
pub fn one<'a>(h: &'a HeaderMap, k: &str) -> Result<Option<&'a str>> {
    let mut values = h.get_all(k).iter();
    let first = values.next();
    if values.next().is_some() {
        return Err(BAD);
    }
    first.map(|v| v.to_str().map_err(|_| BAD)).transpose()
}
pub fn ident(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}
pub struct Keys(Mutex<Option<(Instant, JwkSet)>>);
impl Keys {
    pub fn new() -> Self {
        Self(Mutex::new(None))
    }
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
        if header.alg != Algorithm::RS256 || (proxy && header.typ.as_deref() != Some("JWT")) {
            return Err(BAD);
        }
        let kid = header.kid.as_deref();
        if kid.is_some_and(|k| !ident(k)) || (proxy && kid.is_none()) {
            return Err(BAD);
        }
        let mut cache = self.0.lock().await;
        if cache.as_ref().is_none_or(|(at, set)| {
            at.elapsed() >= Duration::from_secs(300)
                || (kid.is_some_and(|k| set.find(k).is_none())
                    && at.elapsed() >= Duration::from_secs(5))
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
            kid.is_none_or(|v| k.common.key_id.as_deref() == Some(v))
                && k.common
                    .public_key_use
                    .as_ref()
                    .is_none_or(|usage| *usage == jsonwebtoken::jwk::PublicKeyUse::Signature)
                && k.common
                    .key_algorithm
                    .is_none_or(|a| a == jsonwebtoken::jwk::KeyAlgorithm::RS256)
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
    pub fn configured(&self) -> bool {
        self.proxy.is_some()
    }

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
    pub async fn verify(&self, http: &reqwest::Client, h: &HeaderMap) -> Result<Value> {
        Ok(self.verify_connection(http, h, None).await?.0)
    }

    /// Registered services retain their own replay stream. Ordinary account endpoints can also
    /// validate unregistered connections against the portal origin and an online NyxID delegation.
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
            .filter(|v| v.len() <= 16384)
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
        if c.get("token_type").is_some()
            || !c["sub"].as_str().is_some_and(ident)
            || !access_policy::assertion_time(iat, exp, now)
            || c.get("nbf")
                .is_some_and(|n| n.as_u64().is_none_or(|n| n >= exp))
        {
            return Err(BAD);
        }
        let id = c["jti"].as_str().filter(|v| ident(v)).ok_or(BAD)?;
        let service = c["nyx_service_id"].as_str().ok_or(BAD)?;
        let registered = proxy.services.get(service);
        let guard = match registered {
            Some(guard) if c["aud"] == proxy.audience => guard,
            None if personal_origin.is_some_and(|origin| c["aud"] == origin)
                && permissions::service_account_id(service)
                && permissions::service_account_id(c["sub"].as_str().ok_or(BAD)?) =>
            {
                &proxy.personal
            }
            _ => return Err(BAD),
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
