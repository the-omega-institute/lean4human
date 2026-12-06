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
