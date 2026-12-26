//! The platform's confidential client owns one grant across workers and submissions.
//! Only an acknowledged, expired grant may be replaced. A pending exchange has no lease.
use crate::{
    auth::{self, Browser},
    auth_policy as policy, identity, proofs, repository_policy, App, Settings,
};
use mongodb::bson::{doc, Document};
use serde::Deserialize;
use std::time::Duration;

const GRANTS: &str = "zenodoClientGrants";
const SCOPE: &str = "deposit:write deposit:actions";
const TOKEN_URL: &str = "https://zenodo.org/oauth/token";

pub(crate) struct OAuth {
    client: String,
    sandbox: bool,
    secret: String,
    http: reqwest::Client,
    #[cfg(test)]
    endpoint: Option<url::Url>,
}

impl OAuth {
    // verus-boundary 40c3d19175c027b7344d3895bde3a8e4f3e9914da898d006419add629f4504c3 Isolate application grants by provider and client ID.
    fn cache_key(&self) -> String {
        if self.sandbox {
            auth::sha256(&format!("sandbox:{}", self.client))
        } else {
            auth::sha256(&self.client)
        }
    }
    // verus-boundary b9216d5791d4e570d4d14623fb15cce7fa7c8b788ae48543ac6bfc1c1105f204 Read platform settings and build the no-proxy, no-redirect, no-retry client only with an available sealing key.
    pub(crate) fn configured(
        env: &Settings,
        browser: Option<&Browser>,
    ) -> std::result::Result<Option<Self>, &'static str> {
        let setting = |key: &str| env.get(key).filter(|s| !s.trim().is_empty());
        let sandbox =
            browser.is_some_and(|b| b.public_origin() == "https://just-for-staging.lean4human.org");
        let (Some(client), Some(secret), Some(_)) = (
            setting(if sandbox {
                "ZENODO_SANDBOX_CLIENT_ID"
            } else {
                "ZENODO_CLIENT_ID"
            }),
            setting(if sandbox {
                "ZENODO_SANDBOX_CLIENT_SECRET"
            } else {
                "ZENODO_CLIENT_SECRET"
            }),
            browser,
        ) else {
            return Ok(None);
        };
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| "zenodo_http_client")?;
        Ok(Some(Self {
            sandbox,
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

// verus-boundary 7150651b0ba50748cb22685a134d319c856f81ad06ff40ec65e356aad6d3a95c POST one client_credentials form, bound the JSON with body_fits and apply valid_oauth_grant to the owner, token, scopes and lifetime.
async fn exchange(oauth: &OAuth, expected: Option<&str>) -> Option<(String, String, u64, u64)> {
    #[cfg(not(test))]
    let endpoint = if oauth.sandbox {
        "https://sandbox.zenodo.org/oauth/token"
    } else {
        TOKEN_URL
    };
    #[cfg(test)]
    let endpoint = oauth.endpoint.as_ref()?.as_str();
    let issued = identity::now();
    let mut response = oauth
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
        .await
        .ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if !repository_policy::body_fits(bytes.len(), chunk.len(), 65536) {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    let reply: Token = serde_json::from_slice(&bytes).ok()?;
    let id = &reply.user.id;
    let uploader = if let Some(n) = id.as_u64() {
        n.to_string()
    } else {
        id.as_str()?.to_owned()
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
        return None;
    }
    // Stop using the token by the earliest expiry. Never issue its replacement
    // before the latest expiry, accounting for the clock's one-second resolution.
    let received = identity::now();
    let until = issued.checked_add(reply.expires_in)?;
    let replace_after = received.checked_add(reply.expires_in)?.checked_add(1)?;
    policy::unexpired(until, received).then_some((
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

// verus-boundary 1ff94a69dcd16a1d778ddabb099f9b0531d01085bcecb6e3c36ceb3b6ebcac70 Register the verified application owner without returning the bearer to the edition endpoint.
pub(super) async fn owner(app: &App) -> Option<String> {
    obtain(app, None).await.map(|(owner, _)| owner)
}

// verus-boundary 7a27d70caa68f87c7314440a09198af06ce93df912ed240d560100ebb5393c57 Only a grant for the uploader pinned in the frozen receipt can be used by a publishing worker.
pub(super) async fn access(app: &App, uploader: &str) -> Option<String> {
    obtain(app, Some(uploader)).await.map(|(_, token)| token)
}

// verus-boundary c88b876ce06a683893e6fbc689570fb7079888e40a2bb95957a2f0739a39fa5e Serialize the first owner lookup and all renewals by client, then seal a single acknowledged grant for that same owner.
async fn obtain(app: &App, expected: Option<&str>) -> Option<(String, String)> {
    let oauth = app.zenodo.as_ref()?;
    let browser = app.browser.as_ref()?;
    // A different requested uploader must not induce another token exchange.
    let key = oauth.cache_key();
    let generation = auth::secret();
    if let Some(owner) = expected {
        purpose(&key, owner, &generation)?;
    }
    let grants = app.store.durable_collection(GRANTS);
    let mut pending = doc! {"_id": &key, "generation": &generation, "phase": "pending"};
    let pinned = match grants.find_one(doc! {"_id": &key}).await.ok()? {
        None => {
            if let Some(owner) = expected {
                pending.insert("uploader", owner);
            }
            grants.insert_one(&pending).await.ok()?;
            expected.map(str::to_owned)
        }
        Some(row) => {
            let uploader = row.get_str("uploader").ok()?;
            if row.get_str("phase").ok()? != "ready" || expected.is_some_and(|v| v != uploader) {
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
    let (uploader, token, until, replace_after) = exchange(oauth, pinned.as_deref()).await?;
    let context = purpose(&key, &uploader, &generation)?;
    let sealed = browser.seal(&context, &token, until);
    // This separate, authenticated renewal time contains no credential.
    let renewal = browser.seal(&format!("{context}/renew"), replace_after, u64::MAX);
    let stored = grants
        .update_one(
            pending,
            doc! {"$set":{
                "phase":"ready", "uploader":&uploader, "grant":sealed, "renew":renewal, "fingerprint":auth::sha256(&token)
            }},
        )
        .await
        .ok()?;
    (stored.matched_count == 1 && policy::unexpired(until, identity::now()))
        .then_some((uploader, token))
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

// verus-boundary 02a9d24de81c68bb5424ee5c8f1a1911a375f6759922baa9aa850972edea7483 Pause the matching bearer on a provider authorization failure without revoking a later token or retaining ciphertext.
pub(super) async fn invalidate(app: &App, token: &str) {
    let Some(oauth) = &app.zenodo else {
        return;
    };
    if app
        .store
        .durable_collection(GRANTS)
        .update_one(
            doc! {
                "_id":oauth.cache_key(), "phase":"ready", "fingerprint":auth::sha256(token)
            },
            doc! {"$set":{"phase":"paused"}, "$unset":{"grant":"","renew":"","fingerprint":""}},
        )
        .await
        .is_err()
    {
        summer::tracing::error!(event = "zenodo_grant_pause_unconfirmed");
    }
}

#[cfg(test)]
#[path = "../../tests/zenodo_grant.rs"]
mod tests;
