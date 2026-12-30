//! The platform's confidential client owns one grant across workers and submissions.
//! Claims have no time-based lease. Known rejections can be superseded on demand.
use crate::{
    auth::{self, Browser},
    auth_policy as policy, identity, proofs, repository_policy, App, Settings,
};
use mongodb::bson::{doc, Document};
use serde::Deserialize;
use std::time::Duration;

const GRANTS: &str = "zenodoClientGrants";
const SCOPE: &str = "deposit:write deposit:actions";
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(8);

pub(crate) struct OAuth {
    client: String,
    pub(super) origin: String,
    secret: String,
    http: reqwest::Client,
    #[cfg(test)]
    endpoint: Option<url::Url>,
}

impl OAuth {
    // verus-boundary 803fcd787911383bb07b327437d241f7edc2d90649d8085f7df265a380d09804 Isolate application grants by provider and client ID.
    fn cache_key(&self) -> String {
        auth::sha256(&format!("{}/{}", self.origin, self.client))
    }
    // verus-boundary aa837fb3797b4bd09378bcc290546afe1d9e64a275b71953748c37dbf122a72a Read platform settings and build the no-proxy, no-redirect, no-retry client only with an available sealing key.
    pub(crate) fn configured(
        env: &Settings,
        browser: Option<&Browser>,
    ) -> std::result::Result<Option<Self>, &'static str> {
        let setting = |key: &str| env.get(key).filter(|s| !s.trim().is_empty());
        let (Some(raw), Some(client), Some(secret), Some(_)) = (
            setting("ZENODO_BASE_URL"),
            setting("ZENODO_CLIENT_ID"),
            setting("ZENODO_CLIENT_SECRET"),
            browser,
        ) else {
            return Ok(None);
        };
        let url = identity::endpoint(raw, false).map_err(|_| "zenodo_base_url")?;
        let origin = url.origin().ascii_serialization();
        if raw != &origin && raw != &format!("{origin}/") {
            return Err("zenodo_base_url");
        }
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(crate::outbound_tls())
            .no_proxy()
            .user_agent("Lean4Human-Zenodo/1.0 (+https://lean4human.org)")
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(EXCHANGE_TIMEOUT)
            .build()
            .map_err(|_| "zenodo_http_client")?;
        Ok(Some(Self {
            origin,
            client: client.clone(),
            secret: secret.clone(),
            http,
            #[cfg(test)]
            endpoint: None,
        }))
    }
}

#[derive(Deserialize)]
struct User {
    id: serde_json::Value,
}

#[derive(Deserialize)]
struct Token {
    error: Option<serde::de::IgnoredAny>,
    token_type: String,
    access_token: String,
    scope: String,
    expires_in: u64,
    user: User,
}

