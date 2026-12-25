//! A browser grants access to exactly one frozen Lean4Human submission.
//! Only the server-side submission writer may populate the edition digests.
use super::*;
use crate::auth::{account_key, account_return, redirect, sha256, Browser};
use crate::auth_policy::{self as policy, LoginReply};
use axum::{
    extract::{rejection::QueryRejection, Query},
    response::Redirect,
    Form,
};
use mongodb::bson::{self, doc, DateTime, Document};
use serde::Deserialize;
use url::Url;
use utoipa::ToSchema;

const CALLBACK: &str = "/api/auth/zenodo/callback";
const SCOPE: &str = "deposit:write deposit:actions";
const BATCHES: &str = "zenodoSubmissions";
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "zenodo_submission_changed");

pub(crate) struct OAuth {
    client: String,
    secret: String,
    callback: String,
    token: Url,
    http: reqwest::Client,
}

impl OAuth {
    // verus-boundary 32cf58f489c4765bcbb719e2d27cb4226b16637ae8a38cd6fbde93ce274f4440 Build the optional no-redirect, no-retry HTTP client and callback from the deployed site origin.
    pub(crate) fn configured(
        env: &Settings,
        browser: Option<&Browser>,
    ) -> std::result::Result<Option<Self>, &'static str> {
        let setting = |key| env.get(key).filter(|s| !s.trim().is_empty());
        let (Some(client), Some(secret), Some(browser)) = (
            setting("ZENODO_CLIENT_ID"),
            setting("ZENODO_CLIENT_SECRET"),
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
            client: client.clone(),
            secret: secret.clone(),
            callback: format!("{}{CALLBACK}", browser.public_origin()),
            token: Url::parse("https://zenodo.org/oauth/token").map_err(|_| "zenodo_config")?,
            http,
        }))
    }
}

// verus-boundary a8b587653ff391ec95129f1a65a1ced164898313e62d845cb58836c6437f9952 Mount Axum browser endpoints and reject HEAD before any state claim.
pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/auth/zenodo/start", post(start))
        .route(CALLBACK, get(callback).head(|| async { METHOD }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ZenodoStart {
    subject: String,
    /// Opaque handle supplied by the authenticated submission, never a list of URLs.
    batch: String,
}

#[derive(Deserialize)]
struct Submission {
    #[serde(rename = "_id")]
    id: String,
    account: String,
    origin: String,
    uploader: String,
    editions: Vec<String>,
}

impl Submission {
    // verus-boundary 3a2f6d22ef1b96855888e4a23c6717fe555299c0ca1d4c54a9e2281b60be10e3 Decode MongoDB fields, hash the canonical tuple and pass distinct evidence_id results to zenodo_submission.
    fn valid(&self) -> bool {
        let mut seen = std::collections::HashSet::new();
        policy::zenodo_submission(
            self.editions.len(),
            self.editions.iter().all(|edition| {
                proofs::evidence_id(proofs::EvidenceId::Digest, edition) && seen.insert(edition)
            }),
            proofs::evidence_id(
                proofs::EvidenceId::Public(self.uploader.parse::<u64>().is_ok()),
                &self.uploader,
            ),
            self.id
                == sha256(
                    &json!([self.account, self.origin, self.uploader, self.editions]).to_string(),
                ),
        )
    }

    // verus-boundary 1f07049e9d9b865b003f0b6a386cddb16066f72a305a2f8ff743603ffc0974bb Encode the immutable batch fields for the MongoDB compare-and-set filter.
    fn filter(&self) -> Document {
        doc! {"_id": &self.id, "account": &self.account, "origin": &self.origin,
        "uploader": &self.uploader, "editions": &self.editions}
    }
}

/// Start one Zenodo authorization for a previously submitted batch.
#[utoipa::path(post, path="/api/auth/zenodo/start", operation_id="zenodoStart",
    security(("BrowserSession"=[])), params(("locale"=Option<String>,Query)),
    request_body(content=ZenodoStart,content_type="application/x-www-form-urlencoded"),
    responses((status=303,description="Redirect to Zenodo or report an unavailable client"),
    (status=401,description="Browser sign-in required"),(status=403,description="Origin rejected"),
    (status=409,description="Account or submission changed"),(status=503,description="Unavailable storage")))]
