mod personal;
pub mod service_setup;
pub(crate) use personal::account_assertion;

use super::*;
use crate::identity::{endpoint, now, one, Keys, BAD};
use axum::{
    extract::Query,
    http::{
        header::{LOCATION, SET_COOKIE},
        Method,
    },
};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
    Engine,
};
use mongodb::bson::{doc, DateTime};
use ring::{
    aead, digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;
use url::Url;

const DISCOVERY: &str = "https://api.nyxid.ai/.well-known/openid-configuration";
const ORG_LOGIN: ApiError = ApiError(StatusCode::UNAUTHORIZED, "organization_sign_in_required");
const ORG_DOWN: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "organization_unavailable");
pub(crate) const IDENTITY_HEADER: &str = "x-nyxid-identity-token";
pub(crate) const DELEGATION_HEADER: &str = "x-nyxid-delegation-token";
pub struct Browser {
    pub discovery: Url,
    origin: String,
    client: String,
    secret: String,
    key: aead::LessSafeKey,
    provider: OnceCell<Provider>,
    keys: Keys,
}
#[derive(Deserialize)]
struct Provider {
    issuer: String,
    authorization_endpoint: Url,
    token_endpoint: Url,
    jwks_uri: Url,
    introspection_endpoint: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct User {
    pub subject: String,
    pub name: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Session {
    user: User,
    grant: Option<String>,
    #[serde(default)]
    issuer: Option<String>,
}
fn random<const N: usize>() -> [u8; N] {
    let mut data = [0; N];
    SystemRandom::new()
        .fill(&mut data)
        .expect("system randomness");
    data
}
pub(crate) fn secret() -> String {
    B64.encode(random::<32>())
}
pub(crate) fn sha256(value: &str) -> String {
    B64.encode(digest::digest(&digest::SHA256, value.as_bytes()))
}
fn account(lang: Option<&str>, status: Option<&str>) -> String {
    account_return(lang, "auth", status)
}
pub(crate) fn account_return(lang: Option<&str>, parameter: &str, status: Option<&str>) -> String {
    let lang = lang
        .and_then(registered_locale)
        .unwrap_or(&LOCALES.default_locale);
    format!(
        "/{lang}/account{}",
        status
            .map(|s| format!("?{parameter}={s}"))
            .unwrap_or_default()
    )
}
pub(crate) fn redirect(url: &str) -> Response {
    (StatusCode::FOUND, [(LOCATION, url)], "").into_response()
}
fn cookie(r: &mut Response, value: String) {
    r.headers_mut()
        .append(SET_COOKIE, value.parse().expect("ASCII cookie"));
}
impl Browser {
    pub fn new(env: &Settings) -> std::result::Result<Option<Self>, Box<dyn Error>> {
        if !env.keys().any(|k| k.starts_with("NYXID_OAUTH_")) {
            return Ok(None);
        }
        let field = |k: &str| {
            env.get(k)
                .filter(|v| !v.trim().is_empty())
                .cloned()
                .ok_or(format!("missing {k}"))
        };
        let origin = endpoint(&field("PUBLIC_BASE_URL")?, true)?;
        if origin.path() != "/" {
            return Err("PUBLIC_BASE_URL must be an origin".into());
        }
        let discovery = endpoint(
            env.get("NYXID_OAUTH_DISCOVERY_URL")
                .map_or(DISCOVERY, String::as_str),
            false,
        )?;
        let key = STANDARD.decode(field("NYXID_OAUTH_ENCRYPTION_KEY")?)?;
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, &key)
            .map_err(|_| "invalid encryption key length")?;
        Ok(Some(Self {
            origin: origin.origin().ascii_serialization(),
            client: field("NYXID_OAUTH_CLIENT_ID")?,
            secret: field("NYXID_OAUTH_CLIENT_SECRET")?,
            discovery,
            key: aead::LessSafeKey::new(key),
            provider: OnceCell::new(),
            keys: Keys::new(),
        }))
    }
    async fn provider(&self, http: &reqwest::Client) -> Result<&Provider> {
        self.provider
            .get_or_try_init(|| async {
                let p: Provider = http
                    .get(self.discovery.clone())
                    .send()
                    .await
                    .map_err(|_| BAD)?
                    .error_for_status()
                    .map_err(|_| BAD)?
                    .json()
                    .await
                    .map_err(|_| BAD)?;
                for s in [
                    p.issuer.as_str(),
                    p.authorization_endpoint.as_str(),
                    p.token_endpoint.as_str(),
                    p.jwks_uri.as_str(),
                ] {
                    endpoint(s, false).map_err(|_| BAD)?;
                }
                Ok(p)
            })
            .await
    }
    fn hosted(&self) -> bool {
        self.discovery.as_str() == DISCOVERY
    }
    fn aad(&self, purpose: &str) -> aead::Aad<Vec<u8>> {
        aead::Aad::from(
            serde_json::to_vec(&(&self.origin, &self.client, &self.discovery, purpose)).unwrap(),
        )
    }
    fn seal<T: Serialize>(&self, purpose: &str, data: T, expires: u64) -> String {
        let nonce = random::<12>();
        let mut bytes = serde_json::to_vec(&(expires, data)).unwrap();
        self.key
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                self.aad(purpose),
                &mut bytes,
            )
            .unwrap();
        B64.encode([nonce.as_slice(), &bytes].concat())
    }
    fn open<T: serde::de::DeserializeOwned>(&self, purpose: &str, value: &str) -> Option<T> {
        let mut bytes = B64.decode(value).ok()?;
        if bytes.len() < 28 {
            return None;
        }
        let (nonce, body) = bytes.split_at_mut(12);
        let plain = self
            .key
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(nonce).ok()?,
                self.aad(purpose),
                body,
            )
            .ok()?;
        let (exp, data): (u64, T) = serde_json::from_slice(plain).ok()?;
        (exp > now()).then_some(data)
    }
    fn prefix(&self) -> &str {
        if self.origin.starts_with("https://") {
            "__Host-chrono-"
        } else {
            "chrono-"
        }
    }
    fn cookie(&self, purpose: &str, value: &str, age: u64) -> String {
        let secure = if self.origin.starts_with("https://") {
            "; Secure"
        } else {
            ""
        };
        format!(
            "{}{purpose}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{secure}",
            self.prefix()
        )
    }
    fn cookies<'a>(&self, h: &'a HeaderMap) -> impl Iterator<Item = (&'a str, &'a str)> {
        h.get_all("cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|s| s.split(';'))
            .filter_map(|p| p.trim().split_once('='))
    }
    fn cookie_value<'a>(&self, h: &'a HeaderMap, purpose: &str) -> Option<&'a str> {
        let key = format!("{}{purpose}", self.prefix());
        let mut matches = self.cookies(h).filter(|(k, _)| *k == key);
        let (_, value) = matches.next()?;
        if matches.next().is_some() || value.len() > 4096 {
            return None;
        }
        Some(value)
    }
    fn read<T: serde::de::DeserializeOwned>(&self, h: &HeaderMap, purpose: &str) -> Option<T> {
        self.open(purpose, self.cookie_value(h, purpose)?)
    }
    pub(crate) fn origin(&self, h: &HeaderMap) -> Result<()> {
        if one(h, "origin")? != Some(&self.origin) {
            return Err(ApiError(StatusCode::FORBIDDEN, "invalid_origin"));
        }
        Ok(())
    }
    pub(crate) fn public_origin(&self) -> &str {
        &self.origin
    }
    fn callback(&self) -> String {
        format!("{}/api/auth/nyxid/callback", self.origin)
    }
    fn flows(&self, h: &HeaderMap) -> Vec<String> {
        let prefix = format!("{}flow-", self.prefix());
        self.cookies(h)
            .filter_map(|(k, _)| k.strip_prefix(&prefix))
            .filter(|s| valid_state(s))
            .map(|s| format!("flow-{s}"))
            .collect()
    }
}
pub(crate) fn valid_state(s: &str) -> bool {
    s.len() == 43
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}
pub(crate) const AUTHORIZE_PATH: &str = "/api/auth/nyxid/authorize";

