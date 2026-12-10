#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// The expected-subject header either pins a signed-out browser or identifies
/// the signed-in browser by the encoded subject. Proxies cannot reuse it.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!proxy && if empty { !has_subject } else { browser && has_subject && same_subject }),
))]
pub fn expected_account(
    empty: bool,
    has_subject: bool,
    same_subject: bool,
    proxy: bool,
    browser: bool,
) -> bool {
    !proxy
        && if empty {
            !has_subject
        } else {
            browser && has_subject && same_subject
        }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (issued as int <= now as int + 5 && now < expires && issued < expires
            && expires as int <= issued as int + 60),
))]
pub fn assertion_time(issued: u64, expires: u64, now: u64) -> bool {
    issued.saturating_sub(now) <= 5 && expires > now && expires > issued && expires - issued <= 60
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (expires > at && !(previous matches Some(t) && t > at)),
))]
pub fn fresh_claim(expires: u64, at: u64, previous: Option<u64>) -> bool {
    expires > at
        && match previous {
            Some(t) => t <= at,
            None => true,
        }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (at >= clock && expires > at),
))]
pub fn replayable_event(clock: u64, at: u64, expires: u64) -> bool {
    at >= clock && expires > at
}

#[cfg_attr(verus_keep_ghost, verus_spec(safe => ensures safe == (aof && no_eviction)))]
pub fn persistent_redis(aof: bool, no_eviction: bool) -> bool {
    aof && no_eviction
}

pub enum RedisClaim {
    Accepted,
    Invalid,
    Unavailable,
}

#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    (result is Invalid) == (!first || expires <= now),
    (result is Accepted) == (first && expires > now && local == 1 && replicas >= required),
    (result is Unavailable) == (first && expires > now && (local != 1 || replicas < required)),
))]
pub fn redis_claim(
    first: bool,
    expires: u64,
    now: u64,
    local: u64,
    replicas: u64,
    required: u64,
) -> RedisClaim {
    if !first || expires <= now {
        RedisClaim::Invalid
    } else if local == 1 && replicas >= required {
        RedisClaim::Accepted
    } else {
        RedisClaim::Unavailable
    }
}

/// A durable receipt authorizes only its winning call while both clocks accept the assertion.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (own_receipt && database_millis < expires_millis && now < expires),
))]
pub fn claimed_assertion(
    own_receipt: bool,
    database_millis: i64,
    expires_millis: i64,
    now: u64,
    expires: u64,
) -> bool {
    own_receipt && database_millis < expires_millis && now < expires
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (service_account && access_token && (expires matches Some(t) && t > now)),
))]
pub fn service_token(
    service_account: bool,
    access_token: bool,
    expires: Option<u64>,
    now: u64,
) -> bool {
    service_account
        && access_token
        && match expires {
            Some(t) => t > now,
            None => false,
        }
}

/// Each of the three signed fields contributes an optional match. No selected
/// fields cannot constitute an automation rule.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == ((roles.is_some() || groups.is_some() || permissions.is_some())
        && roles != Some(false) && groups != Some(false) && permissions != Some(false)),
))]
pub fn claim_path(roles: Option<bool>, groups: Option<bool>, permissions: Option<bool>) -> bool {
    let selected = roles.is_some() || groups.is_some() || permissions.is_some();
    selected && roles.unwrap_or(true) && groups.unwrap_or(true) && permissions.unwrap_or(true)
}

#[derive(Clone, Copy)]
pub enum ThreadRole {
    None,
    Observer,
    Member,
    Admin,
}

pub enum ThreadVisibility {
    Public,
    Private,
    Internal,
    Unknown,
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == ((visibility is Public) || (personal && visibility is Private)
        || (organization && visibility is Internal)),
))]
pub fn valid_thread_visibility(
    personal: bool,
    organization: bool,
    visibility: ThreadVisibility,
) -> bool {
    match visibility {
        ThreadVisibility::Public => true,
        ThreadVisibility::Private => personal,
        ThreadVisibility::Internal => organization,
        ThreadVisibility::Unknown => false,
    }
}

