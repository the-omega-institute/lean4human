use super::*;
use crate::auth::{
    account_key, account_return, redirect, secret, sha256, Browser, VerifiedBrowserSession,
};
use crate::auth_policy::{self as policy, LoginReply};
use axum::{
    extract::{rejection::QueryRejection, Query},
    response::Redirect,
    Form,
};
use mongodb::{
    bson::{doc, DateTime},
    options::IndexOptions,
    Collection, IndexModel,
};
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;
use url::Url;
use utoipa::ToSchema;

const CALLBACK: &str = "/api/auth/orcid/callback";
const SCOPE: &str = "/authenticate";

struct OAuth {
    client: String,
    secret: String,
    callback: String,
    authorize: Url,
    token: Url,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Flow {
    #[serde(rename = "_id")]
    state_hash: String,
    account: String,
    session: String,
    locale: Option<String>,
    expires_at: DateTime,
}

pub(crate) struct Orcid {
    oauth: Option<OAuth>,
    flows: OnceCell<Collection<Flow>>,
}

impl Orcid {
    // verus-boundary 614637e47f3323c3b50e02d59b9c462c9462fc75b8f780a79c9be0e4c5e27f07 Reads optional client credentials and constructs the fixed production endpoints and registered browser callback.
    pub(crate) fn new(
        env: &Settings,
        browser: Option<&Browser>,
    ) -> std::result::Result<Self, Box<dyn Error>> {
        let credential = |key| env.get(key).filter(|v| !v.trim().is_empty());
        let oauth = match (
            credential("ORCID_CLIENT_ID"),
            credential("ORCID_CLIENT_SECRET"),
            browser,
        ) {
            (Some(client), Some(secret), Some(browser)) => Some(OAuth {
                client: client.clone(),
                secret: secret.clone(),
                callback: format!("{}{CALLBACK}", browser.public_origin()),
                authorize: Url::parse("https://orcid.org/oauth/authorize")?,
                token: Url::parse("https://orcid.org/oauth/token")?,
            }),
            _ => None,
        };
        Ok(Self {
            oauth,
            flows: OnceCell::new(),
        })
    }

    // verus-boundary e113bac6527539c35f5884a4a194d4f09a7f7a74cacf0b3f93645b8a65285ce4 Opens the majority-acknowledged MongoDB state collection and initializes its TTL index.
    async fn flows(app: &App) -> Result<&Collection<Flow>> {
        app.orcid
            .flows
            .get_or_try_init(|| async {
                let flows = app
                    .store
                    .durable_collection("orcidOAuthStates")
                    .clone_with_type();
                flows
                    .create_index(
                        IndexModel::builder()
                            .keys(doc! {"expiresAt": 1})
                            .options(IndexOptions::builder().expire_after(Duration::ZERO).build())
                            .build(),
                    )
                    .await?;
                Ok(flows)
            })
            .await
    }
}

// verus-boundary 522e331daa0cb5498ee30f1ee29d96f8f3a2d84cea151657a556f7015ba66ecb Registers Axum browser routes and rejects HEAD before it can consume a callback.
pub(crate) fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/account/orcid", get(status))
        .route("/api/auth/orcid/start", post(start))
        .route(CALLBACK, get(callback).head(|| async { METHOD }))
}

// verus-boundary cb6a9fbb459d80ed536f9d1d92cdb3cf85b4095a990ccf36bace35ff479e8f8a Rejects non-browser credential headers via channel and opens the issuer-bound session with the expected subject check.
pub(crate) fn browser_session<'a>(
    app: &'a App,
    headers: &HeaderMap,
) -> Result<(&'a Browser, VerifiedBrowserSession)> {
    if auth::proxy_request(headers) {
        return Err(LOGIN);
    }
    auth::verified_browser_session(app, headers)
}

#[derive(Serialize, ToSchema)]
pub(crate) struct OrcidStatus {
    enabled: bool,
    #[schema(required = true)]
    orcid: Option<String>,
    /// Credits already granted, or the current offer if this account is unlinked.
    reward: i32,
}

