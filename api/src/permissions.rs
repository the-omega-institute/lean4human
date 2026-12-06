use super::*;
use axum::{extract::Path, http::Method};
use casbin::{CoreApi, DefaultModel, Enforcer, MemoryAdapter, MgmtApi};
use mongodb::{
    bson::doc,
    error::{ErrorKind, WriteFailure},
    Collection,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tokio::sync::Mutex;
use utoipa::ToSchema;

mod decision;

pub struct Action {
    pub supports_proxy_condition: bool,
    pub service_account_scope: Option<&'static str>,
    pub id: &'static str,
    pub default_roles: &'static [&'static str],
}

pub const MODERATE_COMMENTS: Action = Action {
    id: "discussion.moderate-comments",
    supports_proxy_condition: false,
    service_account_scope: None,
    default_roles: &["admin"],
};
pub const CREATE_THREAD: Action = Action {
    id: "discussion.create-thread",
    default_roles: &["admin", "member"],
    supports_proxy_condition: true,
    service_account_scope: None,
};
pub const READ_PROBLEMS: Action = Action {
    service_account_scope: None,
    id: "problem.read",
    default_roles: &["admin"],
    supports_proxy_condition: true,
};
pub const EDIT_PROBLEMS: Action = Action {
    service_account_scope: None,
    id: "problem.edit",
    default_roles: &["admin"],
    supports_proxy_condition: true,
};
pub const PUBLISH_PROBLEMS: Action = Action {
    service_account_scope: Some("lean4human:problem.publish"),
    id: "problem.publish",
    default_roles: &["admin"],
    supports_proxy_condition: true,
};
pub const REVIEW_PROOFS: Action = Action {
    service_account_scope: None,
    id: "proof.review",
    default_roles: &["admin"],
    supports_proxy_condition: true,
};
pub const ACTIONS: &[&Action] = &[
    &MODERATE_COMMENTS,
    &CREATE_THREAD,
    &READ_PROBLEMS,
    &EDIT_PROBLEMS,
    &PUBLISH_PROBLEMS,
    &REVIEW_PROOFS,
];
const ROLES: &[&str] = &["admin", "member", "viewer"];
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "policy_conflict");
const POLICY_ERROR: ApiError = ApiError(StatusCode::INTERNAL_SERVER_ERROR, "invalid_policy");
const MODEL: &str = r#"
[request_definition]
r = kind, subject, org, act
[policy_definition]
p = kind, subject, org, act
[policy_effect]
e = some(where (p.eft == allow))
[matchers]
m = r.kind == p.kind && r.subject == p.subject && r.org == p.org && r.act == p.act
"#;

#[derive(Clone, Copy)]
pub enum Principal<'a> {
    OrganizationRole(&'a str),
    ServiceAccount(&'a str),
}

impl<'a> Principal<'a> {
    fn fields(self) -> (&'static str, &'a str) {
        match self {
            Self::OrganizationRole(role) => ("role", role),
            Self::ServiceAccount(subject) => ("service_account", subject),
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Grant {
    action: String,
    roles: Vec<String>,
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Claim {
    Roles,
    Groups,
    Permissions,
}

impl Claim {
    fn field(self) -> &'static str {
        match self {
            Self::Roles => "roles",
            Self::Groups => "groups",
            Self::Permissions => "permissions",
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq, ToSchema)]
#[serde(untagged, deny_unknown_fields)]
enum ProxyCondition {
    Exact(#[schema(inline)] ExactClaim),
    Combined(ClaimAlternatives),
    AnyOf(ClaimPaths),
}

#[derive(Clone, Deserialize, Serialize, PartialEq, ToSchema)]
#[serde(deny_unknown_fields)]
struct ExactClaim {
    claim: Claim,
    value: String,
}

/// Every configured field must match at least one of its exact signed values.
#[derive(Clone, Deserialize, Serialize, PartialEq, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(min_properties = 1)]
struct ClaimAlternatives {
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "selected_values"
    )]
    #[schema(min_items = 1)]
    roles: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "selected_values"
    )]
    #[schema(min_items = 1)]
    groups: Vec<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "selected_values"
    )]
    #[schema(min_items = 1)]
    permissions: Vec<String>,
}