// Older, still-live PKCE flows contain the first three tuple members.
#[derive(Deserialize, Serialize)]
struct LoginFlow(String, String, Option<String>, #[serde(default)] bool);

pub async fn login(State(a): State<App>, Query(q): Query<HashMap<String, String>>) -> Response {
    let lang = q.get("lang").map(String::as_str);
    let Some(b) = &a.browser else {
        return redirect(&account(lang, Some("unavailable")));
    };
    // Establish the callback origin before issuing its host-only flow cookie.
    let lang = lang
        .and_then(registered_locale)
        .unwrap_or(&LOCALES.default_locale);
    let destination = if q.get("returnTo").map(String::as_str) == Some("agent-activity") {
        "&returnTo=agent-activity"
    } else {
        ""
    };
    redirect(&format!(
        "{}{AUTHORIZE_PATH}?lang={lang}{destination}",
        b.origin
    ))
}

pub async fn authorize(
    State(a): State<App>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let lang = q.get("lang").map(String::as_str);
    let unavailable = || redirect(&account(lang, Some("unavailable")));
    let Some(b) = &a.browser else {
        return unavailable();
    };
    let Ok(provider) = b.provider(&a.http).await else {
        return unavailable();
    };
    let state = secret();
    let nonce = secret();
    let verifier = secret();
    let challenge = sha256(&verifier);
    let mut url = provider.authorization_endpoint.clone();
    url.query_pairs_mut().extend_pairs([
        ("client_id", b.client.as_str()),
        ("response_type", "code"),
        ("scope", "openid profile"),
        ("redirect_uri", &b.callback()),
        ("state", &state),
        ("nonce", &nonce),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    let mut r = redirect(url.as_str());
    let purpose = format!("flow-{state}");
    let flows = b.flows(&h);
    for f in flows.iter().take(flows.len().saturating_sub(3)) {
        cookie(&mut r, b.cookie(f, "", 0));
    }
    let flow = b.seal(
        &purpose,
        LoginFlow(
            nonce,
            verifier,
            lang.and_then(registered_locale).map(str::to_owned),
            q.get("returnTo").map(String::as_str) == Some("agent-activity"),
        ),
        now() + 600,
    );
    cookie(&mut r, b.cookie(&purpose, &flow, 600));
    r
}
#[derive(Deserialize)]
struct Tokens {
    id_token: String,
    access_token: String,
    expires_in: Option<u64>,
    token_type: String,
}
async fn exchange(
    a: &App,
    b: &Browser,
    code: &str,
    verifier: &str,
    nonce: &str,
    response_issuer: Option<&str>,
) -> Result<String> {
    let p = b.provider(&a.http).await?;
    if response_issuer.is_some_and(|issuer| issuer != p.issuer) {
        return Err(BAD);
    }
    let tok: Tokens = a
        .http
        .post(p.token_endpoint.clone())
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &b.callback()),
            ("client_id", &b.client),
            ("client_secret", &b.secret),
            ("code_verifier", verifier),
        ])
        .send()
        .await
        .map_err(|_| BAD)?
        .error_for_status()
        .map_err(|_| BAD)?
        .json()
        .await
        .map_err(|_| BAD)?;
    if !tok.token_type.eq_ignore_ascii_case("bearer") || tok.access_token.is_empty() {
        return Err(BAD);
    }
    let c = b
        .keys
        .claims(
            &a.http,
            &p.jwks_uri,
            &p.issuer,
            &[&b.client],
            &tok.id_token,
            false,
        )
        .await?;
    let sub = c["sub"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 255)
        .ok_or(BAD)?;
    if !access_policy::login_claims(
        c["nonce"] == nonce,
        c["iat"].as_u64(),
        now(),
        c.get("azp").map(|v| v == &b.client),
        c["aud"].as_array().is_some_and(|aud| aud.len() > 1),
    ) {
        return Err(BAD);
    }
    if c.get("at_hash").is_some_and(|v| {
        v != &B64
            .encode(&digest::digest(&digest::SHA256, tok.access_token.as_bytes()).as_ref()[..16])
    }) {
        return Err(BAD);
    }
    let now = now();
    let until = access_policy::session_end(c["exp"].as_u64().ok_or(BAD)?, now);
    if until <= now {
        return Err(BAD);
    }
    let user = User {
        subject: sub.into(),
        name: c["name"].as_str().map(|s| s.chars().take(120).collect()),
    };
    let id = secret();
    let exp = until.min(now.saturating_add(tok.expires_in.unwrap_or(3600)));
    let cipher = b.seal(&format!("grant:{sub}:{id}"), tok.access_token, exp);
    let grant=async{a.store.grants().await?.insert_one(doc!{"_id":&id,"subject":sub,"ciphertext":cipher,"expiresAt":DateTime::from_millis(exp as i64 *1000)}).await?;Ok::<_,ApiError>(id)}.await.ok();
    Ok(b.cookie(
        "session",
        &b.seal(
            "session",
            Session {
                user,
                grant,
                issuer: Some(p.issuer.clone()),
            },
            until,
        ),
        until - now,
    ))
}
pub async fn callback(
    State(a): State<App>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let Some(b) = &a.browser else {
        return redirect(&account(None, Some("unavailable")));
    };
    let Some(state) = q.get("state").filter(|v| valid_state(v)) else {
        return redirect(&account(None, Some("failed")));
    };
    let purpose = format!("flow-{state}");
    let Some(LoginFlow(nonce, verifier, lang, activity)) = b.read(&h, &purpose) else {
        return redirect(&account(None, Some("failed")));
    };
    let lang = lang.as_deref();
    let mut r = match (q.get("error"), q.get("code")) {
        (None, Some(code)) => {
            match exchange(
                &a,
                b,
                code,
                &verifier,
                &nonce,
                q.get("iss").map(String::as_str),
            )
            .await
            {
                Ok(session) => {
                    let mut destination = account(lang, None);
                    if activity {
                        destination.push_str("/agent-activity");
                    }
                    let mut r = redirect(&destination);
                    cookie(&mut r, session);
                    r
                }
                Err(_) => redirect(&account(lang, Some("failed"))),
            }
        }
        (Some(e), _) if e == "access_denied" => redirect(&account(lang, Some("cancelled"))),
        _ => redirect(&account(lang, Some("failed"))),
    };
    cookie(&mut r, b.cookie(&purpose, "", 0));
    r
}
fn expected(a: &App, h: &HeaderMap, subject: Option<&str>, proxy: bool) -> Result<()> {
    let browser = a.browser.as_ref().is_some_and(Browser::hosted);
    expected_subject(h, subject, proxy, browser)
}
pub(crate) fn expected_subject(
    h: &HeaderMap,
    subject: Option<&str>,
    proxy: bool,
    browser: bool,
) -> Result<()> {
    let Some(value) = one(h, "x-chrono-expected-subject")? else {
        return Ok(());
    };
    let matches = access_policy::expected_account(
        value.is_empty(),
        subject.is_some(),
        subject.is_some_and(|s| !value.is_empty() && value == encoded_subject(s)),
        proxy,
        browser,
    );
    if matches {
        Ok(())
    } else {
        Err(ApiError(StatusCode::CONFLICT, "account_changed"))
    }
}
fn encoded_subject(subject: &str) -> String {
    subject
        .bytes()
        .map(|c| {
            if c.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&c) {
                (c as char).to_string()
            } else {
                format!("%{c:02X}")
            }
        })
        .collect()
}