/// Read the signed-in account's binding even when new authorizations are disabled.
#[utoipa::path(get, path = "/api/v1/account/orcid", operation_id = "orcidStatus", security(("BrowserSession" = [])),
    params(("X-Chrono-Expected-Subject" = Option<String>, Header, description = "Percent-encoded account subject")),
    responses((status = 200, description = "Current account's ORCID iD and authorization availability", body = OrcidStatus), (status = 401, description = "Browser sign-in required"),
        (status = 409, description = "Account changed"), (status = 503, description = "Storage unavailable")))]
// verus-boundary aac90c02725a3629b7136a51a7a7f91fdc9aaacf1fb8c5957be60832a3d5ba73 Reads the current binding by the same issuer and subject key as Paper and serializes only the iD and configuration flag.
pub(crate) async fn status(
    State(app): State<App>,
    headers: HeaderMap,
) -> Result<Json<OrcidStatus>> {
    let (_, session) = browser_session(&app, &headers)?;
    let key = account_key(&session.issuer, &session.subject);
    let (orcid, reward) = match orcid_store::read(&app, &key).await? {
        Some(receipt) => (Some(receipt.orcid), receipt.reward),
        None => (None, papers::orcid_reward(&app).await?),
    };
    Ok(Json(OrcidStatus {
        enabled: app.orcid.oauth.is_some(),
        orcid,
        reward,
    }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrcidStart {
    subject: String,
}

/// Start ORCID authentication from the current account's same-origin form.
#[utoipa::path(post, path = "/api/auth/orcid/start", operation_id = "orcidStart", security(("BrowserSession" = [])),
    params(("locale" = Option<String>, Query)),
    request_body(content = OrcidStart, content_type = "application/x-www-form-urlencoded"),
    responses((status = 303, description = "Go to ORCID or return to the account page if unavailable"),
        (status = 401, description = "Browser sign-in required"), (status = 403, description = "Origin rejected"),
        (status = 409, description = "Account changed")))]
// verus-boundary 8930d3b661c84eca2595a1b23b4df975411403d3cddfad6068abc418c0d44b67 Checks Origin and setup_subject, saves a fresh session-bound state in MongoDB and builds the ORCID authorization URL.
pub(crate) async fn start(
    State(app): State<App>,
    headers: HeaderMap,
    Query(query): Query<LocaleQuery>,
    Form(form): Form<OrcidStart>,
) -> Result<Redirect> {
    let (browser, session) = browser_session(&app, &headers)?;
    browser.origin(&headers)?;
    if !policy::setup_subject(&session.subject, &form.subject) {
        return Err(ApiError(StatusCode::CONFLICT, "account_changed"));
    }
    let locale = query.locale.as_deref().and_then(registered_locale);
    let unavailable = || Redirect::to(&account_return(locale, "orcid", Some("unavailable")));
    let Some(oauth) = &app.orcid.oauth else {
        return Ok(unavailable());
    };
    let state = secret();
    let flow = Flow {
        state_hash: sha256(&state),
        account: account_key(&session.issuer, &session.subject),
        session: session.fingerprint,
        locale: locale.map(str::to_owned),
        expires_at: DateTime::from_millis(
            DateTime::now().timestamp_millis().saturating_add(600_000),
        ),
    };
    let Ok(flows) = Orcid::flows(&app).await else {
        return Ok(unavailable());
    };
    if flows.insert_one(flow).await.is_err() {
        return Ok(unavailable());
    }
    let mut url = oauth.authorize.clone();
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

// verus-boundary d45b5fb4f18f0869b0eb029fa3ac20eeb92f7f55fb63c7601f8c49d8ce51a5ed Uses the registered account language to construct a local redirect containing only the outcome.
fn account(locale: Option<&str>, result: &str) -> Response {
    redirect(&account_return(locale, "orcid", Some(result)))
}

/// Finish ORCID authentication for the initiating login and return to the account page.
#[utoipa::path(get, path = "/api/auth/orcid/callback", operation_id = "orcidCallback", security(("BrowserSession" = [])),
    params(("state" = String, Query), ("code" = Option<String>, Query), ("error" = Option<String>, Query)),
    responses((status = 302, description = "Return to the account page with the authorization outcome")))]