#[derive(Clone, Copy)]
pub struct ThreadRights {
    pub visible: bool,
    pub manage: bool,
    pub edit: bool,
    pub comment: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(p => ensures
    p.visible == (public || own || !(role is None)),
    p.manage == (own || role is Admin),
    p.edit == (p.manage || ((role is Member) && author)),
    p.comment == (signed_in && (own || public || (role is Member) || (role is Admin))),
    p.edit ==> p.visible,
    p.comment ==> p.visible,
))]
pub fn thread_rights(
    public: bool,
    own: bool,
    role: ThreadRole,
    signed_in: bool,
    author: bool,
) -> ThreadRights {
    let manage = own || matches!(role, ThreadRole::Admin);
    let contribute = matches!(role, ThreadRole::Member | ThreadRole::Admin);
    ThreadRights {
        visible: public || own || !matches!(role, ThreadRole::None),
        manage,
        edit: manage || (contribute && author),
        comment: signed_in && (public || own || contribute),
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(p => ensures
    p.0 == (can_comment && author),
    p.1 == (browser && (moderate || (can_comment && author))),
))]
pub fn reply_rights(
    can_comment: bool,
    author: bool,
    browser: bool,
    moderate: bool,
) -> (bool, bool) {
    let edit = can_comment && author;
    (edit, browser && (edit || moderate))
}

#[cfg_attr(verus_keep_ghost, verus_spec(manager => ensures
    (manager == Some(true)) == (role is Admin),
    (manager == Some(false)) == (role is Member && !public),
    manager.is_none() == ((role is None) || (role is Observer) || ((role is Member) && public)),
))]
pub fn create_org_thread(role: ThreadRole, public: bool) -> Option<bool> {
    match role {
        ThreadRole::Admin => Some(true),
        ThreadRole::Member if !public => Some(false),
        _ => None,
    }
}

/// An action grant permits internal creation. Public creation and visibility
/// management still require the deployment organization's administrator role.
#[cfg_attr(verus_keep_ghost, verus_spec(manager => ensures
    (manager == Some(true)) == (granted && role is Admin),
    (manager == Some(false)) == (granted && !(role is Admin) && !public),
    manager.is_none() == (!granted || (public && !(role is Admin))),
))]
pub fn create_deployment_thread(granted: bool, role: ThreadRole, public: bool) -> Option<bool> {
    let administrator = matches!(role, ThreadRole::Admin);
    if granted && (administrator || !public) {
        Some(administrator)
    } else {
        None
    }
}

/// A JWT verifier supplies signature, issuer and audience membership. For
/// multiple audiences OpenID Connect also requires this client's azp.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (nonce_matches && (issued matches Some(t) && t as int <= now as int + 5)
        && if multiple_audiences { authorized_party == Some(true) } else { authorized_party != Some(false) }),
))]
pub fn login_claims(
    nonce_matches: bool,
    issued: Option<u64>,
    now: u64,
    authorized_party: Option<bool>,
    multiple_audiences: bool,
) -> bool {
    nonce_matches
        && match issued {
            Some(t) => t.saturating_sub(now) <= 5,
            None => false,
        }
        && match authorized_party {
            Some(matches) => matches,
            None => !multiple_audiences,
        }
}

#[cfg_attr(verus_keep_ghost, verus_spec(end => ensures
    end <= provider_expiry,
    end as int <= now as int + 3600,
    end == provider_expiry || end as int == now as int + 3600,
))]
pub fn session_end(provider_expiry: u64, now: u64) -> u64 {
    provider_expiry.min(now.saturating_add(3600))
}

#[derive(Clone, Copy)]
pub enum Connect {
    Hosted,
    Existing,
    Manage,
}

#[cfg_attr(verus_keep_ghost, verus_spec(route => ensures
    (route is Hosted) == (count == 0),
    (route is Existing) == (count == 1 && first_active),
    (route is Manage) == (count > 1 || (count == 1 && !first_active)),
))]
pub fn connection(count: usize, first_active: bool) -> Connect {
    match count {
        0 => Connect::Hosted,
        1 if first_active => Connect::Existing,
        _ => Connect::Manage,
    }
}

/// MongoDB discussion IDs use the canonical 24-character lower-case hexadecimal spelling.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (bytes.len() == 24 && forall|i:int| 0 <= i < bytes.len() ==>
        (48 <= #[trigger] bytes@[i] <= 57 || 97 <= bytes@[i] <= 102)),
))]
pub fn canonical_discussion_id(bytes: &[u8]) -> bool {
    if bytes.len() != 24 {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant i <= 24, bytes.len() == 24, forall|j:int| 0 <= j < i ==>
            (48 <= #[trigger] bytes@[j] <= 57 || 97 <= bytes@[j] <= 102),
        decreases 24 - i,
    ))]
    while i < 24 {
        let byte = bytes[i];
        if !((48..=57).contains(&byte) || (97..=102).contains(&byte)) {
            return false;
        }
        i += 1;
    }
    true
}

