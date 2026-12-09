mod access_policy;
mod actor_network;
mod auth;
mod catalog;
mod catalog_policy;
mod config_policy;
mod contributions;
mod contributors;
mod discussions;
mod file_routing;
mod github;
mod github_binding;
mod honors;
mod honors_projection;
mod identity;
mod leaderboard;
mod live;
mod logging;
mod pagination;
mod paper_dispatch;
mod papers;
mod permissions;
mod problem_ids;
mod problems;
mod proofs;
mod provisioning;
mod publication_policy;
mod publishing;
mod replay;
mod snapshots;
mod store;
mod tag_filter_budget;
mod tags;
#[cfg(test)]
#[path = "../tests/http.rs"]
mod test_http;
mod votes;

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use kameo::actor::{ActorRef, Spawn};
use serde_json::{json, Value};
use std::{collections::HashMap, env, error::Error, sync::Arc, time::Duration};
use summer::{plugin::MutableComponentRegistry, tracing};
use summer_web::{WebConfigurator, WebPlugin};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocaleRegistry {
    default_locale: String,
    locales: Vec<SiteLocale>,
}
#[derive(serde::Deserialize)]
struct SiteLocale {
    code: String,
}
static LOCALES: std::sync::LazyLock<LocaleRegistry> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../locales.json")).expect("locale registry")
});

fn registered_locale(code: &str) -> Option<&'static str> {
    LOCALES
        .locales
        .iter()
        .find(|locale| locale.code == code)
        .map(|locale| locale.code.as_str())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LocaleQuery {
    locale: Option<String>,
}

impl LocaleQuery {
    fn resolve(&self) -> Result<&'static str> {
        match self.locale.as_deref() {
            Some(code) => registered_locale(code).ok_or_else(|| invalid("invalid_problem_locale")),
            None => Ok(&LOCALES.default_locale),
        }
    }
}

fn display_locales(locale: &str) -> impl Iterator<Item = &str> {
    std::iter::once(locale)
        .chain((locale != LOCALES.default_locale).then_some(LOCALES.default_locale.as_str()))
}