/// Match all fields in at least one path.
#[derive(Clone, Deserialize, Serialize, PartialEq, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ClaimPaths {
    #[schema(min_items = 1)]
    any_of: Vec<ClaimAlternatives>,
}

fn selected_values<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Vec<String>, D::Error> {
    let values = Vec::<String>::deserialize(d)?;
    if values.is_empty() {
        return Err(serde::de::Error::custom(
            "choose at least one value for this field",
        ));
    }
    Ok(values)
}

impl ClaimAlternatives {
    fn every_field(&self, accepts: impl Fn(Claim, &[String]) -> bool) -> bool {
        let fields = [
            (Claim::Roles, &self.roles),
            (Claim::Groups, &self.groups),
            (Claim::Permissions, &self.permissions),
        ];
        fields.iter().any(|(_, values)| !values.is_empty())
            && fields
                .into_iter()
                .all(|(claim, values)| values.is_empty() || accepts(claim, values))
    }

    fn valid(&self) -> bool {
        self.every_field(|_, values| values.iter().all(|value| valid_value(value)))
    }
}

impl ProxyCondition {
    fn valid(&self) -> bool {
        match self {
            Self::Exact(exact) => valid_value(&exact.value),
            Self::Combined(fields) => fields.valid(),
            Self::AnyOf(paths) => {
                !paths.any_of.is_empty() && paths.any_of.iter().all(ClaimAlternatives::valid)
            }
        }
    }

    fn matches(&self, claims: &Value) -> bool {
        let matches_field = |claim: Claim, alternatives: &[String]| {
            claims[claim.field()].as_array().is_some_and(|values| {
                values.iter().all(Value::is_string)
                    && values.iter().any(|value| {
                        alternatives
                            .iter()
                            .any(|required| value.as_str() == Some(required.as_str()))
                    })
            })
        };
        match self {
            Self::Exact(exact) => matches_field(exact.claim, std::slice::from_ref(&exact.value)),
            Self::Combined(fields) => fields.every_field(matches_field),
            Self::AnyOf(paths) => paths
                .any_of
                .iter()
                .any(|path| path.every_field(matches_field)),
        }
    }
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
struct Policy {
    #[serde(rename = "_id")]
    organization: String,
    revision: i64,
    overrides: Vec<Grant>,
    #[serde(default)]
    proxy_conditions: std::collections::BTreeMap<String, ProxyCondition>,
    #[serde(default)]
    service_accounts: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    verified_service_accounts: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    agent_key_grant_managers: std::collections::BTreeMap<String, Vec<String>>,
}

impl Policy {
    fn collection(a: &App) -> Collection<Self> {
        a.store.db.collection("organizationPermissions")
    }

    async fn read(a: &App, organization: &str) -> Result<Self> {
        Ok(Self::collection(a)
            .find_one(doc! {"_id": organization})
            .await?
            .unwrap_or_else(|| Self {
                organization: organization.into(),
                revision: 0,
                overrides: vec![],
                proxy_conditions: Default::default(),
                service_accounts: Default::default(),
                verified_service_accounts: Default::default(),
                agent_key_grant_managers: Default::default(),
            }))
    }

    fn roles(&self, action: &Action) -> (Vec<&str>, bool) {
        if let Some(grant) = self
            .overrides
            .iter()
            .find(|grant| grant.action == action.id)
        {
            (grant.roles.iter().map(String::as_str).collect(), true)
        } else {
            (action.default_roles.to_vec(), false)
        }
    }

    fn service_account_subjects(&self, action: &Action) -> Option<&[String]> {
        action.service_account_scope.map(|_| {
            self.service_accounts
                .get(action.id)
                .map(Vec::as_slice)
                .unwrap_or_default()
        })
    }

