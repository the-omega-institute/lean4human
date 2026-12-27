//! Private, write-only admission policy for bibliography links.
//! Fetch only fixed GitHub API resources, never a submitted URL.
use crate::{repository_policy as policy, ApiError, App, Json, JsonError, Settings, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashMap, time::Duration};
use tokio::time::{timeout_at, Instant};
use url::{Host, Url};

const CONFIG: &str = "L4H_BLOCKED_GITHUB_OWNER_IDS";
const DOMAINS: &str = "L4H_BLOCKED_REFERENCE_DOMAINS";
const DENIED: ApiError = ApiError(StatusCode::BAD_REQUEST, "reference_source_not_allowed");
const UNAVAILABLE: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "reference_source_unavailable",
);

pub(crate) struct Sources {
    blocked: Vec<u64>,
    domains: Vec<String>,
    origin: Url,
}

impl Sources {
    // verus-boundary 540bc2ced8275b1ec07292914458272c55f8f57e207489c47c2506d23901f334 Decodes private GitHub IDs and IDNA host names with github_id, Host::parse and reference_domain_label.
    pub(crate) fn new(env: &Settings) -> Result<Self, &'static str> {
        let mut blocked = Vec::new();
        if let Some(raw) = env.get(CONFIG).filter(|v| !v.trim().is_empty()) {
            for part in raw.split(',').map(str::trim) {
                let id = part.parse::<u64>().map_err(|_| "reference_source_config")?;
                if !policy::github_id(id, part == id.to_string()) {
                    return Err("reference_source_config");
                }
                blocked.push(id);
            }
        }
        let mut domains = Vec::new();
        if let Some(raw) = env.get(DOMAINS).filter(|s| !s.trim().is_empty()) {
            for part in raw.split(',').map(str::trim) {
                let Ok(Host::Domain(name)) = Host::parse(part) else {
                    return Err("reference_source_config");
                };
                let domain = name.strip_suffix('.').unwrap_or(&name);
                if part.contains('%')
                    || domain.len() > 253
                    || !domain.contains('.')
                    || !domain
                        .split('.')
                        .all(|label| policy::reference_domain_label(label.as_bytes()))
                {
                    return Err("reference_source_config");
                }
                domains.push(domain.to_owned());
            }
        }
        Ok(Self {
            blocked,
            domains,
            origin: Url::parse("https://api.github.com/").expect("fixed GitHub API"),
        })
    }

    #[cfg(test)]
    pub(crate) fn test_origin(&mut self, origin: Url) {
        self.origin = origin;
    }
}

pub(crate) struct Rejection {
    pub(crate) error: ApiError,
    path: String,
}

impl Rejection {
    // verus-boundary e7b350aa1adedf67e56a61c4cded3de37d416889b0028f729d808da618110403 Serializes the HTTP status, neutral diagnostic and JSON Pointer for Axum.
    pub(crate) fn json(self) -> JsonError {
        let diagnostic = match self.error.0 {
            StatusCode::BAD_REQUEST => "Choose a different reference source.",
            _ => "Reference source unavailable. Retry later.",
        };
        (
            self.error.0,
            Json(json!({"error":self.error.1,"path":self.path,"diagnostic":diagnostic})),
        )
    }
}

impl IntoResponse for Rejection {
    // verus-boundary c1d21e0a78ad5c84ff0f17852dc37799561c4bb3bbcc2517dcc0245fecf43b5c Forwards the JSON diagnostic to the Axum response encoder.
    fn into_response(self) -> Response {
        self.json().into_response()
    }
}

#[derive(Deserialize)]
struct Owner {
    id: u64,
    login: String,
}

// verus-boundary 65bf593a98d350985ba24d42e5649def59115eba72c8296fafd59cb6310bf66f Decodes a URL path component and delegates the GitHub identifier alphabet to identifier_field.
fn component(raw: &str) -> Result<String, ApiError> {
    if raw.contains(['&', '=', '+']) {
        return Err(DENIED);
    }
    let (name, _) = url::form_urlencoded::parse(raw.as_bytes())
        .next()
        .ok_or(DENIED)?;
    if matches!(name.as_ref(), "." | "..")
        || name.is_empty()
        || !policy::identifier_field(name.as_bytes(), policy::IdentifierField::Component)
    {
        return Err(DENIED);
    }
    Ok(name.to_ascii_lowercase())
}