pub(crate) struct VerifiedBrowserSession {
    pub issuer: String,
    pub subject: String,
    pub fingerprint: String,
}

pub(crate) fn verified_browser_session<'a>(
    app: &'a App,
    headers: &HeaderMap,
) -> Result<(&'a Browser, VerifiedBrowserSession)> {
    if headers.contains_key("authorization") || headers.contains_key("x-nyxid-identity-token") {
        return Err(LOGIN);
    }
    let browser = app.browser.as_ref().ok_or(LOGIN)?;
    let session_cookie = browser.cookie_value(headers, "session").ok_or(LOGIN)?;
    let session: Session = browser.open("session", session_cookie).ok_or(LOGIN)?;
    let subject = session.user.subject;
    if one(headers, "x-chrono-expected-subject")?
        .is_some_and(|value| value != encoded_subject(&subject))
    {
        return Err(ApiError(StatusCode::CONFLICT, "account_changed"));
    }
    let issuer = session.issuer.ok_or(ApiError(
        StatusCode::UNAUTHORIZED,
        "reauthentication_required",
    ))?;
    Ok((
        browser,
        VerifiedBrowserSession {
            issuer,
            subject,
            fingerprint: sha256(session_cookie),
        },
    ))
}
pub async fn session(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>> {
    let s = a
        .browser
        .as_ref()
        .and_then(|b| b.read::<Session>(&h, "session"));
    expected(&a, &h, s.as_ref().map(|s| s.user.subject.as_str()), false)?;
    Ok(Json(
        json!({"enabled":a.browser.is_some(),"hostedNyxID":a.browser.as_ref().is_some_and(Browser::hosted),"user":s.map(|s|s.user)}),
    ))
}
pub async fn logout(State(a): State<App>, h: HeaderMap) -> Result<Response> {
    let mut r = Json(json!({"enabled":a.browser.is_some(),"user":null})).into_response();
    let session = a
        .browser
        .as_ref()
        .and_then(|b| b.read::<Session>(&h, "session"));
    if let Some(b) = &a.browser {
        b.origin(&h)?;
    }
    expected(
        &a,
        &h,
        session.as_ref().map(|s| s.user.subject.as_str()),
        false,
    )?;
    if let Some(b) = &a.browser {
        if let Some(Session {
            user,
            grant: Some(id),
            ..
        }) = session
        {
            a.store
                .grants()
                .await
                .map_err(|_| ORG_DOWN)?
                .delete_one(doc! {"_id":id,"subject":user.subject})
                .await
                .map_err(|_| ORG_DOWN)?;
        }
        for f in b.flows(&h) {
            cookie(&mut r, b.cookie(&f, "", 0));
        }
        cookie(&mut r, b.cookie("session", "", 0));
    }
    Ok(r)
}
enum ProxyCredential {
    Bearer(String),
    Delegated(String),
}

#[derive(Serialize)]
pub struct Actor {
    #[serde(flatten)]
    pub user: User,
    pub kind: &'static str,
    #[serde(skip)]
    pub(crate) permission_claims: Option<Value>,
    #[serde(skip)]
    token: Option<ProxyCredential>,
    #[serde(skip)]
    grant: Option<String>,
}
fn browser_actor(a: &App, h: &HeaderMap, write: bool) -> Result<Option<Actor>> {
    let Some((browser, session)) = a
        .browser
        .as_ref()
        .and_then(|b| b.read::<Session>(h, "session").map(|session| (b, session)))
    else {
        return Ok(None);
    };
    if write {
        browser.origin(h)?;
    }
    Ok(Some(Actor {
        user: session.user,
        kind: "browser",
        permission_claims: None,
        token: None,
        grant: session.grant,
    }))
}

/// Identifies the organization and publisher for this request's idempotency namespace.
pub(crate) struct PublicationPublisher<'a> {
    organization: &'a Option<String>,
    subject: String,
}

