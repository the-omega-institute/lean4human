mod access_policy;
mod auth;
mod catalog;
mod catalog_policy;
mod config_policy;
mod contributions;
mod discussions;
mod github;
mod github_binding;
mod identity;
mod leaderboard;
mod pagination;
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
use summer::plugin::MutableComponentRegistry;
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
    account_contributions: contributions::AccountContributions,
    leaderboard: ActorRef<leaderboard::ContributorBoard>,
    catalog_overview: ActorRef<problems::CatalogOverviewBoard>,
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
}
impl Application {
    async fn new(config: Value, env: &Settings) -> std::result::Result<App, Box<dyn Error>> {
        let mut config = catalog::AppConfig::parse(config, env)?;
        let agent_service = catalog::AgentService::from_settings(env)?;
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
            .build()?;
        let browser = auth::Browser::new(env)?;
        let base = env.get("NYXID_BASE_URL").cloned().unwrap_or_else(|| {
            browser.as_ref().map_or("https://api.nyxid.ai".into(), |b| {
                b.discovery.origin().ascii_serialization()
            })
        });
        let org_base = identity::endpoint(&base, false)?;
        if org_base.path() != "/" {
            return Err("NYXID_BASE_URL must be an origin".into());
        }
        let store = Arc::new(store::Store::new(env).await?);
        let github = github::GitHub::new(env, browser.as_ref(), &store.db)?;
        let deployed_org = env.get("NYXID_ORG_ID");
        let publisher_org = env.get("L4H_PUBLISHER_ORG_ID");
        if matches!((deployed_org, publisher_org), (Some(a), Some(b)) if a != b) {
            return Err(
                "NYXID_ORG_ID and L4H_PUBLISHER_ORG_ID must identify the same organization".into(),
            );
        }
        let organization_id = deployed_org.or(publisher_org).cloned();
        if organization_id
            .as_deref()
            .is_some_and(|id| !auth::org_id(id))
        {
            return Err("invalid NyxID organization ID".into());
        }
        let problem_provisioner = provisioning::ProblemProvisioner::new(&store.db, env)?;
        let app_secret = env
            .get("GITHUB_WEBHOOK_SECRET")
            .filter(|key| !key.is_empty());
        let repository_secret = env
            .get("GITHUB_REPOSITORY_WEBHOOK_SECRET")
            .filter(|key| !key.is_empty());
        if app_secret.is_some() && app_secret == repository_secret {
            return Err("GitHub App and repository webhooks require distinct secrets".into());
        }
        let identity = identity::Verifier::new(env, &store.db, agent_service.as_ref())?;
        let public_problems = Arc::new(problems::PublicProblems::default());
        let problem_votes = Arc::new(votes::ProblemVotes::default());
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
            browser,
            github,
            org_base,
            organization_id,
            actions: permissions::ACTIONS,
            policy_cache: Default::default(),
            identity,
            leaderboard: leaderboard::ContributorBoard::spawn(leaderboard::ContributorSource(
                store.db.clone(),
            )),
            catalog_overview: problems::CatalogOverviewBoard::spawn(problems::OverviewSource(
                store.clone(),
                public_problems.clone(),
            )),
            catalog_taxonomy: problems::CatalogTaxonomyBoard::spawn(problems::TaxonomySource(
                store.clone(),
                public_problems.clone(),
            )),
            hot_problems: votes::HotProblemsBoard::spawn(votes::HotProblemsSource {
                store: store.clone(),
                catalog: public_problems.clone(),
                votes: problem_votes.clone(),
            }),
            store,
            public_problems,
            problem_votes,
            account_contributions: contributions::AccountContributions::default(),
        }))
    }
}
fn portal(app: App) -> summer::app::AppBuilder {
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
        .with_state(app.clone());
    let mut portal = summer::App::new();
    portal
        .use_config_str("")
        .add_component(app)
        .add_router(routes)
        .add_plugin(WebPlugin);
    portal
}

#[cfg(test)]
async fn router(app: App) -> std::result::Result<Router, Box<dyn Error>> {
    Ok(summer_web::finalize_router(&portal(app).build().await?, ""))
}

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn Error>> {
    let env = env::vars().collect::<Settings>();
    let config = std::fs::read_to_string(
        env.get("APP_CONFIG_PATH")
            .map(String::as_str)
            .unwrap_or("../app.config.json"),
    )?;
    let app = Application::new(serde_json::from_str(&config)?, &env).await?;
    let runtime = portal(app.clone()).build().await?;
    let api = summer_web::finalize_router(&runtime, "");
    let port = env.get("PORT").map_or(Ok(3001), |p| p.parse::<u16>())?;
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    println!("Chrono API listening on {}", listener.local_addr()?);
    let server =
        axum::serve(listener, api).with_graceful_shutdown(summer::signal::shutdown_signal("api"));
    let served = tokio::select! {
        result = server => result,
        _ = app.problem_provisioner.run_pending_publishers() => unreachable!(),
        _ = proofs::run_pending(&app) => unreachable!(),
        _ = papers::execution::run_pending(&app) => unreachable!(),
    };
    let stops = tokio::join!(
        app.leaderboard.stop_gracefully(),
        app.catalog_overview.stop_gracefully(),
        app.catalog_taxonomy.stop_gracefully(),
        app.hot_problems.stop_gracefully(),
    );
    tokio::join!(
        app.leaderboard.wait_for_shutdown(),
        app.catalog_overview.wait_for_shutdown(),
        app.catalog_taxonomy.wait_for_shutdown(),
        app.hot_problems.wait_for_shutdown(),
    );
    stops.0?;
    stops.1?;
    stops.2?;
    stops.3?;
    served?;
    Ok(())
}
