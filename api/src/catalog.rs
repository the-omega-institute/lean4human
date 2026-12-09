use super::*;
use serde::{Deserialize, Serialize};
use summer_web::extractor::Component;
use utoipa::{OpenApi, ToSchema};

#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Layout {
    Workspace,
    Gallery,
    Focus,
    Corporate,
}
#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Theme {
    Nyx,
    Cma,
    Chronoai,
}
/// The trusted service identity published to hosted NyxID users.
#[derive(Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentService {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_slug: Option<String>,
}
impl AgentService {
    pub fn from_settings(env: &Settings) -> std::result::Result<Option<Self>, Box<dyn Error>> {
        let primary = env.get("NYXID_SERVICE_ID");
        let slug = env.get("NYXID_CATALOG_SLUG");
        let catalog_id = env.get("NYXID_CATALOG_SERVICE_ID");
        let valid_slug = slug.is_some_and(|slug| {
            (1..=128).contains(&slug.len())
                && !slug.starts_with('-')
                && slug
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
        use config_policy::Service;
        match config_policy::service(
            primary.is_some(),
            slug.is_some(),
            catalog_id.is_some(),
            valid_slug,
            catalog_id.is_some_and(|id| identity::ident(id)),
        ) {
            Service::Direct => Ok(primary.map(|id| Self {
                id: id.clone(),
                catalog_slug: None,
            })),
            Service::Catalog => Ok(Some(Self {
                id: catalog_id.expect("complete catalog binding").clone(),
                catalog_slug: slug.cloned(),
            })),
            Service::Incomplete => {
                Err("configure both NyxID catalog settings and proxy identity".into())
            }
            Service::Invalid => Err("invalid NyxID catalog slug or service ID".into()),
        }
    }
}
#[derive(Clone, Deserialize, Serialize, ToSchema)]
pub struct AppConfig {
    #[schema(min_length = 1, max_length = 80)]
    name: String,
    #[serde(rename = "permissionNamespace")]
    pub permission_namespace: String,
    #[schema(inline)]
    layout: Layout,
    #[schema(inline)]
    theme: Theme,
    #[serde(default)]
    assistant: bool,
    #[serde(
        rename = "agentService",
        skip_deserializing,
        skip_serializing_if = "Option::is_none"
    )]
    pub agent_service: Option<AgentService>,
}
impl AppConfig {
    pub fn parse(value: Value, env: &Settings) -> std::result::Result<Self, Box<dyn Error>> {
        let mut config: Self = serde_json::from_value(value)?;
        if !config_policy::name(
            config.name.trim().chars().count(),
            config.name.chars().any(char::is_control),
        ) {
            return Err("invalid app.config.json name".into());
        }
        config.name = config.name.trim().into();
        let namespace = config.permission_namespace.as_bytes();
        if !matches!(namespace.first(), Some(b'a'..=b'z'))
            || namespace.len() > 64
            || !namespace
                .iter()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
        {
            return Err("invalid app.config.json permissionNamespace".into());
        }
        let enabled = env
            .get("NYX_ASSISTANT_ENABLED")
            .map(|v| v.parse())
            .transpose()?;
        config.assistant = config_policy::assistant(enabled);
        Ok(config)
    }
}
#[derive(Serialize, ToSchema)]
struct Health {
    status: &'static str,
}
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
struct Identity {
    subject: String,
    service_id: String,
}
#[utoipa::path(get,path="/api/healthz",responses((status=200,description="Service is ready",body=Health)))]
async fn health() -> Json<Health> {
    Json(Health { status: "ok" })
}
/// Read the app name and default appearance
#[utoipa::path(get,path="/api/app",operation_id="getAppConfig",responses((status=200,description="Published application defaults",body=AppConfig)))]
async fn app_config(Component(a): Component<App>) -> Json<AppConfig> {
    Json(a.config.clone())
}
/// Read the caller's verified NyxID identity
#[utoipa::path(get,path="/api/v1/me",operation_id="getMyIdentity",security(("NyxIDProxy"=[])),responses((status=200,description="Verified caller",body=Identity),(status=401,description="Invalid assertion"),(status=503,description="Identity service unavailable")))]
async fn me(State(a): State<App>, h: HeaderMap) -> Result<Json<Identity>> {
    let c = auth::account_assertion(&a, &h).await?;
    Ok(Json(Identity {
        subject: c["sub"].as_str().unwrap().into(),
        service_id: c["nyx_service_id"].as_str().unwrap().into(),
    }))
}
#[derive(OpenApi)]
#[openapi(paths(health, app_config, me, github::status, github::unlink, github::start, github::callback, contributions::list, contributors::read, honors::read, leaderboard::read, permissions::read, permissions::update, permissions::options, permissions::read_service_account_grant, permissions::update_service_account_grant),
    components(schemas(Health, AppConfig, Identity, github::Status, github::Authorization, github::Identity,
        contributions::ContributionPage, contributions::Contribution, leaderboard::Leaderboard, leaderboard::Rankings, leaderboard::LeaderboardEntry, leaderboard::CategoryEntry,
        leaderboard::RepresentativeSolution, leaderboard::RecentHighlight, leaderboard::LeaderboardTotals,
        contributors::PublicContributorProfile, contributors::ContributorWork, proofs::ProofHonorsTotals,
        catalog_policy::HonorCategory, catalog_policy::MilestoneKind, catalog_policy::MilestoneVisibility,
        honors::AccountHonors, honors::ProofHonors, honors::LatestEvidence, honors::HonorMilestone,
        papers::activity::PaperHonors, papers::HonorRestriction,
        permissions::OrganizationPermissions, permissions::ActionPermissions, permissions::Edit, permissions::ClaimOptions, permissions::ServiceAccountGrant, permissions::ServiceAccountGrantUpdate)),
    servers((url = "/")))]