impl PublicationPublisher<'_> {
    pub(crate) fn subject(&self) -> &str {
        &self.subject
    }

    pub(crate) fn request_key(&self, key: &str) -> serde_json::Result<String> {
        serde_json::to_string(&(self.organization, &self.subject, key))
    }
}

pub(crate) async fn publication_publisher<'a>(
    a: &'a App,
    headers: &HeaderMap,
) -> Result<PublicationPublisher<'a>> {
    let caller = publisher(a, headers, Method::POST, &permissions::PUBLISH_PROBLEMS).await?;
    Ok(PublicationPublisher {
        organization: &a.organization_id,
        subject: caller.subject,
    })
}

pub async fn publisher(
    a: &App,
    h: &HeaderMap,
    method: Method,
    action: &permissions::Action,
) -> Result<User> {
    let org = a.organization_id.as_deref().ok_or(ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "publishing_unconfigured",
    ))?;
    // Browser publishers bind the expected subject for every configured OIDC issuer.
    let actor = if direct_bearer_request(h) {
        action_actor(a, h, &method, Some(action))
            .await?
            .ok_or(LOGIN)?
    } else {
        let actor = request_actor(a, h, &method, true).await?.ok_or(LOGIN)?;
        expected_subject(
            h,
            Some(&actor.user.subject),
            actor.kind == "proxy",
            actor.kind == "browser",
        )?;
        actor
    };
    let allowed = if actor.kind == "service_account" {
        permissions::service_account_allowed(a, &actor, org, action).await?
    } else {
        let token = actor.verified_token(a).await?;
        let role = org_role(a, org, &token).await?.ok_or(DENIED)?;
        permissions::allowed(
            a,
            org,
            actor.organization_principal(&role),
            action,
            actor.permission_claims.as_ref(),
        )
        .await?
    };
    crate::publication_policy::admitted_publisher(allowed, actor.user).ok_or(DENIED)
}

