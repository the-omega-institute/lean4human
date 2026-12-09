use super::*;
use axum::{response::Redirect, Form};

#[derive(Deserialize)]
pub struct SetupForm {
    subject: String,
    lang: String,
}

#[derive(Deserialize)]
struct Inventory {
    keys: Vec<Connection>,
}

#[derive(Deserialize)]
struct Connection {
    id: String,
    catalog_service_id: Option<String>,
    catalog_service_slug: Option<String>,
    is_active: bool,
    credential_source: Source,
}

#[derive(Deserialize)]
struct Source {
    #[serde(rename = "type")]
    kind: String,
}

const UNAVAILABLE: ApiError = ApiError(StatusCode::SERVICE_UNAVAILABLE, "service_unavailable");

// verus-boundary 9a95447c95811b7c8c1be95dcf2ef3d7ebc978193728f5dcadaa004209ba4841 Passes the configured service/slug and hosted browser to setup_binding, checks the HTTP Origin and applies setup_subject to the sealed session before retrieving a token and redirecting.
pub async fn start(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<SetupForm>,
) -> Result<Redirect> {
    let service = app
        .config
        .agent_service
        .as_ref()
        .and_then(|service| service.catalog_slug.as_deref().map(|slug| (service, slug)));
    let browser = app.browser.as_ref();
    let ((service, slug), browser) =
        policy::setup_binding(service, browser, browser.is_some_and(Browser::hosted))
            .ok_or(MISSING)?;
    browser.origin(&headers)?;
    let notice = |message| Redirect::to(&account(Some(&form.lang), Some(message)));
    let Some(session) = browser
        .read::<Session>(&headers, "session")
        .filter(|s| policy::setup_subject(&s.user.subject, &form.subject))
    else {
        return Ok(notice("serviceSignIn"));
    };
    let actor = Actor {
        user: session.user,
        kind: "browser",
        permission_claims: None,
        grant: session.grant,
        token: None,
    };
    let result = async {
        let token = actor.verified_token(&app).await?;
        destination(&app, &token, service, slug, &browser.origin).await
    }
    .await;
    Ok(match result {
        Ok(url) => Redirect::to(url.as_str()),
        Err(ApiError(StatusCode::UNAUTHORIZED, _)) => notice("serviceSignIn"),
        Err(_) => notice("serviceUnavailable"),
    })
}

// verus-boundary 15806b175b00500ffee97512c57768ad6ba6dd52ec75f1052b1835aab02aa35a Executes the provider HTTP request and uses org_reply to decode JSON or return the corresponding sign-in/service error.
async fn provider_json<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
) -> Result<T> {
    let response = request.send().await.map_err(|_| UNAVAILABLE)?;
    match policy::org_reply(response.status().as_u16(), false) {
        policy::OrgReply::Read => response.json().await.map_err(|_| UNAVAILABLE),
        policy::OrgReply::SignIn => Err(LOGIN),
        policy::OrgReply::NoMembership | policy::OrgReply::Unavailable => Err(UNAVAILABLE),
    }
}

// verus-boundary 63e1453fa4ed6ddfa79b52ada46a8b6dccfd4c2340e788166cd4c36872c96d2a Interprets the live key inventory with inventory_key and connection, verifies catalog_destination and hosted_link, and builds the user-facing setup redirect.
async fn destination(
    app: &App,
    token: &str,
    service: &catalog::AgentService,
    slug: &str,
    origin: &str,
) -> Result<Url> {
    let api = |path: &str| app.org_base.join(path).map_err(|_| UNAVAILABLE);
    let inventory: Inventory =
        provider_json(app.http.get(api("/api/v1/keys")?).bearer_auth(token)).await?;
    let mut personal = Vec::new();
    for key in inventory.keys {
        match policy::inventory_key(
            key.catalog_service_id.as_deref() == Some(&service.id),
            key.catalog_service_slug.as_deref().map(|s| s == slug),
            key.credential_source.kind == "personal",
        ) {
            policy::Inventory::Conflict => return Err(UNAVAILABLE),
            policy::Inventory::Personal => personal.push(key),
            policy::Inventory::Ignore => (),
        }
    }
    let mut setup = Url::parse("https://nyxid.ai/keys").unwrap();
    match access_policy::connection(
        personal.len(),
        personal.first().is_some_and(|k| k.is_active),
    ) {
        access_policy::Connect::Existing => {
            let key = personal.first().ok_or(UNAVAILABLE)?;
            setup.query_pairs_mut().extend_pairs([
                ("tab", "nyxid"),
                ("action", "setup-agent"),
                ("service", &key.id),
            ]);
            return Ok(setup);
        }
        access_policy::Connect::Hosted => (),
        access_policy::Connect::Manage => {
            setup
                .path_segments_mut()
                .unwrap()
                .extend(["services", &format!("catalog:{}", service.id)]);
            return Ok(setup);
        }
    }

    // The create-link API accepts a slug. Check its destination before starting the human handoff.
    #[derive(Deserialize)]
    struct Entry {
        base_url: Url,
        slug: String,
    }
    let entry: Entry = provider_json(
        app.http
            .get(api(&format!("/api/v1/catalog/{slug}"))?)
            .bearer_auth(token),
    )
    .await?;
    if !policy::catalog_destination(
        entry.slug == slug,
        entry.base_url.as_str().trim_end_matches('/') == origin,
    ) {
        return Err(UNAVAILABLE);
    }
    #[derive(Deserialize)]
    struct HostedLink {
        connect_url: String,
    }
    let link: HostedLink = provider_json(
        app.http
            .post(api("/api/v1/connect-links")?)
            .bearer_auth(token)
            .json(&json!({"service_slug":slug})),
    )
    .await?;
    let url = endpoint(&link.connect_url, false).map_err(|_| UNAVAILABLE)?;
    let secret = url
        .path()
        .strip_prefix("/connect/nyx_clk_")
        .ok_or(UNAVAILABLE)?;
    if !policy::hosted_link(
        url.origin().ascii_serialization() == "https://nyxid.ai",
        policy::valid_text(policy::Text::ConnectSecret, secret.as_bytes()),
    ) {
        return Err(UNAVAILABLE);
    }
    Ok(url)
}