/// The caller supplies Unicode character counts. In UTF-8, ASCII controls
/// can be checked bytewise without confusing any part of a multibyte scalar.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (nonblank && length <= limit && forall|i:int| 0 <= i < utf8.len() ==>
        (#[trigger] utf8@[i] == 9 || utf8@[i] == 10 || utf8@[i] == 13
            || (utf8@[i] >= 32 && utf8@[i] != 127))),
))]
pub fn discussion_text(utf8: &[u8], length: usize, nonblank: bool, limit: usize) -> bool {
    if !nonblank || length > limit {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant i <= utf8.len(), forall|j:int| 0 <= j < i ==>
            (#[trigger] utf8@[j] == 9 || utf8@[j] == 10 || utf8@[j] == 13
                || (utf8@[j] >= 32 && utf8@[j] != 127)),
        decreases utf8.len() - i,
    ))]
    while i < utf8.len() {
        let byte = utf8[i];
        if (byte < 32 || byte == 127) && !matches!(byte, 9 | 10 | 13) {
            return false;
        }
        i += 1;
    }
    true
}

pub enum QuerySpace {
    Public,
    Personal,
    Organization,
    Login,
    Unknown,
}

#[cfg_attr(verus_keep_ghost, verus_spec(space => ensures
    (space is Public) == public,
    (space is Login) == (!public && !authenticated),
    (space is Personal) == (!public && authenticated && personal),
    (space is Organization) == (!public && authenticated && !personal && organization),
    (space is Unknown) == (!public && authenticated && !personal && !organization),
))]
pub fn query_space(
    public: bool,
    personal: bool,
    organization: bool,
    authenticated: bool,
) -> QuerySpace {
    if public {
        QuerySpace::Public
    } else if !authenticated {
        QuerySpace::Login
    } else if personal {
        QuerySpace::Personal
    } else if organization {
        QuerySpace::Organization
    } else {
        QuerySpace::Unknown
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(org => ensures
    (org == Some(false)) == (personal && !has_org_id),
    (org == Some(true)) == (!(personal && !has_org_id) && organization),
    org.is_none() == (!(personal && !has_org_id) && !organization),
))]
pub fn organization_owner(personal: bool, organization: bool, has_org_id: bool) -> Option<bool> {
    if personal && !has_org_id {
        Some(false)
    } else if organization {
        Some(true)
    } else {
        None
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(visibility => ensures
    organization ==> visibility == "internal",
    !organization ==> visibility == "private",
))]
pub fn default_thread_visibility(organization: bool) -> &'static str {
    if organization {
        "internal"
    } else {
        "private"
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (organization && internal)))]
pub fn service_thread_scope(organization: bool, internal: bool) -> bool {
    organization && internal
}

pub enum ThreadCreator {
    Personal,
    ServiceAccount,
    Organization { manager: bool, role: ThreadRole },
}

/// The creation response gives a personal owner both rights and a service
/// account neither. An organization member may edit their own new thread.
#[cfg_attr(verus_keep_ghost, verus_spec(rights => ensures
    match creator {
        ThreadCreator::Personal => rights.0 && rights.1,
        ThreadCreator::ServiceAccount => !rights.0 && !rights.1,
        ThreadCreator::Organization { manager, role } =>
            rights.0 == manager && rights.1 == (manager || role is Member),
    },
))]
pub fn creator_rights(creator: ThreadCreator) -> (bool, bool) {
    match creator {
        ThreadCreator::Personal => (true, true),
        ThreadCreator::ServiceAccount => (false, false),
        ThreadCreator::Organization { manager, role } => {
            (manager, manager || matches!(role, ThreadRole::Member))
        }
    }
}

pub enum ReplyAuthorization {
    Participant {
        edit: bool,
        delete: bool,
        moderate: bool,
    },
    GrantedModerator,
}

#[cfg_attr(verus_keep_ghost, verus_spec(rights => ensures
    match authorization {
        ReplyAuthorization::Participant { edit, delete, moderate } =>
            rights.0 == edit && rights.1 == delete && rights.2 == moderate,
        ReplyAuthorization::GrantedModerator => !rights.0 && rights.1 && rights.2,
    },
))]
pub fn comment_mutation_rights(authorization: ReplyAuthorization) -> (bool, bool, bool) {
    match authorization {
        ReplyAuthorization::Participant {
            edit,
            delete,
            moderate,
        } => (edit, delete, moderate),
        ReplyAuthorization::GrantedModerator => (false, true, true),
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (browser && edit)))]
pub fn can_delete_thread(browser: bool, edit: bool) -> bool {
    browser && edit
}