fn direct_bearer_request(h: &HeaderMap) -> bool {
    h.contains_key("authorization")
        && !h.contains_key(IDENTITY_HEADER)
        && !h.contains_key(DELEGATION_HEADER)
}

async fn service_account_actor(a: &App, token: &str, required_scope: &str) -> Result<Actor> {
    let browser = a.browser.as_ref().ok_or(BAD)?;
    let provider = browser.provider(&a.http).await?;
    let claims = browser
        .keys
        .claims(
            &a.http,
            &provider.jwks_uri,
            &provider.issuer,
            &[&provider.issuer],
            token,
            false,
        )
        .await?;
    if !access_policy::service_token(
        claims["sa"] == true,
        claims["token_type"] == "access",
        claims["exp"].as_u64(),
        now(),
    ) {
        return Err(BAD);
    }
    let subject = claims["sub"]
        .as_str()
        .filter(|subject| permissions::service_account_id(subject))
        .ok_or(BAD)?;
    if !claims["scope"].as_str().is_some_and(|scope| {
        scope
            .split_ascii_whitespace()
            .any(|name| name == required_scope)
    }) {
        return Err(DENIED);
    }
    let user = User {
        subject: subject.into(),
        name: None,
    };
    let profile = verify_userinfo(a, &user, token).await?;
    Ok(Actor {
        user,
        kind: "service_account",
        permission_claims: Some(profile),
        token: None,
        grant: None,
    })
}