type Settings = HashMap<String, String>;
type App = Arc<Application>;
type Result<T> = std::result::Result<T, ApiError>;
#[derive(Debug, Clone, Copy)]
struct ApiError(StatusCode, &'static str);
type JsonError = (StatusCode, Json<Value>);
impl From<ApiError> for JsonError {
    fn from(error: ApiError) -> Self {
        (error.0, Json(json!({"error": error.1})))
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        JsonError::from(self).into_response()
    }
}
impl From<mongodb::error::Error> for ApiError {
    fn from(_: mongodb::error::Error) -> Self {
        Self(StatusCode::SERVICE_UNAVAILABLE, "database_unavailable")
    }
}
fn invalid(code: &'static str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, code)
}
const MISSING: ApiError = ApiError(StatusCode::NOT_FOUND, "not_found");
const DENIED: ApiError = ApiError(StatusCode::FORBIDDEN, "forbidden");
const CHANGED: ApiError = ApiError(StatusCode::CONFLICT, "visibility_conflict");
const LOGIN: ApiError = ApiError(StatusCode::UNAUTHORIZED, "sign_in_required");
const METHOD: ApiError = ApiError(StatusCode::METHOD_NOT_ALLOWED, "method_not_allowed");
pub struct Application {
    config: catalog::AppConfig,
    spec: Value,
    pub problem_provisioner: provisioning::ProblemProvisioner,
    store: Arc<store::Store>,
    public_problems: Arc<problems::PublicProblems>,
    problem_votes: Arc<votes::ProblemVotes>,
    leaderboard_feed: live::Feed,
    hot_feed: live::Feed,
    leaderboard: ActorRef<leaderboard::ContributorBoard>,
    contributor_profiles: ActorRef<contributors::ContributorProfiles>,
    catalog_overview: problems::overview_view::LedgerView,
    catalog_taxonomy: ActorRef<problems::CatalogTaxonomyBoard>,
    hot_problems: ActorRef<votes::HotProblemsBoard>,
    identity: identity::Verifier,
    browser: Option<auth::Browser>,
    github: github::GitHub,
    org_base: url::Url,
    organization_id: Option<String>,
    actions: &'static [&'static permissions::Action],
    policy_cache: permissions::PolicyCache,
    http: reqwest::Client,
    github_webhook_key: Option<ring::hmac::Key>,
    github_repository_webhook_key: Option<ring::hmac::Key>,
    proof_wakeup: tokio::sync::Notify,
    paper_decisions: papers::decision::Decisions,
    paper_dispatch: paper_dispatch::Dispatch,
    actor_network: actor_network::ActorNetwork,
}
impl Application {
    async fn new(config: Value, env: &Settings) -> std::result::Result<App, &'static str> {
        let mut config = catalog::AppConfig::parse(config, env).map_err(|_| "app_config")?;
        let agent_service =
            catalog::AgentService::from_settings(env).map_err(|_| "catalog_service_config")?;
        // The account links and bundled widget use the hosted NyxID console.
        if env
            .get("NYXID_JWT_ISSUER")
            .is_some_and(|issuer| issuer == "https://nyx-api.chrono-ai.fun")
        {
            config.agent_service = agent_service.clone();
        }
        let spec = catalog::document(&config);
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| "initialize_http_client")?;
        let browser = auth::Browser::new(env).map_err(|_| "browser_oauth_config")?;
        let base = env.get("NYXID_BASE_URL").cloned().unwrap_or_else(|| {
            browser.as_ref().map_or("https://api.nyxid.ai".into(), |b| {
                b.discovery.origin().ascii_serialization()
            })
        });
        let org_base = identity::endpoint(&base, false).map_err(|_| "nyxid_origin")?;
        if org_base.path() != "/" {
            return Err("nyxid_origin");
        }
        let store = Arc::new(
            store::Store::new(env)
                .await
                .map_err(|_| "initialize_database")?,
        );
        let github =
            github::GitHub::new(env, browser.as_ref(), &store.db).map_err(|_| "github_config")?;
        let deployed_org = env.get("NYXID_ORG_ID");
        let publisher_org = env.get("L4H_PUBLISHER_ORG_ID");
        if matches!((deployed_org, publisher_org), (Some(a), Some(b)) if a != b) {
            return Err("organization_scope_mismatch");
        }
        let organization_id = deployed_org.or(publisher_org).cloned();
        if organization_id
            .as_deref()
            .is_some_and(|id| !auth::org_id(id))
        {
            return Err("organization_id");
        }
        let actor_network =
            actor_network::ActorNetwork::new(store.durable_collection("paperDispatch"));
        let mut problem_provisioner = provisioning::ProblemProvisioner::new(&store.db, env)
            .map_err(|_| "provisioner_config")?;
        problem_provisioner.configure_file_routes(
            store.durable_collection("githubFileOwners"),
            actor_network.clone(),
        );
        let app_secret = env
            .get("GITHUB_WEBHOOK_SECRET")
            .filter(|key| !key.is_empty());
        let repository_secret = env
            .get("GITHUB_REPOSITORY_WEBHOOK_SECRET")
            .filter(|key| !key.is_empty());
        if app_secret.is_some() && app_secret == repository_secret {
            return Err("webhook_secret_collision");
        }
        let identity = identity::Verifier::new(env, &store.db, agent_service.as_ref())
            .map_err(|_| "identity_verifier_config")?;
        let public_problems = Arc::new(problems::PublicProblems::default());
        let problem_votes = Arc::new(votes::ProblemVotes::default());
        let leaderboard_feed = live::Feed::default();
        let hot_feed = live::Feed::invalidations();
        let leaderboard = leaderboard::ContributorBoard::spawn(leaderboard::ContributorSource(
            store.clone(),
            leaderboard_feed.clone(),
        ));
        Ok(Arc::new(Self {
            config,
            spec,
            problem_provisioner,
            http,
            github_webhook_key: app_secret
                .map(|secret| ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes())),
            github_repository_webhook_key: repository_secret
                .map(|secret| ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes())),
            proof_wakeup: tokio::sync::Notify::new(),
            paper_decisions: Default::default(),
            paper_dispatch: Default::default(),
            actor_network,
            browser,
            github,
            org_base,
            organization_id,
            actions: permissions::ACTIONS,
            policy_cache: Default::default(),
            identity,
            catalog_overview: problems::overview_view::LedgerView::new(store.clone()),
            leaderboard,
            contributor_profiles: contributors::ContributorProfiles::spawn(
                contributors::ContributorProfiles::new(store.clone()),
            ),
            catalog_taxonomy: problems::CatalogTaxonomyBoard::spawn(problems::TaxonomySource(
                store.clone(),
                public_problems.clone(),
            )),
            hot_problems: votes::HotProblemsBoard::spawn(votes::HotProblemsSource {
                store: store.clone(),
                catalog: public_problems.clone(),
                votes: problem_votes.clone(),
                feed: hot_feed.clone(),
            }),
            store,
            leaderboard_feed,
            hot_feed,
            public_problems,
            problem_votes,
        }))
    }
}
fn register_routes(portal: &mut summer::app::AppBuilder, app: App) {
    let routes = catalog::routes()
        .route("/api/auth/nyxid/login", get(auth::login))
        .route(auth::AUTHORIZE_PATH, get(auth::authorize))
        .route("/api/auth/nyxid/callback", get(auth::callback))
        .route("/api/auth/nyxid/session", get(auth::session))
        .route("/api/auth/nyxid/logout", post(auth::logout))
        .route("/api/auth/nyxid/service", post(auth::service_setup::start))
        .merge(github::routes())
        .merge(discussions::routes())
        .merge(problems::routes())
        .merge(votes::routes())
        .merge(publishing::routes())
        .merge(papers::routes())
        .merge(permissions::routes())
        .route("/api/v1/account/contributions", get(contributions::list))
        .route("/api/v1/account/honors", get(honors::read))
        .route("/api/v1/contributors/{githubId}", get(contributors::read))
        .route("/api/v1/leaderboard/live", get(live::leaderboard))
        .route("/api/v1/problems/overview/live", get(live::overview))
        .route("/api/v1/problems/hot/live", get(live::hot))
        .route("/api/v1/leaderboard", get(leaderboard::read))
        .merge(proofs::routes())
        .fallback(|| async { MISSING })
        .method_not_allowed_fallback(|| async { METHOD })
        .layer(axum::middleware::map_response(
            |mut r: Response| async move {
                for (k, v) in [
                    ("cache-control", "no-store"),
                    ("x-content-type-options", "nosniff"),
                    ("referrer-policy", "no-referrer"),
                ] {
                    r.headers_mut().insert(k, v.parse().unwrap());
                }
                r
            },
        ))
        .layer(axum::middleware::from_fn(logging::request))
        .with_state(app.clone());
    portal
        .add_component(app)
        .add_router(routes)
        .add_plugin(WebPlugin);
}