struct Catalog;
pub fn document(config: &AppConfig) -> Value {
    let mut spec = serde_json::to_value(
        Catalog::openapi()
            .merge_from(problems::ProblemCatalog::openapi())
            .merge_from(votes::VoteCatalog::openapi())
            .merge_from(papers::openapi()),
    )
    .unwrap();
    spec["info"] = json!({"title":config.name,"version":"1.0.0"});
    let discussions: Value =
        serde_json::from_str(include_str!("discussion-openapi.json")).expect("discussion catalog");
    for k in ["securitySchemes", "responses"] {
        spec["components"][k] = json!({});
    }
    let publishing: Value = serde_json::from_str(include_str!("publishing-openapi.json"))
        .expect("problem publishing catalog");
    for mut feature in [discussions, publishing] {
        for path in [
            "/paths",
            "/components/schemas",
            "/components/responses",
            "/components/securitySchemes",
        ] {
            if let Some(entries) = feature.pointer_mut(path).and_then(Value::as_object_mut) {
                spec.pointer_mut(path)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .append(entries);
            }
        }
    }
    spec["components"]["securitySchemes"]["GitHubWebhookHmac"] = json!({
        "type": "apiKey",
        "in": "header",
        "name": "X-Hub-Signature-256",
        "description": "GitHub HMAC-SHA256 over the original request bytes."
    });
    let proofs: Value =
        serde_json::from_str(include_str!("proof-openapi.json")).expect("proof catalog");
    for (path, operation) in proofs.as_object().unwrap() {
        spec["paths"][path] = operation.clone();
    }
    spec["components"]["securitySchemes"]["NyxIDGrantDelegation"] = json!({
        "type": "apiKey", "in": "header", "name": "X-NyxID-Delegation-Token",
        "description": "A short-lived account:read token injected by the designated NyxID service connection."
    });
    spec
}

// OpenAPI security alternatives are OR-ed. Schemes within an alternative are AND-ed.
fn nyxid_security(requirement: &Value) -> bool {
    let Some(schemes) = requirement.as_object() else {
        return false;
    };
    let has = |key| {
        schemes
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    };
    match schemes.len() {
        0 => true,
        1 => has("NyxIDProxy"),
        2 => has("NyxIDProxy") && (has("NyxIDDelegation") || has("NyxIDForwardedBearer")),
        _ => false,
    }
}

fn nyxid_document(mut spec: Value) -> Value {
    let default_security = spec.get("security").cloned();
    // Each published operation below carries its effective security, including inherited rules.
    spec.as_object_mut().unwrap().remove("security");
    spec["paths"].as_object_mut().unwrap().retain(|_, item| {
        let mut has_operation = false;
        item.as_object_mut().unwrap().retain(|method, operation| {
            if !matches!(
                method.as_str(),
                "get" | "put" | "post" | "delete" | "options" | "head" | "patch" | "trace"
            ) {
                return true;
            }
            if let Some(security) = operation.get("security").or(default_security.as_ref()) {
                let Some(alternatives) = security.as_array() else {
                    return false;
                };
                let allowed: Vec<_> = alternatives
                    .iter()
                    .filter(|rule| nyxid_security(rule))
                    .cloned()
                    .collect();
                if !alternatives.is_empty() && allowed.is_empty() {
                    return false;
                }
                operation["security"] = Value::Array(allowed);
            }
            has_operation = true;
            true
        });
        has_operation
    });
    spec
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/healthz", get(health))
        .route("/api/app", get(app_config))
        .route("/api/v1/me", get(me))
        .route(
            "/api/openapi.json",
            get(|State(a): State<App>| async move { Json(a.spec.clone()) }),
        )
        .route(
            "/api/nyxid/openapi.json",
            get(|State(a): State<App>| async move { Json(nyxid_document(a.spec.clone())) }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_respects_inherited_security_and_operation_overrides() {
        let spec = json!({
            "security": [{"BrowserSession": []}],
            "paths": { "/entries": {
                "get": {},
                "post": {"security": [
                    {"NyxIDProxy": []},
                    {"NyxIDProxy": [], "NyxIDDelegation": []},
                    {"NyxIDProxy": [], "NyxIDForwardedBearer": []},
                    {"NyxIDDelegation": []},
                    {"NyxIDForwardedBearer": []},
                    {"NyxIDProxy": [], "NyxIDDelegation": [], "BrowserSession": []}
                ]},
                "put": {"security": [{"NyxIDProxy": [], "BrowserSession": []}]},
                "head": {"security": []}
            }}
        });
        let catalog = nyxid_document(spec);
        assert_eq!(
            catalog["paths"]["/entries"],
            json!({
                "post": {"security": [
                    {"NyxIDProxy": []},
                    {"NyxIDProxy": [], "NyxIDDelegation": []},
                    {"NyxIDProxy": [], "NyxIDForwardedBearer": []}
                ]},
                "head": {"security": []}
            })
        );
    }
}