fn proxy_request(h: &HeaderMap) -> bool {
    h.contains_key(IDENTITY_HEADER)
        || h.contains_key("authorization")
        || h.contains_key(DELEGATION_HEADER)
}

async fn proxy_user(a: &App, h: &HeaderMap) -> Result<(User, Value)> {
    if !h.contains_key(IDENTITY_HEADER) {
        return Err(BAD);
    }
    let c = a.identity.verify(&a.http, h).await?;
    let user = User {
        subject: c["sub"].as_str().unwrap().into(),
        name: c["name"].as_str().map(|s| s.chars().take(120).collect()),
    };
    Ok((user, c))
}

fn valid_token(token: &str) -> Result<&str> {
    if !token.is_empty()
        && token.len() <= 16384
        && token.bytes().all(|c| c.is_ascii_graphic() && c != b',')
    {
        Ok(token)
    } else {
        Err(BAD)
    }
}

fn forwarded_bearer(h: &HeaderMap) -> Result<Option<&str>> {
    one(h, "authorization")?
        .map(|value| {
            let (_, token) = value
                .split_once(' ')
                .filter(|(kind, _)| kind.eq_ignore_ascii_case("bearer"))
                .ok_or(BAD)?;
            valid_token(token)
        })
        .transpose()
}

fn proxy_credential(h: &HeaderMap) -> Result<Option<ProxyCredential>> {
    match one(h, DELEGATION_HEADER)? {
        Some(value) => Ok(Some(ProxyCredential::Delegated(
            valid_token(value)?.to_owned(),
        ))),
        None => Ok(forwarded_bearer(h)?.map(|value| ProxyCredential::Bearer(value.to_owned()))),
    }
}

async fn request_actor(
    a: &App,
    h: &HeaderMap,
    method: &Method,
    registered_action: bool,
) -> Result<Option<Actor>> {
    let write = method != Method::GET;
    let actor = if proxy_request(h) {
        let (user, claims) = proxy_user(a, h).await?;
        if method == Method::DELETE && !registered_action {
            return Err(ApiError(StatusCode::FORBIDDEN, "browser_write_required"));
        }
        let token = proxy_credential(h)?;
        if method == Method::DELETE && token.is_none() {
            return Err(DENIED);
        }
        Some(Actor {
            user,
            kind: "proxy",
            permission_claims: Some(claims),
            token,
            grant: None,
        })
    } else {
        browser_actor(a, h, write)?
    };
    Ok(actor)
}

pub async fn actor(a: &App, h: &HeaderMap, method: &Method) -> Result<Option<Actor>> {
    action_actor(a, h, method, None).await
}

pub async fn action_actor(
    a: &App,
    h: &HeaderMap,
    method: &Method,
    action: Option<&permissions::Action>,
) -> Result<Option<Actor>> {
    let registered = action.filter(|action| a.actions.iter().any(|entry| entry.id == action.id));
    if let Some(action) = registered {
        if direct_bearer_request(h) {
            expected(a, h, None, true)?;
            let token = forwarded_bearer(h)?.ok_or(BAD)?;
            return service_account_actor(a, token, &action.scope(a))
                .await
                .map(Some);
        }
    }
    let actor = request_actor(a, h, method, registered.is_some()).await?;
    expected(
        a,
        h,
        actor.as_ref().map(|u| u.user.subject.as_str()),
        actor.as_ref().is_some_and(|u| u.kind == "proxy"),
    )?;
    if method != Method::GET && actor.is_none() {
        return Err(LOGIN);
    }
    Ok(actor)
}
/// The same issuer and subject name an account in its browser and delegated Agent sessions.
pub(crate) async fn paper_principal(
    app: &App,
    headers: &HeaderMap,
    method: &Method,
    agent_only: bool,
) -> Result<(String, String, &'static str)> {
    if proxy_request(headers) {
        let claims = account_assertion(app, headers).await?;
        proxy_credential(headers)?;
        let subject = claims["sub"].as_str().ok_or(BAD)?;
        expected(app, headers, Some(subject), true)?;
        if claims["sa"] == true {
            return Err(DENIED);
        }
        return Ok((
            claims["iss"].as_str().ok_or(BAD)?.to_owned(),
            subject.to_owned(),
            "proxy",
        ));
    }
    let (browser, session) = verified_browser_session(app, headers)?;
    if agent_only {
        return Err(DENIED);
    }
    if method != Method::GET {
        browser.origin(headers)?;
    }
    Ok((session.issuer, session.subject, "browser"))
}
async fn read_org(a: &App, path: &str, token: &str, allow_inaccessible: bool) -> Result<Value> {
    let reply = a
        .http
        .get(a.org_base.join(path).map_err(|_| ORG_DOWN)?)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|_| ORG_DOWN)?;
    match reply.status().as_u16() {
        401 => Err(ORG_LOGIN),
        403 | 404 if allow_inaccessible => Ok(Value::Null),
        200 => reply.json().await.map_err(|_| ORG_DOWN),
        _ => Err(ORG_DOWN),
    }
}