    fn grant_managers(&self, action: &Action) -> &[String] {
        self.agent_key_grant_managers
            .get(action.id)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    fn verified_accounts(&self, action: &Action) -> Option<&BTreeMap<String, String>> {
        self.verified_service_accounts.get(action.id)
    }

    async fn save(mut self, a: &App, expected_revision: i64) -> Result<Self> {
        self.revision = self.revision.checked_add(1).ok_or(POLICY_ERROR)?;
        let collection = Self::collection(a);
        if expected_revision == 0 {
            if let Err(error) = collection.insert_one(&self).await {
                if matches!(error.kind.as_ref(), ErrorKind::Write(WriteFailure::WriteError(e)) if e.code == 11000)
                {
                    return Err(CONFLICT);
                }
                return Err(error.into());
            }
        } else if collection
            .replace_one(
                doc! {"_id": &self.organization, "revision": expected_revision},
                &self,
            )
            .await?
            .matched_count
            == 0
        {
            return Err(CONFLICT);
        }
        Ok(self)
    }

    async fn enforcer(&self, actions: &[&Action]) -> casbin::Result<Enforcer> {
        let model = DefaultModel::from_str(MODEL).await?;
        let mut enforcer = Enforcer::new(model, MemoryAdapter::default()).await?;
        for action in actions {
            let roles = self
                .roles(action)
                .0
                .into_iter()
                .map(Principal::OrganizationRole);
            let accounts = self
                .service_account_subjects(action)
                .unwrap_or_default()
                .iter()
                .map(|id| Principal::ServiceAccount(id));
            for principal in roles.chain(accounts) {
                let (kind, subject) = principal.fields();
                enforcer
                    .add_policy(vec![
                        kind.into(),
                        subject.into(),
                        self.organization.clone(),
                        action.id.into(),
                    ])
                    .await?;
            }
        }
        Ok(enforcer)
    }

    fn view(
        self,
        subject: String,
        registered: &[&Action],
        agent_key_management_enabled: bool,
    ) -> Json<OrganizationPermissions> {
        let actions = registered
            .iter()
            .map(|action| {
                let (roles, overridden) = self.roles(action);
                ActionPermissions {
                    id: action.id,
                    default_roles: action.default_roles,
                    roles: roles.into_iter().map(str::to_owned).collect(),
                    overridden,
                    supports_proxy_condition: action.supports_proxy_condition,
                    proxy_condition: self.proxy_conditions.get(action.id).cloned(),
                    service_account_scope: action.service_account_scope,
                    service_account_subjects: self
                        .service_account_subjects(action)
                        .map(|ids| ids.to_vec()),
                    agent_key_grant_managers: (agent_key_management_enabled
                        && action.service_account_scope.is_some())
                    .then(|| self.grant_managers(action).to_vec()),
                    verified_service_account_subjects: (agent_key_management_enabled
                        && action.service_account_scope.is_some())
                    .then(|| {
                        self.verified_accounts(action)
                            .into_iter()
                            .flat_map(BTreeMap::keys)
                            .cloned()
                            .collect()
                    }),
                }
            })
            .collect();
        Json(OrganizationPermissions {
            organization_id: self.organization,
            subject,
            current_role: "admin",
            roles: ROLES,
            revision: self.revision,
            actions,
        })
    }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct OrganizationPermissions {
    organization_id: String,
    /// Verified subject of the signed-in administrator.
    subject: String,
    current_role: &'static str,
    /// NyxID organization roles available for this policy.
    roles: &'static [&'static str],
    revision: i64,
    actions: Vec<ActionPermissions>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ActionPermissions {
    id: &'static str,
    default_roles: &'static [&'static str],
    /// Effective roles after applying the stored override.
    roles: Vec<String>,
    overridden: bool,
    supports_proxy_condition: bool,
    proxy_condition: Option<ProxyCondition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_account_scope: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_account_subjects: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent_key_grant_managers: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    verified_service_account_subjects: Option<Vec<String>>,
}

pub(crate) fn service_account_id(subject: &str) -> bool {
    subject.len() == 36
        && subject.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

// Each check reads the authoritative Mongo document. Replicas can reuse their compiled
// Casbin model while its complete policy (including edits made directly in Mongo) matches.
#[derive(Default)]
pub struct PolicyCache(Mutex<Option<(Policy, Enforcer)>>);

pub async fn allowed(
    a: &App,
    organization: &str,
    principal: Principal<'_>,
    action: &Action,
    verified_claims: Option<&Value>,
) -> Result<bool> {
    let valid = match principal {
        Principal::OrganizationRole(role) => ROLES.contains(&role),
        Principal::ServiceAccount(subject) => service_account_id(subject),
    };
    if a.organization_id.as_deref() != Some(organization) || !valid {
        return Ok(false);
    }
    let policy = Policy::read(a, organization).await?;
    let automated = matches!(principal, Principal::ServiceAccount(_)) || verified_claims.is_some();
    let condition = policy.proxy_conditions.get(action.id).filter(|_| automated);
    let required = condition.is_some();
    let matches = condition
        .zip(verified_claims)
        .is_some_and(|(condition, claims)| condition.matches(claims));
    let mut cache = a.policy_cache.0.lock().await;
    let enforcer = match cache.as_ref() {
        Some((loaded, enforcer)) if *loaded == policy => enforcer,
        _ => {
            let enforcer = policy.enforcer(a.actions).await.map_err(|_| POLICY_ERROR)?;
            &cache.insert((policy, enforcer)).1
        }
    };
    let (kind, subject) = principal.fields();
    let granted = enforcer
        .enforce((kind, subject, organization, action.id))
        .map_err(|_| POLICY_ERROR)?;
    Ok(decision::permitted(granted, required, matches))
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/admin/permissions", get(read).put(update))
        .route("/api/v1/admin/permissions/claim-options", get(options))
        .route(
            "/api/v1/admin/permissions/actions/{action}/service-accounts/{subject}",
            get(read_service_account_grant).put(update_service_account_grant),
        )
        .layer(axum::extract::DefaultBodyLimit::max(8192))
}

#[derive(Serialize, ToSchema)]
pub(super) struct ServiceAccountGrant {
    revision: i64,
    allowed: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceAccountGrantUpdate {
    revision: i64,
    allowed: bool,
}

fn service_account_action(a: &App, action: &str, subject: &str) -> Result<&'static Action> {
    if !service_account_id(subject) {
        return Err(MISSING);
    }
    a.actions
        .iter()
        .copied()
        .find(|entry| entry.id == action && entry.service_account_scope.is_some())
        .ok_or(MISSING)
}

#[utoipa::path(get, path="/api/v1/admin/permissions/actions/{action}/service-accounts/{subject}",
    operation_id="getServiceAccountActionGrant", security(("NyxIDGrantAgentKey"=[])),
    params(("action"=String, Path), ("subject"=String, Path)),
    responses((status=200, description="Current grant and policy revision", body=ServiceAccountGrant),
        (status=403, description="Requires an authorized personal Agent Key and current organization administrator"),
        (status=404, description="Grant management or action is unavailable")))]
pub(super) async fn read_service_account_grant(
    State(a): State<App>,
    h: HeaderMap,
    Path((action, subject)): Path<(String, String)>,
) -> Result<Json<ServiceAccountGrant>> {
    let action = service_account_action(&a, &action, &subject)?;
    let org = a.organization_id.as_deref().ok_or(MISSING)?;
    let admin = auth::agent_key_grant_admin(&a, &h, org).await?;
    let policy = Policy::read(&a, org).await?;
    if !policy.grant_managers(action).contains(&admin.key_id) {
        return Err(DENIED);
    }
    Ok(Json(ServiceAccountGrant {
        revision: policy.revision,
        allowed: policy
            .service_account_subjects(action)
            .is_some_and(|ids| ids.contains(&subject)),
    }))
}

#[utoipa::path(put, path="/api/v1/admin/permissions/actions/{action}/service-accounts/{subject}",
    operation_id="updateServiceAccountActionGrant", security(("NyxIDGrantAgentKey"=[])),
    params(("action"=String, Path), ("subject"=String, Path),
        ("X-Chrono-Service-Account-Token"=Option<String>, Header, description="Live target Service Account access token for an allow decision")),
    request_body=ServiceAccountGrantUpdate,
    responses((status=200, description="Saved grant and policy revision", body=ServiceAccountGrant),
        (status=403, description="Admin membership, known ownership or a current target token is required"),
        (status=404, description="Grant management or action is unavailable"),
        (status=409, description="Policy revision changed")))]
