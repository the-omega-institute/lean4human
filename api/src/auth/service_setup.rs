use super::*;
use axum::{response::Redirect, Form};

#[derive(Deserialize)]
pub struct SetupForm {
    subject: String,
    lang: String,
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

// Only the HTTP connection pool is shared. The SDK client holds one browser's bearer.
struct SetupTransport(reqwest::Client);

impl nyxid_api::Transport for SetupTransport {
    // verus-boundary b70cd46a7e3d34f89bbca04cd4b6ad63964640fcc7b9d63daa82d4cda5d1ca77 Sends a single SDK request through reqwest, applying org_reply before reading and setup_chunk before each append.
    fn send(
        &self,
        request: axum::http::Request<Vec<u8>>,
        limit: usize,
    ) -> nyxid_api::ResponseFuture<'_> {
        use nyxid_api::NoAnswer;

        Box::pin(async move {
            // Reading the inventory may provision services. Neither it nor link creation
            // may be replayed, so give reqwest a non-cloneable body even on GET.
            let request = request.map(|bytes| reqwest::Body::wrap(reqwest::Body::from(bytes)));
            let request = request.try_into().map_err(|_| NoAnswer::Lost)?;
            let mut response = self.0.execute(request).await.map_err(|_| NoAnswer::Lost)?;
            let status = response.status();
            let mut body = Vec::new();
            // In particular, a 401 must reach the caller even if its body never ends.
            if matches!(
                policy::org_reply(status.as_u16(), false),
                policy::OrgReply::Read
            ) {
                while let Some(chunk) = response.chunk().await.map_err(|_| NoAnswer::Lost)? {
                    if !policy::setup_chunk(body.len(), chunk.len(), limit) {
                        return Err(NoAnswer::Status(status));
                    }
                    body.extend_from_slice(&chunk);
                }
            }
            let mut reply = axum::http::Response::new(body);
            *reply.status_mut() = status;
            Ok(reply)
        })
    }
}

// verus-boundary f9923247182ed8440cffe0f8dcd1ab5bc288186272d480b8b08083b9052a0062 Maps the SDK response, HTTP 401 and transport errors to the existing browser setup results.
fn answer<T>(reply: std::result::Result<nyxid_api::Reply<T>, nyxid_api::Error>) -> Result<T> {
    match reply {
        Ok(reply) => Ok(reply.body),
        Err(nyxid_api::Error::Http(e)) if e.status == StatusCode::UNAUTHORIZED => Err(LOGIN),
        Err(_) => Err(UNAVAILABLE),
    }
}

// verus-boundary fb4c29245936622c23c4af31714bd7d5e68d687f8b353e1d9e58ff682a15ae1b Converts SDK replies for full_inventory, personal_key, inventory_key and connection, then checks catalog_destination and hosted_link before redirecting.
pub(super) async fn destination(
    app: &App,
    token: &str,
    service: &catalog::AgentService,
    slug: &str,
    origin: &str,
) -> Result<Url> {
    let root = app.org_base.join("/").map_err(|_| UNAVAILABLE)?;
    let client = nyxid_api::Client::new(
        root.as_str(),
        SetupTransport(app.http.clone()),
        nyxid_api::Credential::Bearer(token.into()),
    )
    .map_err(|_| UNAVAILABLE)?
    .with_limits(Duration::from_secs(8), policy::SETUP_RESPONSE_LIMIT);
    let inventory = answer(client.provision_and_list_keys(&Default::default()).await)?;
    let inventory = policy::full_inventory(match inventory {
        nyxid_api::KeyListReadResponse::KeyListResponse(list) => {
            policy::InventoryAnswer::Full(list)
        }
        _ => policy::InventoryAnswer::MetadataOnly,
    })
    .ok_or(UNAVAILABLE)?;
    let mut personal = Vec::new();
    for key in inventory.keys {
        let personal_source = policy::personal_key(match key.credential_source {
            nyxid_api::CredentialSourceResponse::Personal {} => policy::KeyOwner::Personal,
            nyxid_api::CredentialSourceResponse::Org { .. } => policy::KeyOwner::Org,
            nyxid_api::CredentialSourceResponse::Unknown(_) => policy::KeyOwner::Unknown,
        })
        .ok_or(UNAVAILABLE)?;
        match policy::inventory_key(
            key.catalog_service_id.as_deref() == Some(&service.id),
            key.catalog_service_slug.as_deref().map(|s| s == slug),
            personal_source,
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

    let entry = answer(client.get_catalog_entry(slug).await)?;
    let base_url = Url::parse(&entry.base_url).map_err(|_| UNAVAILABLE)?;
    if !policy::catalog_destination(
        entry.slug == slug,
        base_url.as_str().trim_end_matches('/') == origin,
    ) {
        return Err(UNAVAILABLE);
    }
    let link = answer(
        client
            .create_catalog_link(&nyxid_api::CreateConnectLinkRequest {
                service_slug: slug.to_owned(),
                ..Default::default()
            })
            .await,
    )?;
    let url = endpoint(link.connect_url.expose(), false).map_err(|_| UNAVAILABLE)?;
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