// verus-boundary 71de3d7713b06881f754e96a2c1e3837bb8720e43d91440f875adbcc0d5501fb Translates direct GitHub URL formats to fixed REST routes using Url and identifier_field, omitting query and fragment.
fn target(host: &str, url: &Url) -> Result<Option<String>, ApiError> {
    let mut path = url.path().split('/').filter(|p| !p.is_empty());
    let mut first = path.next().unwrap_or_default();
    if first.is_empty() {
        return Ok(None);
    }
    let name = match host {
        "api.github.com" => match component(first)?.as_str() {
            "repos" => {
                first = path.next().ok_or(DENIED)?;
                Some(path.next().ok_or(DENIED)?)
            }
            kind @ ("gists" | "repositories" | "users" | "orgs") => {
                let kind = if kind == "orgs" { "users" } else { kind };
                return Ok(Some(format!(
                    "{kind}/{}",
                    component(path.next().ok_or(DENIED)?)?
                )));
            }
            _ => return Ok(None),
        },
        "gist.github.com" | "gist.githubusercontent.com" => {
            if let Some(id) = path.next() {
                return Ok(Some(format!("gists/{}", component(id)?)));
            }
            let name = component(first)?;
            let kind =
                if policy::identifier_field(name.as_bytes(), policy::IdentifierField::LowerHex) {
                    "gists"
                } else {
                    "users"
                };
            return Ok(Some(format!("{kind}/{name}")));
        }
        "github.com"
        | "www.github.com"
        | "github.dev"
        | "www.github.dev"
        | "raw.githubusercontent.com"
        | "raw.github.com"
        | "codeload.github.com"
        | "media.githubusercontent.com" => {
            if host == "media.githubusercontent.com" && first == "media" {
                first = path.next().ok_or(DENIED)?;
            }
            if matches!(host, "github.com" | "www.github.com") {
                match component(first)?.as_str() {
                    "search" | "topics" | "explore" | "trending" | "collections"
                    | "marketplace" | "features" | "about" | "pricing" | "login" | "settings" => {
                        return Ok(None)
                    }
                    "orgs" | "users" => {
                        return Ok(Some(format!(
                            "users/{}",
                            component(path.next().ok_or(DENIED)?)?
                        )))
                    }
                    _ => {}
                }
            }
            path.next()
        }
        "objects.githubusercontent.com" | "release-assets.githubusercontent.com" => {
            if !first.starts_with("github-production-release-asset-") {
                return Err(DENIED);
            }
            return Ok(Some(format!(
                "repositories/{}",
                component(path.next().ok_or(DENIED)?)?
            )));
        }
        _ => return Ok(None),
    };
    let owner = component(first)?;
    match name {
        Some(repo) => {
            let repo = component(repo)?;
            let repo = repo.strip_suffix(".git").unwrap_or(&repo);
            if matches!(repo, "" | "." | "..") {
                return Err(DENIED);
            }
            Ok(Some(format!("repos/{owner}/{repo}")))
        }
        None => Ok(Some(format!("users/{owner}"))),
    }
}

pub(crate) struct Check<'a> {
    app: &'a App,
    seen: HashMap<String, bool>,
    deadline: Option<Instant>,
}

impl<'a> Check<'a> {
    // verus-boundary 6c666a40221e7606a902cd659fa5efbfd2c90fbbe7aaa5693c774b502c893f03 Passes the application configuration and existing MongoDB identity to check_reference_sources.
    pub(crate) fn should_check(&self, confirmed: bool) -> bool {
        let sources = &self.app.reference_sources;
        policy::check_reference_sources(&sources.blocked, &sources.domains, confirmed)
    }

    // verus-boundary d76a9215521d34fbc842fbb88809d122fd9ae95477ade44f6ad174d3882a2a0c Builds the request-local HTTP lookup context with an empty result cache.
    pub(crate) fn new(app: &'a App) -> Self {
        Self {
            app,
            seen: HashMap::new(),
            deadline: None,
        }
    }