pub(super) async fn update_service_account_grant(
    State(a): State<App>,
    h: HeaderMap,
    Path((action, subject)): Path<(String, String)>,
    Json(edit): Json<ServiceAccountGrantUpdate>,
) -> Result<Json<ServiceAccountGrant>> {
    let action = service_account_action(&a, &action, &subject)?;
    let org = a.organization_id.as_deref().ok_or(MISSING)?;
    let admin = auth::agent_key_grant_admin(&a, &h, org).await?;
    let mut policy = Policy::read(&a, org).await?;
    if !policy.grant_managers(action).contains(&admin.key_id) {
        return Err(DENIED);
    }
    if edit.revision != policy.revision {
        return Err(CONFLICT);
    }
    if edit.allowed {
        if policy
            .verified_accounts(action)
            .and_then(|accounts| accounts.get(&subject))
            != Some(&admin.issuer)
        {
            return Err(DENIED);
        }
        auth::verify_grant_target(
            &a,
            &h,
            &subject,
            action.service_account_scope.ok_or(MISSING)?,
        )
        .await?;
    }
    let accounts = policy.service_accounts.entry(action.id.into()).or_default();
    if accounts.contains(&subject) != edit.allowed {
        if edit.allowed {
            accounts.push(subject);
            accounts.sort_unstable();
        } else {
            accounts.retain(|id| id != &subject);
            if accounts.is_empty() {
                policy.service_accounts.remove(action.id);
            }
        }
        policy = policy.save(&a, edit.revision).await?;
    }
    Ok(Json(ServiceAccountGrant {
        revision: policy.revision,
        allowed: edit.allowed,
    }))
}

