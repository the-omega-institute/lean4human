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

pub async fn start(
    State(app): State<App>,
    headers: HeaderMap,
    Form(form): Form<SetupForm>,
) -> Result<Redirect> {
    let service = app.config.agent_service.as_ref().ok_or(MISSING)?;
    let slug = service.catalog_slug.as_deref().ok_or(MISSING)?;
    let browser = app.browser.as_ref().filter(|b| b.hosted()).ok_or(MISSING)?;
    browser.origin(&headers)?;
    let notice = |message| Redirect::to(&account(Some(&form.lang), Some(message)));
    let Some(session) = browser.read::<Session>(&headers, "session") else {
        return Ok(notice("serviceSignIn"));
    };
    if session.user.subject != form.subject {
        return Ok(notice("serviceSignIn"));
    }
    let actor = Actor {
        user: session.user,
        kind: "browser",
        permission_claims: None,
        service_account_organization: None,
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

async fn provider_json<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
) -> Result<T> {
    let response = request.send().await.map_err(|_| UNAVAILABLE)?;
    match response.status().as_u16() {
        200 => response.json().await.map_err(|_| UNAVAILABLE),
        401 => Err(LOGIN),
        _ => Err(UNAVAILABLE),
    }
}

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
        if key.catalog_service_slug.as_deref() == Some(slug)
            && key.catalog_service_id.as_deref() != Some(&service.id)
        {
            return Err(UNAVAILABLE);
        }
        if key.catalog_service_id.as_deref() == Some(&service.id)
            && key.credential_source.kind == "personal"
        {
            if key
                .catalog_service_slug
                .as_deref()
                .is_some_and(|s| s != slug)
            {
                return Err(UNAVAILABLE);
            }
            personal.push(key);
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
    if entry.slug != slug || entry.base_url.as_str().trim_end_matches('/') != origin {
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
    if url.origin().ascii_serialization() != "https://nyxid.ai"
        || secret.is_empty()
        || !secret
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(UNAVAILABLE);
    }
    Ok(url)
}