async fn verify_userinfo(a: &App, user: &User, token: &str) -> Result<Value> {
    let profile = read_org(a, "/oauth/userinfo", token, false).await?;
    if profile["sub"] != user.subject {
        return Err(BAD);
    }
    Ok(profile)
}

async fn org_role(a: &App, id: &str, token: &str) -> Result<Option<String>> {
    let row = read_org(a, &format!("/api/v1/orgs/{id}/authorization"), token, true).await?;
    if row.is_null() {
        return Ok(None);
    }
    if row["id"] != id {
        return Err(ORG_DOWN);
    }
    Ok(Some(role(&row)?.into()))
}

async fn introspect(a: &App, browser: &Browser, provider: &Provider, token: &str) -> Result<Value> {
    // Send credentials only to the origin that receives this OAuth client's secret.
    let remote = provider
        .introspection_endpoint
        .as_deref()
        .and_then(|value| endpoint(value, true).ok())
        .filter(|url| url.origin() == provider.token_endpoint.origin())
        .ok_or(ORG_DOWN)?;
    let form = [
        ("token", token),
        ("token_type_hint", "access_token"),
        ("client_id", browser.client.as_str()),
        ("client_secret", browser.secret.as_str()),
    ];
    a.http
        .post(remote)
        .form(&form)
        .send()
        .await
        .map_err(|_| ORG_DOWN)?
        .error_for_status()
        .map_err(|_| ORG_DOWN)?
        .json()
        .await
        .map_err(|_| ORG_DOWN)
}

pub(crate) async fn grant_administrator<'a>(
    a: &'a App,
    h: &HeaderMap,
    org: &str,
) -> Result<&'a str> {
    let browser = a.browser.as_ref().ok_or(ORG_DOWN)?;
    if h.contains_key("authorization") {
        return Err(BAD);
    }
    expected(a, h, None, true)?;
    let delegation = valid_token(one(h, DELEGATION_HEADER)?.ok_or(LOGIN)?)?;
    let assertion = a.identity.verify(&a.http, h).await?;
    let subject = assertion["sub"]
        .as_str()
        .filter(|id| permissions::service_account_id(id))
        .ok_or(DENIED)?;
    let provider = browser.provider(&a.http).await?;
    if a.org_base.origin() != provider.token_endpoint.origin()
        || assertion["iss"] != provider.issuer
    {
        return Err(ORG_DOWN);
    }
    let claims = browser
        .keys
        .claims(
            &a.http,
            &provider.jwks_uri,
            &provider.issuer,
            &[&provider.issuer],
            delegation,
            false,
        )
        .await?;
    let trusted_delegation = claims["sub"] == subject
        && claims["token_type"] == "access"
        && claims["delegated"] == true
        && claims["scope"] == "account:read"
        && claims["delegation_origin"] == "service"
        && claims["exp"].as_u64().is_some_and(|exp| exp > now());
    if !trusted_delegation {
        return Err(DENIED);
    }
    let profile = read_org(a, "/api/v1/users/me", delegation, true).await?;
    let membership = read_org(
        a,
        &format!("/api/v1/orgs/{org}/members/{subject}/authorization"),
        delegation,
        true,
    )
    .await?;
    // Organization keys can project admin at the organization endpoint itself.
    // Require a personal account and its exact, current membership instead.
    if permissions::decision::grant_administrator(
        trusted_delegation,
        profile["id"] == subject,
        profile["user_type"] == "person",
        profile["is_active"] == true,
        membership["user_id"] == subject,
        membership["role"] == "admin",
        membership.get("revoked_at") == Some(&Value::Null),
    ) {
        Ok(&provider.issuer)
    } else {
        Err(DENIED)
    }
}

impl Actor {
    pub fn organization_principal<'a>(&'a self, role: &'a str) -> permissions::Principal<'a> {
        match self.kind {
            "browser" => permissions::Principal::OrganizationRole(role),
            "proxy" => permissions::Principal::AgentRole(role),
            _ => permissions::Principal::ServiceAccount(&self.user.subject),
        }
    }