enum Exchange {
    InvalidClient,
    Granted(String, String, u64, u64),
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

// verus-boundary 983e5ab0aec4afe118494c898114e587007f9012f0ad61c728e0d65a1f33f15d POST one client_credentials form, bound the JSON with body_fits and apply valid_oauth_grant to the owner, token, scopes and lifetime.
async fn exchange(oauth: &OAuth, expected: Option<&str>) -> Option<Exchange> {
    #[cfg(not(test))]
    let endpoint = format!("{}/oauth/token", oauth.origin);
    #[cfg(test)]
    let endpoint = oauth.endpoint.as_ref()?.as_str();
    let issued = identity::now();
    let started = std::time::Instant::now();
    let response = oauth
        .http
        .post(endpoint)
        .header("accept", "application/json")
        .form(&[
            ("client_id", oauth.client.as_str()),
            ("client_secret", oauth.secret.as_str()),
            ("grant_type", "client_credentials"),
            ("scope", SCOPE),
        ])
        .send()
        .await;
    super::observe_http(
        "oauth",
        started,
        response.as_ref().map(reqwest::Response::status),
    );
    let mut response = response.ok()?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .inspect_err(|e| {
            summer::tracing::warn!(
                event = "zenodo_oauth_invalid_response",
                reason = "body_read",
                timeout = e.is_timeout()
            );
        })
        .ok()?
    {
        if !repository_policy::body_fits(bytes.len(), chunk.len(), 65536) {
            summer::tracing::warn!(event = "zenodo_oauth_invalid_response", reason = "size");
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    if status != 200 {
        let invalid =
            serde_json::from_slice::<Refusal>(&bytes).is_ok_and(|r| r.error == "invalid_client");
        summer::tracing::warn!(event = "zenodo_oauth_refused", status, invalid);
        return policy::zenodo_client_rejected(status, invalid).then_some(Exchange::InvalidClient);
    }
    let reply: Token = serde_json::from_slice(&bytes)
        .inspect_err(|_| {
            summer::tracing::warn!(event = "zenodo_oauth_invalid_response", reason = "decode");
        })
        .ok()?;
    let id = &reply.user.id;
    let uploader = if let Some(n) = id.as_u64() {
        n.to_string()
    } else {
        let Some(value) = id.as_str() else {
            summer::tracing::warn!(event = "zenodo_oauth_invalid_response", reason = "identity");
            return None;
        };
        value.to_owned()
    };
    if !policy::valid_oauth_grant(
        reply.error.is_some(),
        reply.token_type.eq_ignore_ascii_case("bearer"),
        policy::valid_text(policy::Text::Bearer, reply.access_token.as_bytes()),
        reply.expires_in,
        matches!(
            reply.scope.as_str(),
            SCOPE | "deposit:actions deposit:write"
        ),
        policy::zenodo_grant_owner(
            proofs::evidence_id(
                proofs::EvidenceId::Public(uploader.parse::<u64>().is_ok()),
                &uploader,
            ),
            expected.is_some(),
            expected == Some(uploader.as_str()),
        ),
    ) {
        summer::tracing::warn!(
            event = "zenodo_oauth_invalid_response",
            reason = "grant_validation"
        );
        return None;
    }
    // Stop using the token by the earliest expiry. Never issue its replacement
    // before the latest expiry, accounting for the clock's one-second resolution.
    let received = identity::now();
    let until = issued.checked_add(reply.expires_in)?;
    let replace_after = received.checked_add(reply.expires_in)?.checked_add(1)?;
    policy::unexpired(until, received).then_some(Exchange::Granted(
        uploader,
        reply.access_token,
        until,
        replace_after,
    ))
}

// verus-boundary 06fb2564267f78b40dd38af24dccbd785992cb2a69915d02242f719454487193 Validate the approved numeric uploader with evidence_id and bind both sealed values to the client, account and generation.
fn purpose(key: &str, uploader: &str, generation: &str) -> Option<String> {
    proofs::evidence_id(
        proofs::EvidenceId::Public(uploader.parse::<u64>().is_ok()),
        uploader,
    )
    .then(|| format!("zenodo-client/{key}/{uploader}/{generation}"))
}

// verus-boundary f4cf7a3b918d4892d3af050d0ff02bda16b1c21471335091d75adec737e81187 Open only the current site's authenticated, unexpired bearer and check the fingerprint used by invalidate.
fn cached(browser: &Browser, row: &Document, context: &str) -> Option<String> {
    let token: String = browser.open(context, row.get_str("grant").ok()?)?;
    (auth::sha256(&token) == row.get_str("fingerprint").ok()?).then_some(token)
}

// verus-boundary cd34ba2289b822fb0d228ae0a9917370fa20d6d308630b0d276ec47761eaf4e6 Read the one pre-identification initial claim and bind its generation to the documented refusal, without exposing a credential or exchanging it.
pub(super) async fn refused_initial(app: &App) -> super::Result<Option<String>> {
    let Some(oauth) = app
        .zenodo
        .as_ref()
        .filter(|o| o.origin == "https://zenodo.org")
    else {
        return Ok(None);
    };
    let key = oauth.cache_key();
    let Some(row) = app
        .store
        .durable_collection(GRANTS)
        .find_one(doc! {
            "_id":&key,"phase":"pending","exchangeStarted":true,"uploader":{"$exists":false}
        })
        .await?
    else {
        return Ok(None);
    };
    let generation = row.get_str("generation").map_err(|_| super::CONFLICT)?;
    Ok((row.len() == 4 && auth::valid_state(generation))
        .then(|| auth::sha256(&format!("{key}/{generation}"))))
}

// verus-boundary ee20b900a883b17d9bb7e4a338ba1dd8175c110fb3c10bc21eed46878e29b069 Register the verified application owner without returning the bearer to the edition endpoint.
pub(super) async fn owner(app: &App, release: Option<&Document>) -> Option<String> {
    obtain(app, None, release).await.map(|(owner, _)| owner)
}

// verus-boundary d60879a622958e8fbaa0af204d36eff6704dc882ad4b2ff105ef8b795921c2ed Only a grant for the uploader pinned in the frozen receipt can be used by a publishing worker.
pub(super) async fn access(app: &App, uploader: &str) -> Option<String> {
    obtain(app, Some(uploader), None)
        .await
        .map(|(_, token)| token)
}

// verus-boundary 534f9c37ee98627377b97774d29f9b78e7d7b90a0e6c8c9fb6f8025e3b40d2de Fence each client exchange by majority CAS, apply zenodo_reacquire and seal the acknowledged grant for the pinned owner.
async fn obtain(
    app: &App,
    expected: Option<&str>,
    release: Option<&Document>,
) -> Option<(String, String)> {
    let oauth = app.zenodo.as_ref()?;
    let browser = app.browser.as_ref()?;
    // A different requested uploader must not induce another token exchange.
    let key = oauth.cache_key();
    let generation = auth::secret();
    if let Some(owner) = expected {
        purpose(&key, owner, &generation)?;
    }
    let grants = app.store.durable_collection(GRANTS);
    // The marker is written before the request, including on renewals. A
    // timeout or crash must never look like a pre-upgrade owner lookup.
    let mut pending =
        doc! {"_id": &key, "generation": &generation, "phase": "pending", "exchangeStarted":2};
    let pinned = match grants.find_one(doc! {"_id": &key}).await.ok()? {
        None => {
            if let Some(owner) = expected {
                pending.insert("uploader", owner);
            }
            grants.insert_one(&pending).await.ok()?;
            expected.map(str::to_owned)
        }
        Some(row) if row.get_str("phase").ok()? != "ready" => {
            let phase = row.get_str("phase").ok()?;
            let old = row.get_str("generation").ok()?;
            let uploader = if row.contains_key("uploader") {
                let id = row.get_str("uploader").ok()?;
                purpose(&key, id, old)?;
                Some(id)
            } else {
                None
            };
            if !auth::valid_state(old) {
                return None;
            }
            let unbound = phase == "pending" && row.len() == 3 && uploader.is_none();
            let witnessed = if unbound {
                super::release::observed_claim(app, release?, &key, old, EXCHANGE_TIMEOUT).await?
            } else {
                false
            };
            let refused = phase == "pending"
                && uploader.is_none()
                && row.len() == 4
                && row.get_bool("exchangeStarted").ok() == Some(true)
                && release.is_some_and(|r| {
                    r.get_str("origin").ok() == Some(browser.public_origin())
                        && r.get_str("state").ok() == Some("failed")
                        && !r.contains_key("batch")
                        && r.get_str("refusedInitial").ok()
                            == Some(&auth::sha256(&format!("{key}/{old}")))
                });
            if !policy::zenodo_reacquire(
                expected.is_none() || uploader == expected,
                refused
                    || (phase == "rejected"
                        && row.get_str("origin").ok() == Some(browser.public_origin())),
                witnessed,
                unbound,
            ) {
                let reason = match phase {
                    "pending" => "exchange_unconfirmed",
                    "paused" => "grant_paused",
                    _ => "reacquire_not_permitted",
                };
                summer::tracing::warn!(
                    event = "zenodo_grant_blocked",
                    reason,
                    request_sent = false
                );
                return None;
            }
            if let Some(id) = uploader {
                pending.insert("uploader", id);
            }
            // Compare the full observed document, including absence of fields
            // such as uploader and exchangeStarted, before contacting Zenodo.
            let cas = grants
                .replace_one(
                    doc! {"_id":&key, "$expr":{"$eq":["$$ROOT", {"$literal": &row}]}},
                    &pending,
                )
                .await
                .ok()?;
            if cas.matched_count != 1 {
                return None;
            }
            summer::tracing::info!(
                event = "zenodo_grant_recovery_claimed",
                previous = phase,
                pinned = uploader.is_some()
            );
            uploader.map(str::to_owned)
        }
        Some(row) => {
            let uploader = row.get_str("uploader").ok()?;
            if expected.is_some_and(|v| v != uploader) {
                return None;
            }
            let old = row.get_str("generation").ok()?;
            let old_context = purpose(&key, uploader, old)?;
            if let Some(token) = cached(browser, &row, &old_context) {
                return Some((uploader.to_owned(), token));
            }
            // A bad ciphertext, changed site or missing key is not proof of expiry.
            let replace_after: u64 =
                browser.open(&format!("{old_context}/renew"), row.get_str("renew").ok()?)?;
            if policy::unexpired(replace_after, identity::now()) {
                return None;
            }
            pending.insert("uploader", uploader);
            let cas = grants
                .replace_one(
                    doc! {
                        "_id": &key, "uploader": uploader, "generation": old, "phase": "ready"
                    },
                    &pending,
                )
                .await
                .ok()?;
            if cas.matched_count != 1 {
                return None;
            }
            Some(uploader.to_owned())
        }
    };
    // A crash, timeout, invalid identity or ambiguous commit leaves the claim
    // blocked. No elapsed time alone can turn a pending claim into a retry.
    let (uploader, token, until, replace_after) = match exchange(oauth, pinned.as_deref()).await {
        Some(Exchange::Granted(id, token, until, after)) => (id, token, until, after),
        Some(Exchange::InvalidClient) => {
            grants
                .update_one(
                    pending,
                    doc! {"$set":{"phase":"rejected","origin":browser.public_origin()}},
                )
                .await
                .ok()?;
            return None;
        }
        None => {
            summer::tracing::warn!(event = "zenodo_grant_unconfirmed");
            return None;
        }
    };
    let context = purpose(&key, &uploader, &generation)?;
    let sealed = browser.seal(&context, &token, until);
    // This separate, authenticated renewal time contains no credential.
    let renewal = browser.seal(&format!("{context}/renew"), replace_after, u64::MAX);
    let stored = grants
        .update_one(
            pending,
            doc! {"$set":{
                "phase":"ready", "uploader":&uploader, "grant":sealed, "renew":renewal, "fingerprint":auth::sha256(&token)
            },"$unset":{"exchangeStarted":""}},
        )
        .await
        .ok()?;
    if stored.matched_count != 1 || !policy::unexpired(until, identity::now()) {
        return None;
    }
    summer::tracing::info!(event = "zenodo_grant_ready");
    Some((uploader, token))
}

// verus-boundary 679fcbcd3de74815630c77f76184e5a2d836c2b0a45ec96adf0ecaf25e7ca344 Read the majority-committed grant and check the exact sealed bearer and expiry without invoking the provider.
pub(super) async fn current(app: &App, uploader: &str, token: &str) -> bool {
    let (Some(oauth), Some(browser)) = (&app.zenodo, &app.browser) else {
        return false;
    };
    let key = oauth.cache_key();
    let Ok(Some(row)) = app
        .store
        .durable_collection(GRANTS)
        .find_one(doc! {
            "_id":&key, "uploader":uploader, "phase":"ready", "fingerprint":auth::sha256(token)
        })
        .await
    else {
        return false;
    };
    row.get_str("generation")
        .ok()
        .and_then(|g| purpose(&key, uploader, g))
        .and_then(|context| cached(browser, &row, &context))
        .as_deref()
        == Some(token)
}

// verus-boundary fab6a2ebd3f6b75f5779e8db7b8efe6d56705962f5b349ae581e32d97ad737e5 Invalidate only the rejected bearer, distinguishing a renewable 401 from a forbidden operation and preserving any later grant.
pub(super) async fn invalidate(app: &App, token: &str, status: u16) -> bool {
    let (Some(oauth), Some(browser)) = (&app.zenodo, &app.browser) else {
        return false;
    };
    let phase = if policy::zenodo_bearer_rejected(status) {
        "rejected"
    } else {
        "paused"
    };
    match app
        .store
        .durable_collection(GRANTS)
        .update_one(
            doc! {
                "_id":oauth.cache_key(), "phase":"ready", "fingerprint":auth::sha256(token)
            },
            doc! {"$set":{"phase":phase,"origin":browser.public_origin()}, "$unset":{"grant":"","renew":"","fingerprint":""}},
        )
        .await
    {
        Ok(saved) => saved.matched_count == 1,
        Err(_) => {
            summer::tracing::error!(event = "zenodo_grant_pause_unconfirmed");
            false
        }
    }
}

#[cfg(test)]
#[path = "../../tests/zenodo_grant.rs"]
mod tests;