#[cfg(test)]
async fn router(app: App) -> std::result::Result<Router, Box<dyn Error>> {
    let mut portal = summer::App::new();
    portal.use_config_str(include_str!("../config/app.toml"));
    register_routes(&mut portal, app);
    Ok(summer_web::finalize_router(&portal.build().await?, ""))
}

async fn load_application(env: &Settings) -> std::result::Result<App, &'static str> {
    let config = std::fs::read_to_string(
        env.get("APP_CONFIG_PATH")
            .map(String::as_str)
            .unwrap_or("../app.config.json"),
    )
    .map_err(|_| "read_config")?;
    let config = serde_json::from_str(&config).map_err(|_| "parse_config")?;
    Application::new(config, env).await
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match serve().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(stage) => {
            tracing::error!(event = "service_failed", stage);
            std::process::ExitCode::FAILURE
        }
    }
}

async fn serve() -> std::result::Result<(), &'static str> {
    let env = env::vars().collect::<Settings>();
    provisioning::github::configure_repository_owner(
        env.get("L4H_GITHUB_ORGANIZATION").map(String::as_str),
    )
    .map_err(|_| "invalid_github_repository_owner")?;
    let mut portal = summer::App::new();
    portal.use_config_str(include_str!("../config/app.toml"));
    let app = match load_application(&env).await {
        Ok(app) => app,
        Err(stage) => {
            // Install the configured formatter even when the application cannot start.
            portal.build().await.map_err(|_| "initialize_runtime")?;
            return Err(stage);
        }
    };
    register_routes(&mut portal, app.clone());
    let runtime = portal.build().await.map_err(|_| "initialize_runtime")?;
    let api = summer_web::finalize_router(&runtime, "");
    let port = env
        .get("PORT")
        .map_or(Ok(3001), |p| p.parse::<u16>())
        .map_err(|_| "parse_port")?;
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|_| "bind_listener")?;
    let port = listener
        .local_addr()
        .map_err(|_| "read_listener_address")?
        .port();
    let background_app = app.clone();
    let indexes = tokio::spawn(async move {
        match background_app.store.initialize_catalog_indexes().await {
            Ok(()) => tracing::info!(event = "catalog_indexes_initialized"),
            Err(ApiError(_, code)) => {
                tracing::warn!(event = "catalog_indexes_initialization_failed", code)
            }
        }
        match honors_projection::initialize_index(&background_app.store).await {
            Ok(()) => tracing::info!(event = "honors_projection_index_initialized"),
            Err(ApiError(_, code)) => {
                tracing::warn!(
                    event = "honors_projection_index_initialization_failed",
                    code
                )
            }
        }
        honors_projection::run(&background_app).await;
    });
    let publisher = app.catalog_overview.run();
    tokio::pin!(publisher);
    tracing::info!(event = "service_listening", port);
    let server =
        axum::serve(listener, api).with_graceful_shutdown(summer::signal::shutdown_signal("api"));
    let served = tokio::select! {
        result = server => result,
        _ = &mut publisher => unreachable!(),
        _ = provisioning::ProblemProvisioner::run_pending_publishers(&app) => unreachable!(),
        _ = proofs::run_pending(&app) => unreachable!(),
        _ = papers::execution::run_pending(&app) => unreachable!(),
    };
    indexes.abort();
    let _ = indexes.await;
    let dispatch = app.paper_dispatch.shutdown(&app).await;
    let provisioner = app.problem_provisioner.shutdown().await;
    app.actor_network.shutdown().await;
    let stops = tokio::join!(
        app.leaderboard.stop_gracefully(),
        app.catalog_taxonomy.stop_gracefully(),
        app.hot_problems.stop_gracefully(),
        app.contributor_profiles.stop_gracefully(),
    );
    tokio::join!(
        app.leaderboard.wait_for_shutdown(),
        app.catalog_taxonomy.wait_for_shutdown(),
        app.hot_problems.wait_for_shutdown(),
        app.contributor_profiles.wait_for_shutdown(),
    );
    provisioner.map_err(|_| "stop_github_actors")?;
    dispatch.map_err(|_| "stop_paper_dispatch")?;
    stops.0.map_err(|_| "stop_leaderboard")?;
    stops.1.map_err(|_| "stop_catalog_taxonomy")?;
    stops.2.map_err(|_| "stop_hot_problems")?;
    stops.3.map_err(|_| "stop_contributor_profiles")?;
    served.map_err(|_| "serve_http")?;
    tracing::info!(event = "service_stopped");
    Ok(())
}