async fn administrator<'a>(
    a: &'a App,
    h: &HeaderMap,
    method: &Method,
) -> Result<(&'a str, auth::Actor)> {
    let org = a.organization_id.as_deref().ok_or(MISSING)?;
    let actor = auth::actor(a, h, method).await?.ok_or(LOGIN)?;
    if actor.kind != "browser" || actor.role(a, org).await?.as_deref() != Some("admin") {
        return Err(DENIED);
    }
    Ok((org, actor))
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClaimOptions {
    organization_id: String,
    subject: String,
    roles: Vec<String>,
    groups: Vec<String>,
    permissions: Vec<String>,
}

fn valid_value(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn selectable(data: &Value, field: &str) -> Result<Vec<String>> {
    let unavailable = ApiError(StatusCode::SERVICE_UNAVAILABLE, "claim_options_unavailable");
    let mut values = Vec::new();
    for item in data[field].as_array().ok_or(unavailable)? {
        let value = item.as_str().ok_or(unavailable)?;
        if valid_value(value) {
            values.push(value.to_owned());
        }
    }
    values.sort_unstable();
    values.dedup();
    Ok(values)
}

/// Read the current administrator's own NyxID claim values on demand.
#[utoipa::path(get, path="/api/v1/admin/permissions/claim-options", operation_id="getProxyClaimOptions",
    security(("BrowserSession"=[])),
    responses((status=200, description="Available signed-claim values for this administrator", body=ClaimOptions),
        (status=401, description="Sign in again"), (status=403, description="A current organization administrator is required"),
        (status=404, description="Unconfigured deployment"), (status=503, description="NyxID claim options unavailable")))]