    pub(crate) async fn verify_service_account_owner(
        &self,
        a: &App,
        org: &str,
        subject: &str,
    ) -> Result<bool> {
        let token = self.verified_token(a).await?;
        let account = read_org(
            a,
            &format!("/api/v1/admin/service-accounts/{subject}"),
            &token,
            true,
        )
        .await?;
        Ok(account["id"] == subject
            && account["owner_id"] == org
            && account["purpose"] == "general"
            && account["is_active"] == true)
    }

    pub(crate) async fn verified_account_registration_issuer(a: &App) -> Result<&str> {
        let provider = a
            .browser
            .as_ref()
            .ok_or(ORG_DOWN)?
            .provider(&a.http)
            .await?;
        if a.org_base.origin() != provider.token_endpoint.origin() {
            return Err(ORG_DOWN);
        }
        Ok(&provider.issuer)
    }

    async fn browser_grant(&self, a: &App) -> Result<String> {
        let id = self.grant.as_ref().ok_or(ORG_LOGIN)?;
        let sub = &self.user.subject;
        let row = a
            .store
            .grants()
            .await
            .map_err(|_| ORG_DOWN)?
            .find_one(doc! {"_id":id,"subject":sub,"expiresAt":{"$gt":DateTime::now()}})
            .await
            .map_err(|_| ORG_DOWN)?
            .ok_or(ORG_LOGIN)?;
        a.browser
            .as_ref()
            .and_then(|b| {
                b.open(
                    &format!("grant:{sub}:{id}"),
                    row.get_str("ciphertext").ok()?,
                )
            })
            .ok_or(ORG_LOGIN)
    }

    pub(crate) async fn introspect_browser_identity(&self, a: &App) -> Result<Value> {
        let browser = a.browser.as_ref().ok_or(LOGIN)?;
        let provider = browser.provider(&a.http).await?;
        let token = self.browser_grant(a).await?;
        let data = introspect(a, browser, provider, &token).await?;
        if data["active"] != true
            || data["sub"] != self.user.subject
            || data["iss"] != provider.issuer
            || data["token_type"] != "access"
            || data["exp"].as_u64().is_none_or(|exp| exp <= now())
        {
            return Err(ORG_DOWN);
        }
        Ok(data)
    }

    async fn verified_token(&self, a: &App) -> Result<String> {
        if let Some(ProxyCredential::Delegated(token)) = &self.token {
            let account = read_org(a, "/api/v1/users/me/authorization", token, true).await?;
            if account["id"] != self.user.subject || account["is_active"] != true {
                return Err(BAD);
            }
            return Ok(token.clone());
        }
        let token = if let Some(ProxyCredential::Bearer(t)) = &self.token {
            t.clone()
        } else {
            self.browser_grant(a).await?
        };
        verify_userinfo(a, &self.user, &token).await?;
        Ok(token)
    }
    pub async fn organizations(&self, a: &App) -> Result<Vec<Value>> {
        let data = read_org(a, "/api/v1/orgs", &self.verified_token(a).await?, false).await?;
        data["orgs"]
            .as_array()
            .ok_or(ORG_DOWN)?
            .iter()
            .map(|r| {
                let name = r["display_name"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .or(r["slug"].as_str())
                    .filter(|v| !v.is_empty() && v.len() <= 1024)
                    .ok_or(ORG_DOWN)?;
                if !r["id"].as_str().is_some_and(org_id) {
                    return Err(ORG_DOWN);
                }
                Ok(json!({"id":r["id"],"role":role(r)?,"name":name}))
            })
            .collect()
    }
    pub async fn role(&self, a: &App, id: &str) -> Result<Option<String>> {
        if !org_id(id) {
            return Ok(None);
        }
        if self.kind == "proxy" && self.token.is_none() && self.user.subject == id {
            // A matching signed subject proves access to its organization’s reads.
            // Grant organizational write roles only from a live membership response.
            return Ok(Some("viewer".into()));
        }
        org_role(a, id, &self.verified_token(a).await?).await
    }
}
pub(crate) fn org_id(id: &str) -> bool {
    id.len() <= 128
        && id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}
fn role(row: &Value) -> Result<&str> {
    row["your_role"]
        .as_str()
        .filter(|r| matches!(*r, "admin" | "member" | "viewer"))
        .ok_or(ORG_DOWN)
}

#[cfg(test)]
#[path = "../tests/behavior.rs"]
pub(crate) mod tests;
