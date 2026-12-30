use super::*;
use crate::auth_policy as policy;
use crate::replay::ReplayGuard;
use chrono_app_runtime::refresh::{OnDemandRefresh, RefreshTradeoff};
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use mongodb::bson::{doc, Document};
use url::Url;
pub const BAD: ApiError = ApiError(StatusCode::UNAUTHORIZED, "invalid_identity");
pub const DOWN: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "identity_unavailable");
pub const LOCAL_CLUSTER: bool = cfg!(all(feature = "local-cluster", debug_assertions));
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
// verus-boundary bb907b19b0774dcc8ac633b68bdfe4e51685216bbafea864bb030df8d57b10ec Issues only NyxID GETs, applying retry_identity_get before repeating a timed-out header wait and preserving the original body deadline.
pub(super) async fn read_headers<T: serde::de::DeserializeOwned>(
    http: &reqwest::Client,
    url: &Url,
    token: Option<&str>,
    operation: &'static str,
    unavailable: ApiError,
) -> Result<(StatusCode, impl std::future::Future<Output = Result<T>>)> {
    use tokio::time::{timeout_at, Instant};
    let start = Instant::now();
    let deadline = start + Duration::from_secs(8);
    let mut attempt = 1;
    loop {
        let until = if attempt == 1 {
            start + Duration::from_secs(4)
        } else {
            deadline
        };
        let mut request = http.get(url.clone());
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(unavailable)?;
        let result = timeout_at(until, request.timeout(remaining).send()).await;
        let retry = policy::retry_identity_get(attempt, result.is_err(), Instant::now() < deadline);
        let record = move |outcome: &'static str, http_status: Option<u16>| {
            let request_id = crate::logging::http_request_id()
                .try_with(|id| id.to_string())
                .ok();
            summer::tracing::info!(
                event = "identity_read",
                request_id,
                operation,
                attempt,
                outcome,
                retry,
                http_status,
                duration_ms = start.elapsed().as_millis() as u64
            );
        };
        let response = match result {
            Err(_) => {
                record("header_timeout", None);
                if retry {
                    attempt = 2;
                    continue;
                }
                return Err(unavailable);
            }
            Ok(Err(e)) => {
                let outcome = if e.is_timeout() {
                    "timeout"
                } else if e.is_connect() {
                    "connect"
                } else {
                    "transport"
                };
                record(outcome, None);
                return Err(unavailable);
            }
            Ok(Ok(response)) => response,
        };
        let status = response.status();
        if !status.is_success() {
            record("response", Some(status.as_u16()));
        }
        // Callers decide whether to read the body. It cannot restart the clock or trigger a retry.
        return Ok((status, async move {
            let response = response.error_for_status().map_err(|_| unavailable)?;
            let value = match timeout_at(deadline, response.bytes()).await {
                Ok(Ok(bytes)) => serde_json::from_slice(&bytes).map_err(|_| "body_decode"),
                Err(_) => Err("body_timeout"),
                Ok(Err(e)) if e.is_timeout() => Err("body_timeout"),
                Ok(Err(_)) => Err("body_transport"),
            }
            .map_err(|outcome| {
                record(outcome, Some(status.as_u16()));
                unavailable
            })?;
            if attempt > 1 && status.is_success() {
                record("response", Some(status.as_u16()));
            }
            Ok(value)
        }));
    }
}

pub struct Keys(OnDemandRefresh<JwkSet>);

impl Keys {
    // verus-boundary 3e190fc364196c982bbe62ffcaf752b7e6abc657ab2fac4f4190c3fa4a8b2294 Creates a JWKS cache with an explicit fail-closed refresh strategy.
    pub fn new() -> Self {
        Self(OnDemandRefresh::new(RefreshTradeoff::RejectExpired))
    }

    // verus-boundary 851bcf625da76906f2be2e55bb4c91258ca4d6a65f5d9ba6393cca949ddbee8d Supplies key presence and monotonic elapsed seconds to refresh_jwks and jwks_retry_ready and maps cooldown to the existing HTTP 503 response.
    async fn key_set(
        &self,
        kid: Option<&str>,
        fetch: impl std::future::Future<Output = Result<JwkSet>>,
    ) -> Result<Arc<JwkSet>> {
        self.0
            .get_or_refresh(
                |set, age| {
                    let missing = kid.is_some_and(|id| set.find(id).is_none());
                    !policy::refresh_jwks(age.as_secs(), missing)
                },
                |last| policy::jwks_retry_ready(last.map(|age| age.as_secs())),
                fetch,
                DOWN,
            )
            .await
    }