pub(super) async fn options(State(a): State<App>, h: HeaderMap) -> Result<Json<ClaimOptions>> {
    let (org, actor) = administrator(&a, &h, &Method::GET).await?;
    let data = actor.introspect_browser_identity(&a).await?;
    let options = ClaimOptions {
        organization_id: org.to_owned(),
        subject: actor.user.subject,
        roles: selectable(&data, "roles")?,
        groups: selectable(&data, "groups")?,
        permissions: selectable(&data, "permissions")?,
    };
    Ok(Json(options))
}

/// Read effective role mappings for the deployment organization.
#[utoipa::path(get, path="/api/v1/admin/permissions", operation_id="getOrganizationPermissions",
    security(("BrowserSession"=[])),
    responses((status=200, description="Current policy and live administrator identity", body=OrganizationPermissions),
        (status=401, description="Sign in again to verify membership"),
        (status=403, description="Requires a browser session and a current administrator role"),
        (status=404, description="No deployment organization is configured"),
        (status=503, description="NyxID or policy storage is unavailable")))]
pub(super) async fn read(
    State(a): State<App>,
    h: HeaderMap,
) -> Result<Json<OrganizationPermissions>> {
    let (org, actor) = administrator(&a, &h, &Method::GET).await?;
    Ok(Policy::read(&a, org).await?.view(
        actor.user.subject,
        a.actions,
        a.agent_key_grant_service_id.is_some(),
    ))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Edit {
    organization_id: String,
    subject: String,
    revision: i64,
    action: String,
    /// Selected NyxID roles. Send an empty array to deny every role or null to restore the code default.
    #[schema(required = true)]
    #[serde(deserialize_with = "Deserialize::deserialize")]
    roles: Option<Vec<String>>,
    /// Omit to keep a condition, or send null to clear it. Match one selected value per field in at least one complete path.
    #[serde(default, deserialize_with = "condition_change")]
    #[schema(value_type = Option<ProxyCondition>)]
    proxy_condition: Option<Option<ProxyCondition>>,
    /// Exact NyxID service account IDs. Omit to preserve the grant or send an empty array to revoke it.
    service_account_subjects: Option<Vec<String>>,
    /// Parent Agent Key IDs permitted to manage this action. Omit to preserve the list.
    agent_key_grant_managers: Option<Vec<String>>,
    /// Verify and register candidates for Agent Key grants for this action. Omit to preserve the registry.
    verified_service_account_subjects: Option<Vec<String>>,
}

fn normalize_ids(mut ids: Vec<String>, error: &'static str) -> Result<Vec<String>> {
    ids.sort_unstable();
    if ids.iter().any(|id| !service_account_id(id)) || ids.windows(2).any(|pair| pair[0] == pair[1])
    {
        return Err(invalid(error));
    }
    Ok(ids)
}

fn condition_change<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Option<ProxyCondition>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

/// Update a single action using the subject, organization and revision returned by the editor.
#[utoipa::path(put, path="/api/v1/admin/permissions", operation_id="updateOrganizationPermissions",
    security(("BrowserSession"=[])), request_body=Edit,
    params(("Origin"=String, Header, description="Same origin as the application")),
    responses((status=200, description="Saved effective policy and new revision", body=OrganizationPermissions),
        (status=400, description="Invalid JSON, unknown action or invalid role selection"),
        (status=401, description="Sign in again to verify membership"),
        (status=403, description="Requires the current organization administrator and matching origin"),
        (status=404, description="No deployment organization is configured"),
        (status=409, description="The account, organization or policy revision has changed. Reload before editing."),
        (status=413, description="Request body too large"),
        (status=415, description="Expected application/json"),
        (status=422, description="Invalid request fields"),
        (status=503, description="NyxID or policy storage is unavailable")))]