pub enum Moderation {
    Deny,
    Allow,
    CheckGrant,
}

#[cfg_attr(verus_keep_ghost, verus_spec(route => ensures
    (route is Allow) == (browser && !deployment_org && manage),
    (route is CheckGrant) == (browser && deployment_org && has_role),
    (route is Deny) == (!browser || (deployment_org && !has_role) || (!deployment_org && !manage)),
))]
pub fn moderation(browser: bool, deployment_org: bool, has_role: bool, manage: bool) -> Moderation {
    if !browser {
        Moderation::Deny
    } else if deployment_org {
        if has_role {
            Moderation::CheckGrant
        } else {
            Moderation::Deny
        }
    } else if manage {
        Moderation::Allow
    } else {
        Moderation::Deny
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (match expected { Some(v) => v.len() == current.len() && forall|j:int| 0 <= j < v.len() ==> #[trigger] v@[j] == current@[j], None => false }),
))]
pub fn current_visibility(expected: Option<&[u8]>, current: &[u8]) -> bool {
    let Some(value) = expected else {
        return false;
    };
    if value.len() != current.len() {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant expected == Some(value), i <= current.len(), value.len() == current.len(),
            forall|j:int| 0 <= j < i ==> #[trigger] value@[j] == current@[j],
        decreases current.len() - i,
    ))]
    while i < current.len() {
        if value[i] != current[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub enum VisibilityChange {
    Keep,
    Deny,
    Publish,
    Restrict,
}

#[cfg_attr(verus_keep_ghost, verus_spec(change => ensures
    (change is Keep) == same,
    (change is Deny) == (!same && !manage),
    (change is Publish) == (!same && manage && public),
    (change is Restrict) == (!same && manage && !public),
))]
pub fn visibility_change(same: bool, manage: bool, public: bool) -> VisibilityChange {
    if same {
        VisibilityChange::Keep
    } else if !manage {
        VisibilityChange::Deny
    } else if public {
        VisibilityChange::Publish
    } else {
        VisibilityChange::Restrict
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(limit => ensures limit == 1000))]
pub fn comment_limit() -> i32 {
    1000
}

pub enum AppendComment {
    Written,
    Full,
    Changed,
}

#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    (result is Written) == (matched > 0),
    (result is Full) == (matched == 0 && count >= 1000),
    (result is Changed) == (matched == 0 && count < 1000),
))]
pub fn append_comment(matched: u64, count: i32) -> AppendComment {
    if matched != 0 {
        AppendComment::Written
    } else if count >= comment_limit() {
        AppendComment::Full
    } else {
        AppendComment::Changed
    }
}

pub enum CommentActor {
    ThreadParticipant,
    ServiceModerator,
    OrganizationModerator,
}

#[cfg_attr(verus_keep_ghost, verus_spec(path => ensures
    (path is ThreadParticipant) == (!deleting || !signed_in || browser),
    (path is ServiceModerator) == (deleting && signed_in && !browser && service_account),
    (path is OrganizationModerator) == (deleting && signed_in && !browser && !service_account),
))]
pub fn comment_actor(
    deleting: bool,
    signed_in: bool,
    browser: bool,
    service_account: bool,
) -> CommentActor {
    if !deleting || !signed_in || browser {
        CommentActor::ThreadParticipant
    } else if service_account {
        CommentActor::ServiceModerator
    } else {
        CommentActor::OrganizationModerator
    }
}

pub enum RoleLookup {
    Personal,
    PublicOrganization,
    RestrictedOrganization,
}

#[cfg_attr(verus_keep_ghost, verus_spec(lookup => ensures
    (lookup is Personal) == personal,
    (lookup is PublicOrganization) == (!personal && public),
    (lookup is RestrictedOrganization) == (!personal && !public),
))]
pub fn thread_role_lookup(personal: bool, public: bool) -> RoleLookup {
    if personal {
        RoleLookup::Personal
    } else if public {
        RoleLookup::PublicOrganization
    } else {
        RoleLookup::RestrictedOrganization
    }
}

/// A thread patch needs the expected visibility for its CAS and at least one edit.
#[cfg_attr(verus_keep_ghost, verus_spec(accepted => ensures
    accepted == (expected_visibility && fields >= 2),
))]
pub fn has_thread_edit(expected_visibility: bool, fields: usize) -> bool {
    expected_visibility && fields >= 2
}