    // verus-boundary 7b7deb77c5d3474c5c774c2021367d7af7bb4a07b608f13231d96bcee5c34d46 Parses the header, acquires a JWKS snapshot and applies matching_key and jsonwebtoken signature, issuer, audience and time validation.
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
        let keys = self
            .key_set(kid, async {
                let (_, body) = read_headers(http, uri, None, "jwks", DOWN).await?;
                body.await
            })
            .await?;
        let mut matching = keys.keys.iter().filter(|k| {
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
    catalog: Option<(String, String)>,
    services: HashMap<String, Document>,
    personal: Document,
    replay: ReplayGuard,
}

pub struct Verifier {
    proxy: Option<Proxy>,
    keys: Keys,
}
impl Verifier {
    // verus-boundary e8768fe0a7527ae0b4ce2b62dbcb240ed96bc7e9d91df7d6b213591bf9a1eb19 Forward the optional proxy's index preparation to its replay backend.
    pub(crate) async fn prepare_index(&self, db: &mongodb::Database) -> Result<()> {
        if let Some(proxy) = &self.proxy {
            proxy.replay.prepare_index(db).await?;
        }
        Ok(())
    }

    // verus-boundary 33359b2e6c738638430c4886dc0fbf9f68b1ccb63ba9bb45c5024a3c258b96ed Reads the initialization state of the optional proxy service registry.
    pub fn configured(&self) -> bool {
        self.proxy.is_some()
    }

    // verus-boundary 09c09abc923c57bce8ed60dcff8257c85e11191d5b88452ec6daf9ea8eceaa85 Loads environment settings, validates trusted endpoints and identifiers, and builds distinct replay scopes and opens their shared MongoDB collection.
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
        let catalog_aud = env.get("NYXID_CATALOG_JWT_AUDIENCE");
        let proxy = if catalog_aud.is_some()
            || additional.is_some()
            || names.iter().any(|n| env.contains_key(*n))
        {
            let [issuer, url, aud, svc] =
                names.map(|n| env.get(n).map(String::as_str).unwrap_or(""));
            endpoint(issuer, LOCAL_CLUSTER)?;
            if aud.trim().is_empty() || !ident(svc) {
                return Err("incomplete NYXID JWT settings".into());
            }
            let mut services = HashMap::new();
            let configured = std::iter::once(svc).chain(
                additional
                    .into_iter()
                    .flat_map(|ids| ids.split(',').map(str::trim)),
            );
            for id in configured {
                if !ident(id) {
                    return Err("invalid trusted NyxID service ID".into());
                }
                services.insert(
                    id.to_owned(),
                    doc! { "issuer": issuer, "audience": aud, "service": id },
                );
            }
            let catalog = if let Some(audience) = catalog_aud {
                let service = agent_service.ok_or("missing NyxID catalog service")?;
                if !policy::catalog_override(
                    service.catalog_slug.is_some(),
                    !services.contains_key(&service.id),
                    ident(audience),
                ) {
                    return Err("invalid NyxID catalog audience binding".into());
                }
                Some((service.id.clone(), audience.clone()))
            } else {
                None
            };
            if let Some(service) = agent_service {
                services.insert(service.id.clone(), doc! {
                    "issuer": issuer, "audience": catalog_aud.map_or(aud, String::as_str), "service": &service.id
                });
            }
            Some(Proxy {
                catalog,
                issuer: issuer.into(),
                jwks: endpoint(url, LOCAL_CLUSTER)?,
                audience: aud.into(),
                services,
                personal: doc! { "issuer": issuer },
                replay: ReplayGuard::new(db, env)?,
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

    /// Registered services retain their own replay scope. Ordinary account endpoints can also
    /// validate unregistered connections against the portal origin and an online NyxID delegation.
    // verus-boundary b1a4714b8b5f970e0077b676ca9bb7c5d4e1a5816a123d5f9dee572af6eabaf7 Validates the signed token and its audience, applies assertion and replay_stream, and claims the token ID under the selected persistent replay scope.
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
        let catalog_aud = proxy
            .catalog
            .as_ref()
            .map_or(&proxy.audience, |(_, aud)| aud);
        let c = self
            .keys
            .claims(
                http,
                &proxy.jwks,
                &proxy.issuer,
                &[
                    &proxy.audience,
                    catalog_aud,
                    personal_origin.unwrap_or(&proxy.audience),
                ],
                token,
                true,
            )
            .await?;
        let iat = c["iat"].as_u64().ok_or(BAD)?;
        let exp = c["exp"].as_u64().ok_or(BAD)?;
        let service = c["nyx_service_id"].as_str().ok_or(BAD)?;
        let service_audience = policy::service_audience(
            proxy.catalog.as_ref().is_some_and(|(id, _)| service == id),
            c["aud"] == *catalog_aud,
            c["aud"] == proxy.audience,
        );
        let personal_audience = personal_origin.is_some_and(|origin| c["aud"] == origin);
        let now = now();
        if !policy::assertion(
            service_audience || personal_audience,
            c.get("token_type").is_some(),
            c["sub"].as_str().is_some_and(ident),
            access_policy::assertion_time(iat, exp, now),
            c.get("nbf").map(|v| v.as_u64()),
            exp,
        ) {
            return Err(BAD);
        }
        let id = c["jti"].as_str().filter(|v| ident(v)).ok_or(BAD)?;
        let registered = proxy.services.get(service);
        let scope = match policy::replay_stream(
            registered.is_some(),
            service_audience,
            personal_audience,
            permissions::service_account_id(service),
            c["sub"]
                .as_str()
                .is_some_and(permissions::service_account_id),
        ) {
            policy::ReplayStream::Registered => registered.ok_or(BAD)?,
            policy::ReplayStream::Personal => &proxy.personal,
            policy::ReplayStream::Rejected => return Err(BAD),
        };
        proxy.replay.claim(scope, id, exp).await?;
        Ok((c, registered.is_none()))
    }
}

#[cfg(test)]
impl Verifier {
    pub fn test_key_url(&mut self, url: Url) {
        self.proxy.as_mut().unwrap().jwks = url;
    }
}

#[cfg(test)]
mod key_tests {
    use super::*;
    use crate::auth::tests::{jwks, signed_with_kid, MockServer};
    use axum::body::Body;
    use futures_util::future::join_all;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    #[tokio::test]
    async fn malformed_jwks_body_is_logged_once_without_retry() {
        check_jwks_body_failure(|| Body::from("private-body"), "body_decode").await;
    }

    #[tokio::test]
    async fn interrupted_jwks_body_is_logged_once_without_retry() {
        use futures_util::{stream, StreamExt};
        check_jwks_body_failure(
            || {
                let partial = stream::iter([Ok(r#"{"keys":["private-body"#)]);
                let reset = stream::once(async {
                    // Let Hyper flush the 200 and first chunk before breaking the stream.
                    tokio::task::yield_now().await;
                    Err(std::io::Error::other("private-reset"))
                });
                Body::from_stream(partial.chain(reset))
            },
            "body_transport",
        )
        .await;
    }

    async fn check_jwks_body_failure(body: fn() -> Body, outcome: &str) {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let server = MockServer::start(Router::new().route(
            "/private-keys",
            get(move || {
                count.fetch_add(1, Ordering::SeqCst);
                async move { body() }
            }),
        ))
        .await;
        let uri = server.url.join("private-keys").unwrap();
        let token = signed_with_kid(&json!({"sub":"user"}), "test");
        let id = uuid::Uuid::new_v4();
        let (result, events) =
            crate::logging::tests::capture(crate::logging::http_request_id().scope(id, async {
                Keys::new()
                    .claims(
                        &reqwest::Client::new(),
                        &uri,
                        "issuer",
                        &["service"],
                        &token,
                        true,
                    )
                    .await
            }))
            .await;
        assert_eq!(result.unwrap_err().1, DOWN.1);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let mut reads = events
            .iter()
            .map(|e| &e["fields"])
            .filter(|f| f["event"] == "identity_read");
        let fields = reads.next().unwrap();
        assert!(reads.next().is_none());
        assert_eq!(fields["request_id"], id.to_string());
        assert_eq!(fields["operation"], "jwks");
        assert_eq!(fields["http_status"], 200);
        assert_eq!(fields["outcome"], outcome);
        assert_eq!(fields["retry"], false);
        assert!(!fields.to_string().contains("private-"));
    }

    #[tokio::test]
    async fn identity_read_stops_on_denial_and_bounds_and_redacts_a_stall() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let server = MockServer::start(axum::Router::new().route(
            "/private-id",
            axum::routing::get(move |headers: HeaderMap| {
                let attempt = count.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert_eq!(headers["authorization"], "Bearer private-token");
                    match attempt {
                        0 => StatusCode::UNAUTHORIZED,
                        1 => StatusCode::FORBIDDEN,
                        2 => StatusCode::SERVICE_UNAVAILABLE,
                        3 | 4 => std::future::pending().await,
                        _ => StatusCode::OK,
                    }
                }
            }),
        ))
        .await;
        let url = server.url.join("private-id").unwrap();
        let http = reqwest::Client::new();
        let read = || async {
            let (status, _) =
                read_headers::<Value>(&http, &url, Some("private-token"), "profile", DOWN).await?;
            Ok::<_, ApiError>(status)
        };
        for status in [401, 403, 503] {
            assert_eq!(read().await.unwrap().as_u16(), status);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let id = uuid::Uuid::new_v4();
        let start = Instant::now();
        let (result, events) =
            crate::logging::tests::capture(crate::logging::http_request_id().scope(id, read()))
                .await;
        let elapsed = start.elapsed();
        eprintln!("stalled identity GET exhausted its budget in {elapsed:?}");
        assert_eq!(result.unwrap_err().1, DOWN.1);
        assert!((Duration::from_secs(8)..Duration::from_secs(9)).contains(&elapsed));
        assert_eq!(calls.load(Ordering::SeqCst), 5);
        let records: Vec<_> = events
            .iter()
            .map(|e| &e["fields"])
            .filter(|f| f["event"] == "identity_read")
            .collect();
        assert_eq!(records.len(), 2);
        for (index, fields) in records.into_iter().enumerate() {
            assert_eq!(fields["request_id"], id.to_string());
            assert_eq!(fields["operation"], "profile");
            assert_eq!(fields["attempt"], index + 1);
            assert_eq!(fields["retry"], index == 0);
            assert!(!fields.to_string().contains("private-"));
        }
        assert_eq!(read().await.unwrap(), StatusCode::OK);
        assert_eq!(calls.load(Ordering::SeqCst), 6);
    }

    #[tokio::test]
    async fn stalled_jwks_read_recovers_once_for_concurrent_callers() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let server = MockServer::start(axum::Router::new().route(
            "/keys",
            axum::routing::get(move || {
                let attempt = count.fetch_add(1, Ordering::SeqCst);
                async move {
                    if attempt == 0 {
                        std::future::pending::<()>().await;
                    }
                    jwks().await
                }
            }),
        ))
        .await;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap();
        let uri = server.url.join("keys").unwrap();
        let cache = Keys::new();
        let payload = json!({"sub":"user","iss":"issuer","aud":"service","exp":now()+60});
        let token = signed_with_kid(&payload, "test");
        for readers in [7, 32] {
            let start = Instant::now();
            let results = join_all(
                (0..readers)
                    .map(|_| cache.claims(&http, &uri, "issuer", &["service"], &token, true)),
            )
            .await;
            let elapsed = start.elapsed();
            let attempts = calls.load(Ordering::SeqCst);
            let ok = results.iter().filter(|r| r.is_ok()).count();
            eprintln!("{ok}/{readers} verified in {elapsed:?}, {attempts} total JWKS GETs");
            assert_eq!(results[0].as_ref().unwrap()["sub"], "user");
            assert_eq!(ok, readers);
            assert_eq!(attempts, 2);
            assert!(elapsed < Duration::from_secs(8));
        }
    }

    #[tokio::test]
    async fn cached_signatures_finish_while_one_rotation_is_in_flight() {
        let cache = Keys::new();
        let fixture: JwkSet = serde_json::from_value(jwks().await.0).unwrap();
        let mut rotated = fixture.clone();
        rotated.keys[0].common.key_id = Some("next".into());
        tokio::time::pause();
        let initial = cache
            .key_set(Some("test"), async { Ok(fixture) })
            .await
            .unwrap();
        tokio::time::advance(Duration::from_secs(4)).await;
        let retained = cache
            .key_set(Some("next"), async { panic!("early rotation") })
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&initial, &retained));
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::time::resume();
        let payload = json!({"sub":"user","iss":"issuer","aud":"service","exp":now()+60});
        let token = signed_with_kid(&payload, "test");
        let next_token = signed_with_kid(&payload, "next");
        let http = reqwest::Client::new();
        let uri = Url::parse("http://127.0.0.1:0/unused").unwrap();
        let started = tokio::sync::Notify::new();
        let rotation = cache.key_set(Some("next"), async {
            started.notify_one();
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(rotated)
        });
        let readers = async {
            started.notified().await;
            let checks =
                (0..4).map(|_| cache.claims(&http, &uri, "issuer", &["service"], &token, true));
            let start = Instant::now();
            let claims = tokio::time::timeout(Duration::from_millis(250), join_all(checks))
                .await
                .expect("valid signatures must finish during the provider delay");
            let elapsed = start.elapsed();
            assert!(elapsed < Duration::from_millis(250), "{elapsed:?}");
            eprintln!("4 cached signatures during a 5-second JWKS rotation: {elapsed:?}");
            for claim in claims {
                assert_eq!(claim.unwrap()["sub"], "user");
            }
            cache
                .key_set(Some("next"), async { panic!("duplicate JWKS fetch") })
                .await
        };
        let (first, second) = tokio::join!(rotation, readers);
        assert!(Arc::ptr_eq(&first.unwrap(), &second.unwrap()));
        assert_eq!(
            cache
                .claims(&http, &uri, "issuer", &["service"], &next_token, true)
                .await
                .unwrap()["sub"],
            "user"
        );
        // A fresh key still cannot make a service token a browser ID token.
        assert_eq!(
            cache
                .claims(&http, &uri, "issuer", &["client"], &next_token, false)
                .await
                .unwrap_err()
                .0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            cache
                .claims(&http, &uri, "issuer", &["service"], &token, true)
                .await
                .unwrap_err()
                .0,
            StatusCode::UNAUTHORIZED
        );
    }

    #[tokio::test(start_paused = true)]
    async fn expired_keys_fail_closed_and_failed_or_cancelled_refresh_retries_after_cooldown() {
        let cache = Keys::new();
        let fixture: JwkSet = serde_json::from_value(jwks().await.0).unwrap();
        let initial = cache
            .key_set(Some("test"), async { Ok(fixture.clone()) })
            .await
            .unwrap();
        tokio::time::advance(Duration::from_secs(299)).await;
        let retained = cache
            .key_set(Some("test"), async { panic!("expired too early") })
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&initial, &retained));
        tokio::time::advance(Duration::from_secs(1)).await;
        assert_eq!(
            cache
                .key_set(Some("test"), async {
                    tokio::time::advance(Duration::from_secs(1)).await;
                    Err(DOWN)
                })
                .await
                .unwrap_err()
                .0,
            DOWN.0
        );
        // Failure starts the cooldown when the provider responds, not when it starts.
        for seconds in [0, 4] {
            tokio::time::advance(Duration::from_secs(seconds)).await;
            assert_eq!(
                cache
                    .key_set(Some("test"), async {
                        panic!("retried failed refresh early")
                    })
                    .await
                    .unwrap_err()
                    .0,
                DOWN.0
            );
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        {
            let mut pending = Box::pin(cache.key_set(Some("test"), std::future::pending()));
            assert!(futures_util::poll!(pending.as_mut()).is_pending());
            tokio::time::advance(Duration::from_secs(1)).await;
        }
        // Cancellation retains the dispatch timestamp even without a response.
        for seconds in [0, 3] {
            tokio::time::advance(Duration::from_secs(seconds)).await;
            assert_eq!(
                cache
                    .key_set(Some("test"), async {
                        panic!("retried cancelled refresh early")
                    })
                    .await
                    .unwrap_err()
                    .0,
                DOWN.0
            );
        }
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(cache
            .key_set(Some("test"), async { Ok(fixture) })
            .await
            .unwrap()
            .find("test")
            .is_some());
    }
}