pub(super) async fn update(
    State(a): State<App>,
    h: HeaderMap,
    Json(edit): Json<Edit>,
) -> Result<Json<OrganizationPermissions>> {
    let (org, actor) = administrator(&a, &h, &Method::PUT).await?;
    let subject = &actor.user.subject;
    if edit.organization_id != org {
        return Err(CONFLICT);
    }
    if subject != &edit.subject {
        return Err(ApiError(StatusCode::CONFLICT, "account_changed"));
    }
    let action = a
        .actions
        .iter()
        .find(|action| action.id == edit.action)
        .ok_or(invalid("unknown_action"))?;
    let mut policy = Policy::read(&a, org).await?;
    if edit.revision != policy.revision {
        return Err(CONFLICT);
    }
    if let Some(keys) = edit.agent_key_grant_managers {
        if a.agent_key_grant_service_id.is_none() || action.service_account_scope.is_none() {
            return Err(invalid("invalid_agent_key_grant_managers"));
        }
        let keys = normalize_ids(keys, "invalid_agent_key_grant_managers")?;
        if keys.is_empty() {
            policy.agent_key_grant_managers.remove(action.id);
        } else {
            policy
                .agent_key_grant_managers
                .insert(action.id.into(), keys);
        }
    }
    if let Some(ids) = edit.verified_service_account_subjects {
        if a.agent_key_grant_service_id.is_none() || action.service_account_scope.is_none() {
            return Err(invalid("invalid_verified_service_account_subjects"));
        }
        let ids = normalize_ids(ids, "invalid_verified_service_account_subjects")?;
        if ids.is_empty() {
            policy.verified_service_accounts.remove(action.id);
        } else {
            let issuer = auth::Actor::verified_account_registration_issuer(&a).await?;
            let mut accounts = BTreeMap::new();
            for id in ids {
                let already_verified = policy
                    .verified_accounts(action)
                    .and_then(|previous| previous.get(&id))
                    .is_some_and(|value| value == issuer);
                if !already_verified && !actor.verify_service_account_owner(&a, org, &id).await? {
                    return Err(invalid("invalid_verified_service_account_subjects"));
                }
                accounts.insert(id, issuer.to_owned());
            }
            policy
                .verified_service_accounts
                .insert(action.id.into(), accounts);
        }
    }
    if let Some(accounts) = edit.service_account_subjects {
        if action.service_account_scope.is_none() {
            return Err(invalid("invalid_service_account_subjects"));
        }
        let accounts = normalize_ids(accounts, "invalid_service_account_subjects")?;
        let previous = policy.service_accounts.get(action.id);
        for id in &accounts {
            if !previous.is_some_and(|ids| ids.contains(id))
                && !actor.verify_service_account_owner(&a, org, id).await?
            {
                return Err(invalid("invalid_service_account_subjects"));
            }
        }
        if accounts.is_empty() {
            policy.service_accounts.remove(action.id);
        } else {
            policy.service_accounts.insert(action.id.into(), accounts);
        }
    }
    match edit.proxy_condition {
        Some(Some(condition)) => {
            if !action.supports_proxy_condition || !condition.valid() {
                return Err(invalid("invalid_proxy_condition"));
            }
            policy
                .proxy_conditions
                .insert(edit.action.clone(), condition);
        }
        Some(None) => {
            policy.proxy_conditions.remove(&edit.action);
        }
        None => {}
    }
    policy.overrides.retain(|grant| grant.action != edit.action);
    if let Some(roles) = edit.roles {
        // Store each declared role at most once, in the same order as the editor.
        let normalized: Vec<String> = ROLES
            .iter()
            .filter(|role| roles.iter().any(|r| r == **role))
            .map(|role| (*role).to_owned())
            .collect();
        if normalized.len() != roles.len() {
            return Err(invalid("invalid_roles"));
        }
        policy.overrides.push(Grant {
            action: edit.action,
            roles: normalized,
        });
    }
    Ok(policy.save(&a, edit.revision).await?.view(
        subject.clone(),
        a.actions,
        a.agent_key_grant_service_id.is_some(),
    ))
}