// verus-boundary 5430c1b6ead46f50de7363421b705cfae74ec9651945ed2de4f97eb4829c0c99 Claims one unexpired MongoDB state for this login, uses claimed_reply before exchanging a code and reports the durable binding via orcid_result.
pub(crate) async fn callback(
    State(app): State<App>,
    headers: HeaderMap,
    query: std::result::Result<Query<CallbackQuery>, QueryRejection>,
) -> Response {
    let (Ok((browser, session)), Ok(Query(query))) = (browser_session(&app, &headers), query)
    else {
        return account(None, "failed");
    };
    if headers.contains_key("origin") && browser.origin(&headers).is_err() {
        return account(None, "failed");
    }
    let Some(oauth) = &app.orcid.oauth else {
        return account(None, "unavailable");
    };
    let Some(state) = query.state.as_deref().filter(|s| auth::valid_state(s)) else {
        return account(None, "failed");
    };
    let key = account_key(&session.issuer, &session.subject);
    let Ok(flows) = Orcid::flows(&app).await else {
        return account(None, "unavailable");
    };
    let Ok(claim) = flows
        .find_one_and_delete(doc! {
            "_id": sha256(state),
            "account": &key,
            "session": &session.fingerprint,
            "expiresAt": {"$gt": DateTime::now()},
        })
        .await
    else {
        return account(None, "unavailable");
    };
    let locale = claim.as_ref().and_then(|flow| flow.locale.as_deref());
    let denied = query.error.as_deref().map(|error| error == "access_denied");
    let code = match policy::claimed_reply(claim.is_some(), denied, query.code.as_deref()) {
        LoginReply::Exchange(code) => code,
        LoginReply::Cancelled => return account(locale, "cancelled"),
        LoginReply::Failed => return account(locale, "failed"),
    };
    let id = match exchange(&app.http, oauth, code).await {
        Ok(id) => id,
        Err(result) => return account(locale, result),
    };
    let bound = orcid_store::bind(&app, &key, &id).await;
    account(locale, policy::orcid_result(bound.ok()))
}

#[derive(Deserialize)]
struct Token {
    error: Option<serde::de::IgnoredAny>,
    token_type: String,
    access_token: String,
    expires_in: u64,
    scope: String,
    orcid: String,
}

// verus-boundary e623ec9878ce402917991c417cfc8a8cb87ad65793221cff2cde6bf8180c3b06 Posts the code with the shared non-redirecting HTTP client, bounds the JSON response and checks valid_oauth_grant against the canonical Paper iD.
async fn exchange(
    http: &reqwest::Client,
    oauth: &OAuth,
    code: &str,
) -> std::result::Result<String, &'static str> {
    let mut response = http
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
        .map_err(|_| "unavailable")?;
    match response.status().as_u16() {
        200 => (),
        429 | 500..=599 => return Err("unavailable"),
        _ => return Err("failed"),
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "unavailable")? {
        if chunk.len() > 65536 - bytes.len() {
            return Err("failed");
        }
        bytes.extend_from_slice(&chunk);
    }
    let reply: Token = serde_json::from_slice(&bytes).map_err(|_| "failed")?;
    if !policy::valid_oauth_grant(
        reply.error.is_some(),
        reply.token_type.eq_ignore_ascii_case("bearer"),
        policy::valid_text(policy::Text::Bearer, reply.access_token.as_bytes()),
        reply.expires_in,
        reply.scope == SCOPE,
        papers::orcid(&reply.orcid).as_ref() == Some(&reply.orcid),
    ) {
        return Err("failed");
    }
    Ok(reply.orcid)
}

#[cfg(test)]
#[path = "../tests/orcid.rs"]
mod tests;