// verus-boundary 4975b342f0457514cc521a97977b8fbb234648277faec8ce60482f64c77516aa Check browser origin and setup_subject, store the session-bound state digest atomically and build the fixed provider URL.
pub(crate) async fn start(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<LocaleQuery>,
    Form(form): Form<ZenodoStart>,
) -> Result<Redirect> {
    let (browser, session) = orcid::browser_session(&app, &headers)?;
    browser.origin(&headers)?;
    if !policy::setup_subject(&session.subject, &form.subject) {
        return Err(ApiError(StatusCode::CONFLICT, "account_changed"));
    }
    let locale = query.resolve()?;
    let Some(oauth) = &app.zenodo else {
        return Ok(Redirect::to(&account_return(
            Some(locale),
            "zenodo",
            Some("unavailable"),
        )));
    };
    if !auth::valid_state(&form.batch) {
        return Err(CONFLICT);
    }
    let batches = app.store.durable_collection(BATCHES);
    let account = account_key(&session.issuer, &session.subject);
    let batch: Submission = batches
        .clone_with_type()
        .find_one(doc! {
            "_id": &form.batch, "account": &account,"origin":browser.public_origin()
        })
        .await?
        .ok_or(CONFLICT)?;
    if !batch.valid() {
        return Err(CONFLICT);
    }
    // The browser receives only an encrypted handle. Its authenticated nonce
    // doubles as the one-time challenge and the callback can use Mongo's _id index.
    let now = DateTime::now();
    let expires = identity::now().saturating_add(600);
    let state = browser.seal("zenodo-state", &batch.id, expires);
    let mut filter = batch.filter();
    filter.insert(
        "$or",
        vec![
            doc! {"phase":"submitted"},
            doc! {"phase":"authorizing","oauth.expiresAt":{"$lte":now}},
        ],
    );
    let updated = batches.update_one(filter,doc!{"$set":{
        "phase":"authorizing","oauth":{
            "state":sha256(&state),"client":&oauth.client,"session":session.fingerprint,
            "locale":locale,"expiresAt":DateTime::from_millis(now.timestamp_millis().saturating_add(600_000)),
        }
    }}).await?;
    if updated.matched_count != 1 {
        return Err(CONFLICT);
    }
    let mut url = Url::parse("https://zenodo.org/oauth/authorize").expect("fixed Zenodo URL");
    url.query_pairs_mut().extend_pairs([
        ("client_id", oauth.client.as_str()),
        ("redirect_uri", &oauth.callback),
        ("response_type", "code"),
        ("scope", SCOPE),
        ("state", &state),
    ]);
    Ok(Redirect::to(url.as_str()))
}

#[derive(Deserialize)]
pub(crate) struct CallbackQuery {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct User {
    id: Value,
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

// verus-boundary fb82c54661e2ce6898a552158956037743ab696ca307002433f8ab1cab135493 Send the code once, bound the response and apply valid_oauth_grant and unexpired to the provider identity and scopes.
async fn exchange(oauth: &OAuth, code: &str, uploader: &str) -> Option<(String, u64)> {
    let issued = identity::now();
    let mut response = oauth
        .http
        .post(oauth.token.clone())
        .header("accept", "application/json")
        .form(&[
            ("client_id", oauth.client.as_str()),
            ("client_secret", &oauth.secret),
            ("grant_type", "authorization_code"),
            ("redirect_uri", &oauth.callback),
            ("code", code),
        ])
        .send()
        .await
        .ok()?;
    if response.status().as_u16() != 200 {
        return None;
    }
    let mut bytes = vec![];
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > 65536 - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    let token: Token = serde_json::from_slice(&bytes).ok()?;
    let id = &token.user.id;
    let expected =
        id.as_str() == Some(uploader) || id.as_u64().is_some_and(|n| n.to_string() == uploader);
    if !policy::valid_oauth_grant(
        token.error.is_some(),
        token.token_type.eq_ignore_ascii_case("bearer"),
        policy::valid_text(policy::Text::Bearer, token.access_token.as_bytes()),
        token.expires_in,
        matches!(
            token.scope.as_str(),
            SCOPE | "deposit:actions deposit:write"
        ),
        expected,
    ) {
        return None;
    }
    let until = issued.checked_add(token.expires_in)?;
    policy::unexpired(until, identity::now()).then_some((token.access_token, until))
}

// verus-boundary 45cd18695785bd9ed28e83c68a1fe4bb033db5adc68ecd9adcb1f1d3455d362a Build a local account redirect with only the registered locale and result.
fn result(locale: Option<&str>, outcome: &str) -> Response {
    redirect(&account_return(locale, "zenodo", Some(outcome)))
}

/// Claim a state once and commit the grant with the exact batch before returning.
#[utoipa::path(get,path="/api/auth/zenodo/callback", operation_id="zenodoCallback",
    security(("BrowserSession"=[])),params(("state"=String,Query),("code"=Option<String>,Query),("error"=Option<String>,Query)),
    responses((status=302,description="Return to the account with the handoff status only")))]