    // verus-boundary 1a887eba9d180bb4eb813128decb4ec3704e774c2500097744ead88bce53e248 Fetches bounded GitHub JSON, checks the resource coordinates and feeds verified_identity and reference_identity.
    async fn owner(&self, resource: &str) -> Option<u64> {
        let url = self.app.reference_sources.origin.join(resource).ok()?;
        let mut response = self
            .app
            .http
            .get(url)
            .header("User-Agent", "Lean4Human")
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .ok()?;
        if response.status() != StatusCode::OK {
            return None;
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > 1024 * 1024 - body.len() {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        let data: Value = serde_json::from_slice(&body).ok()?;
        let (kind, key) = resource.split_once('/')?;
        let owner = if kind == "users" {
            &data
        } else {
            data.get("owner")?
        };
        let owner: Owner = serde_json::from_value(owner.clone()).ok()?;
        let matches = match kind {
            "users" => owner.login.eq_ignore_ascii_case(key),
            "repos" => {
                data["full_name"].as_str()?.eq_ignore_ascii_case(key)
                    && owner.login.eq_ignore_ascii_case(key.split_once('/')?.0)
            }
            "gists" => data["id"].as_str()?.eq_ignore_ascii_case(key),
            "repositories" => data["id"].as_u64()?.to_string() == key,
            _ => false,
        };
        policy::reference_identity(
            matches,
            crate::github_binding::verified_identity(owner.id, owner.login.as_bytes()),
            owner.id,
        )
    }

    // verus-boundary 26e525671d215c04fad7936e759ad1f1d9adc6261aef3a1040e819c90e2b0002 Parses each URL and applies reference_route before deduplicated GitHub HTTP requests and reference_owner.
    async fn link(&mut self, link: &str) -> Result<(), ApiError> {
        let Ok(url) = Url::parse(link.trim()) else {
            return Ok(());
        };
        let host = url.host_str().unwrap_or_default().trim_end_matches('.');
        let sources = &self.app.reference_sources;
        match policy::reference_route(host.as_bytes(), &sources.domains, &sources.blocked) {
            policy::ReferenceRoute::Deny => return Err(DENIED),
            policy::ReferenceRoute::Allow => return Ok(()),
            policy::ReferenceRoute::CheckGitHub => {}
        }
        let Some(resource) = target(host, &url)? else {
            return Ok(());
        };
        let allowed = if let Some(&cached) = self.seen.get(&resource) {
            cached
        } else {
            let deadline = *self
                .deadline
                .get_or_insert_with(|| Instant::now() + Duration::from_secs(8));
            let id = timeout_at(deadline, self.owner(&resource))
                .await
                .ok()
                .flatten();
            let allowed = policy::reference_owner(&self.app.reference_sources.blocked, id)
                .ok_or(UNAVAILABLE)?;
            self.seen.insert(resource, allowed);
            allowed
        };
        if allowed {
            Ok(())
        } else {
            Err(DENIED)
        }
    }

    // verus-boundary 69be25b2ba6b796cca1c1cfa61e8451c51f4fa71d0930aba40a5c202307c120f Walks the serialized bibliography, extracts direct URLs and forwards them to the HTTP client with JSON Pointers.
    pub(crate) async fn references(
        &mut self,
        refs: &impl Serialize,
        prefix: &str,
    ) -> Result<(), Rejection> {
        if !self.should_check(false) {
            return Ok(());
        }
        let refs = serde_json::to_value(refs).map_err(|_| Rejection {
            error: UNAVAILABLE,
            path: format!("{prefix}/references"),
        })?;
        let mut pending = vec![(format!("{prefix}/references"), &refs)];
        while let Some((path, value)) = pending.pop() {
            match value {
                Value::Array(items) => pending.extend(
                    items
                        .iter()
                        .enumerate()
                        .rev()
                        .map(|(i, v)| (format!("{path}/{i}"), v)),
                ),
                Value::Object(fields) => pending.extend(fields.iter().rev().map(|(key, v)| {
                    (
                        format!("{path}/{}", key.replace('~', "~0").replace('/', "~1")),
                        v,
                    )
                })),
                Value::String(text) if path.ends_with("/url") => {
                    self.link(text)
                        .await
                        .map_err(|error| Rejection { error, path })?;
                }
                Value::String(text) => {
                    for token in text.split(|c: char| {
                        c.is_whitespace()
                            || matches!(
                                c,
                                '<' | '>'
                                    | '('
                                    | ')'
                                    | '['
                                    | ']'
                                    | '"'
                                    | '\''
                                    | '（'
                                    | '）'
                                    | '“'
                                    | '”'
                                    | '‘'
                                    | '’'
                                    | '，'
                                    | '。'
                                    | ','
                                    | ';'
                                    | '；'
                            )
                    }) {
                        let Some((left, right)) = token.split_once("://") else {
                            continue;
                        };
                        let scheme = left
                            .rsplit(|c: char| !c.is_ascii_alphabetic())
                            .next()
                            .unwrap_or_default();
                        if !scheme.eq_ignore_ascii_case("http")
                            && !scheme.eq_ignore_ascii_case("https")
                        {
                            continue;
                        }
                        self.link(&format!("https://{}", right.trim_end_matches('.')))
                            .await
                            .map_err(|error| Rejection {
                                error,
                                path: path.clone(),
                            })?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        auth::tests::{defaults, MockServer},
        Application,
    };
    use axum::{
        http::{HeaderMap, Uri},
        routing::get,
        Router,
    };
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    async fn configured(routes: Router) -> (App, MockServer) {
        let github = MockServer::start(routes).await;
        let env = Settings::from([(CONFIG.into(), "1, 42, 73".into())]);
        let mut app = Application::new(defaults(), &env).await.unwrap();
        Arc::get_mut(&mut app)
            .unwrap()
            .reference_sources
            .test_origin(github.url.clone());
        (app, github)
    }

    #[tokio::test]
    async fn reference_sources_domain_boundaries_and_config() {
        let key = DOMAINS;
        let mut env = Settings::from([(
            key.into(),
            " Example.ORG., bücher.example, articles.example.net ".into(),
        )]);
        let app = Application::new(defaults(), &env).await.unwrap();
        let mut check = Check::new(&app);
        for link in [
            "https://EXAMPLE.ORG:8080/page",
            "http://a.b.example.org./",
            "https://%65xample.org/path",
            "https://bücher.example/1",
            "https://a.xn--bcher-kva.example/1",
            "https://articles.example.net",
        ] {
            let Err(e) = check.references(&json!([{"url":link}]), "").await else {
                panic!("{link}")
            };
            assert_eq!(e.error.0, 400, "{link}");
            assert_eq!(e.path, "/references/0/url");
        }
        for link in [
            "https://otherexample.org",
            "https://example.org.example.net",
            "https://example.net/",
            "https://example.com/abc?next=https://example.org",
        ] {
            assert!(
                check.references(&json!([{"url":link}]), "").await.is_ok(),
                "{link}"
            );
        }
        for bad in [
            "org",
            "host..",
            "https://example.org",
            "example.org/abc",
            "example.org:80",
            "example.org,",
            "*.example.org",
            "a..example.org",
            "127.0.0.1",
            "[::1]",
            "a@b.org",
            "-a.example.org",
            "a_.example.org",
            "example.org..",
            "a.example#frag",
            "a.example?query",
            "%65xample.org",
        ] {
            env.insert(key.into(), bad.into());
            assert_eq!(
                Sources::new(&env).err(),
                Some("reference_source_config"),
                "{bad}"
            );
        }
        env.insert(key.into(), "  ".into());
        let off = Application::new(defaults(), &env).await.unwrap();
        assert!(!Check::new(&off).should_check(false));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn reference_sources_domain_only_batches_and_github_outage() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let server = MockServer::start(Router::new().fallback(get(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { StatusCode::SERVICE_UNAVAILABLE }
        })))
        .await;
        let mut env = Settings::from([(DOMAINS.into(), "example.org,example.net".into())]);
        let mut app = Application::new(defaults(), &env).await.unwrap();
        Arc::get_mut(&mut app)
            .unwrap()
            .reference_sources
            .test_origin(server.url.clone());
        let refs = Arc::new((0..32).map(|i|json!({"citation":"Book","url":format!("https://github.com/fixture-org/book/blob/main/{i}.lean")})).collect::<Vec<_>>());
        let barrier = Arc::new(tokio::sync::Barrier::new(8));
        let mut workers = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let (app, refs, barrier) = (app.clone(), refs.clone(), barrier.clone());
            workers.spawn(async move {
                let mut times = Vec::new();
                for _ in 0..8 {
                    barrier.wait().await;
                    let start = Instant::now();
                    assert!(Check::new(&app).references(refs.as_ref(), "").await.is_ok());
                    times.push(start.elapsed());
                }
                times
            });
        }
        let mut times = workers
            .join_all()
            .await
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        times.sort_unstable();
        assert_eq!(times.len(), 64);
        println!(
            "domain-only 64 x 32 concurrency=8 p95={:?} max={:?}",
            times[60], times[63]
        );
        assert!(times[60] < Duration::from_secs(1));
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        env.insert(DOMAINS.into(), "github.com".into());
        env.insert(CONFIG.into(), "42".into());
        let mut app = Application::new(defaults(), &env).await.unwrap();
        Arc::get_mut(&mut app)
            .unwrap()
            .reference_sources
            .test_origin(server.url.clone());
        let mut check = Check::new(&app);
        assert_eq!(
            check
                .link("https://github.com/fixture-org/book")
                .await
                .unwrap_err()
                .0,
            400
        );
        assert_eq!(
            check
                .link("https://gist.github.com/fixture-author/abcd")
                .await
                .unwrap_err()
                .0,
            400
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            check
                .link("https://raw.githubusercontent.com/fixture-org/book/main/x")
                .await
                .unwrap_err()
                .0,
            503
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn reference_sources_match_numeric_owners_across_hosts_and_deduplicate() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let routes = Router::new().route("/repos/fixture-org/book",get(move |h: HeaderMap, uri: Uri| async move {
            counter.fetch_add(1, Ordering::SeqCst);
            assert!(!h.contains_key("authorization") && !h.contains_key("cookie"));
            assert_eq!(uri.query(),None);
            Json(json!({"full_name":"Fixture-Org/Book","owner":{"id":42,"login":"Fixture-Org"}}))
        })).route("/gists/abcd",get(|| async { Json(json!({"id":"abcd","owner":{"login":"fixture-owner","id":73}})) }));
        let (app, _server) = configured(routes).await;
        let mut check = Check::new(&app);
        for link in [
            "https://GitHub.COM./FixtUre-Org/Book.git?version=2#chap",
            "https://www.github.com/%66ixture-org/book/blob/HEAD/p.lean",
            "https://raw.githubusercontent.com/fixture-org/book/main/README.md",
            "https://api.github.com/repos/fixture-org/book/contents/path",
            "https://codeload.github.com/fixture-org/book/zip/main",
            "https://gist.github.com/fixture-owner/abcd",
            "https://gist.githubusercontent.com/fixture-owner/abcd/raw/file",
        ] {
            let Err(e) = check.references(&json!([{"url":link}]), "").await else {
                panic!("{link}")
            };
            assert_eq!(e.error.0, 400, "{link}");
            assert_eq!(e.path, "/references/0/url");
        }
        let refs = json!([{"translations":{"fr":{"citation":"Code:https://github.com/fixture-org/book"}}}]);
        let Err(e) = check.references(&refs, "").await else {
            panic!("inline reference")
        };
        assert_eq!(e.path, "/references/0/translations/fr/citation");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for link in [
            "https://doi.org/10.1234/sample",
            "https://github.com/search?q=analysis",
            "https://github.com/topics/analysis",
            "https://github.com.example.org/fixture-org/book",
            "https://example.org/x?src=https://github.com/fixture-org/book",
        ] {
            assert!(check.link(link).await.is_ok());
        }
        assert!(check
            .link("https://github.com/fixture-org%2Fbook/file")
            .await
            .is_err());
    }

    #[tokio::test]
    async fn reference_sources_account_and_punctuation() {
        let routes = Router::new()
            .route("/users/fixture-author",get(|| async {Json(json!({"id":42,"login":"fixture-author"}))}))
            .route("/repos/fixture-org/book",get(|| async {Json(json!({"full_name":"fixture-org/book","owner":{"id":7,"login":"fixture-org"}}))}));
        let (app, _server) = configured(routes).await;
        let mut check = Check::new(&app);
        assert_eq!(
            check
                .link("https://gist.github.com/fixture-author")
                .await
                .unwrap_err()
                .0,
            400
        );
        for text in [
            "参见（https://github.com/fixture-org/book）",
            "'https://github.com/fixture-org/book'",
        ] {
            assert!(check
                .references(&json!([{"citation":text}]), "")
                .await
                .is_ok());
        }
        assert!(check.seen.contains_key("repos/fixture-org/book"));
    }

    #[tokio::test]
    async fn reference_sources_failure_is_not_an_allow_or_a_durable_rejection() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let routes = Router::new().route("/repos/fixture-org/book",get(move || {
            let n = counter.fetch_add(1,Ordering::SeqCst);
            async move {
                match n {
                    0 => StatusCode::TOO_MANY_REQUESTS.into_response(),
                    1 => (StatusCode::FOUND,[("location","/other")]).into_response(),
                    2 => Json(json!({"owner":null})).into_response(),
                    3 => Json(json!({"full_name":"other/book","owner":{"id":7,"login":"other"}})).into_response(),
                    _ => Json(json!({"full_name":"fixture-org/book","owner":{"id":7,"login":"fixture-org"}})).into_response(),
                }
            }
        }));
        let routes = routes.route(
            "/other",
            get(|| async {
                Json(json!({"full_name":"fixture-org/book","owner":{"id":7,"login":"fixture-org"}}))
            }),
        );
        let (app, _s) = configured(routes).await;
        let link = "https://github.com/fixture-org/book";
        for _ in 0..4 {
            let mut check = Check::new(&app);
            assert_eq!(check.link(link).await.unwrap_err().0, 503);
            assert!(check.link("https://arxiv.org/abs/0000.00001").await.is_ok());
        }
        assert!(Check::new(&app).link(link).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn reference_sources_timeout_is_retryable() {
        let (app, _s) = configured(Router::new().route(
            "/repos/fixture-org/book",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Json(json!({}))
            }),
        ))
        .await;
        let start = Instant::now();
        let error = Check::new(&app)
            .link("https://github.com/fixture-org/book")
            .await
            .unwrap_err();
        assert_eq!(error.0, 503);
        assert!(start.elapsed() <= Duration::from_secs(9));
    }

    #[tokio::test]
    async fn reference_sources_64_batches_of_32_share_only_within_request() {
        use futures_util::{stream, StreamExt};
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let (app, mock) = configured(Router::new().fallback(get(move |uri: Uri| {
            counter.fetch_add(1, Ordering::SeqCst);
            async move {
                assert_eq!(uri.path(), "/repos/fixture-org/book");
                Json(json!({"full_name":"fixture-org/book","owner":{"id":7,"login":"fixture-org"}}))
            }
        })))
        .await;
        let refs = (0..32).map(|i|json!({"citation":"Book","url":format!("https://github.com/fixture-org/book/blob/main/{i}.lean")})).collect::<Vec<_>>();
        let mut off = Application::new(defaults(), &Settings::new())
            .await
            .unwrap();
        Arc::get_mut(&mut off)
            .unwrap()
            .reference_sources
            .test_origin(mock.url.clone());
        assert!(Check::new(&off).references(&refs, "").await.is_ok());
        assert!(Check::new(&app)
            .references(&json!([{"url":"https://example.org/book"}]), "")
            .await
            .is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let mut times = stream::iter(0..64)
            .map(|_| async {
                let start = Instant::now();
                assert!(Check::new(&app).references(&refs, "").await.is_ok());
                start.elapsed()
            })
            .buffer_unordered(8)
            .collect::<Vec<_>>()
            .await;
        times.sort_unstable();
        let p95 = times[60];
        println!(
            "reference sources 64 x 32 concurrency=8 p95={p95:?} max={:?}",
            times[63]
        );
        assert!(p95 < Duration::from_secs(1));
        assert_eq!(calls.load(Ordering::SeqCst), 64);
    }
}