// verus-boundary 5ec613330576624290bb251eecd4337bf3c9e7a64ddf7f9298397cc83a458e59 Atomically consume the MongoDB state, run claimed_reply and bind the encrypted grant to the unchanged submission.
pub(crate) async fn callback(
    State(app): State<App>,
    headers: HeaderMap,
    query: std::result::Result<Query<CallbackQuery>, QueryRejection>,
) -> Response {
    let (Some(oauth), Ok((browser, session)), Ok(Query(query))) =
        (&app.zenodo, orcid::browser_session(&app, &headers), query)
    else {
        return result(None, "failed");
    };
    if headers.contains_key("origin") && browser.origin(&headers).is_err() {
        return result(None, "failed");
    }
    let Some(state) = query.state.as_deref().filter(|s| s.len() <= 512) else {
        return result(None, "failed");
    };
    let Some(id) = browser.open::<String>("zenodo-state", state) else {
        return result(None, "failed");
    };
    let batches = app.store.durable_collection(BATCHES);
    let claim = sha256(state);
    let row = batches.find_one_and_update(doc! {
        "_id":&id,"account":account_key(&session.issuer,&session.subject),"origin": browser.public_origin(),
        "phase":"authorizing","oauth.client":&oauth.client,"oauth.state":&claim,
        "oauth.session":&session.fingerprint,"oauth.expiresAt":{"$gt":DateTime::now()},
    },doc!{"$set":{"phase":"exchanging","claim":&claim},"$unset":{"oauth":""}}).await;
    let Ok(Some(row)) = row else {
        return result(None, "failed");
    };
    let locale = row
        .get_document("oauth")
        .ok()
        .and_then(|d| d.get_str("locale").ok())
        .and_then(registered_locale);
    let Ok(batch) = bson::deserialize_from_document::<Submission>(row) else {
        return result(locale, "failed");
    };
    if !batch.valid() {
        return result(locale, "failed");
    }
    let mut filter = batch.filter();
    filter.extend(doc! {"phase":"exchanging","claim":&claim});
    let denied = query.error.as_deref().map(|s| s == "access_denied");
    let mut update = doc! {};
    let status = match policy::claimed_reply(true, denied, query.code.as_deref()) {
        LoginReply::Exchange(code) => match exchange(oauth, code, &batch.uploader).await {
            Some((token, until)) => {
                let purpose = format!("zenodo/{}/{}", sha256(&oauth.client), batch.id);
                update.insert("grant", browser.seal(&purpose, token, until));
                "authorized"
            }
            None => "unverified",
        },
        LoginReply::Cancelled => "cancelled",
        LoginReply::Failed => "failed",
    };
    update.insert("phase", status);
    match batches
        .update_one(filter, doc! {"$set":update,"$unset":{"claim":""}})
        .await
    {
        Ok(written) if written.matched_count == 1 => result(locale, status),
        _ => result(locale, "unavailable"),
    }
}

#[cfg(test)]
#[path = "../tests/zenodo.rs"]
mod tests;
