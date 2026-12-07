#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// The organization grant is an upper bound. A required proxy claim can only narrow it.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed =>
    ensures
        allowed ==> role_allowed,
        allowed && claim_required ==> claim_matches,
        role_allowed && (!claim_required || claim_matches) ==> allowed,
))]
pub fn permitted(role_allowed: bool, claim_required: bool, claim_matches: bool) -> bool {
    role_allowed && (!claim_required || claim_matches)
}

/// Signature, audience, connection and replay checks precede this decision.
/// Profile and membership fields come from the organization API using the same delegation.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (trusted_delegation && matching_profile && person && active
        && matching_membership && administrator && current_membership),
))]
pub fn grant_administrator(
    trusted_delegation: bool,
    matching_profile: bool,
    person: bool,
    active: bool,
    matching_membership: bool,
    administrator: bool,
    current_membership: bool,
) -> bool {
    trusted_delegation
        && matching_profile
        && person
        && active
        && matching_membership
        && administrator
        && current_membership
}

pub enum GrantUpdate {
    Conflict,
    UnverifiedAccount,
    Unchanged,
    Grant,
    Revoke,
}

/// The caller looks up candidate ownership and the current grant for one action and one subject.
#[cfg_attr(verus_keep_ghost, verus_spec(change => ensures
    (change is Conflict) == (current_revision != requested_revision),
    (change is UnverifiedAccount) == (current_revision == requested_revision && requested && !candidate),
    (change is Unchanged) == (current_revision == requested_revision
        && (!requested || candidate) && current == requested),
    (change is Grant) == (current_revision == requested_revision && requested && candidate && !current),
    (change is Revoke) == (current_revision == requested_revision && !requested && current),
))]
pub fn grant_update(
    current_revision: i64,
    requested_revision: i64,
    candidate: bool,
    current: bool,
    requested: bool,
) -> GrantUpdate {
    if current_revision != requested_revision {
        GrantUpdate::Conflict
    } else if requested && !candidate {
        GrantUpdate::UnverifiedAccount
    } else if current == requested {
        GrantUpdate::Unchanged
    } else if requested {
        GrantUpdate::Grant
    } else {
        GrantUpdate::Revoke
    }
}

/// Use the selected position in the action's account list. Preserve every other entry.
#[cfg_attr(verus_keep_ghost, verus_spec(updated =>
    requires position <= accounts@.len(), new_account.is_none() ==> position < accounts@.len(),
    ensures
        new_account matches Some(account) ==> updated@ ==
            accounts@.take(position as int).push(account).add(accounts@.skip(position as int)),
        new_account.is_none() ==> updated@ ==
            accounts@.take(position as int).add(accounts@.skip(position as int + 1)),
))]
pub fn update_grant_membership<T>(
    mut accounts: Vec<T>,
    position: usize,
    new_account: Option<T>,
) -> Vec<T> {
    match new_account {
        Some(account) => accounts.insert(position, account),
        None => {
            accounts.remove(position);
        }
    }
    accounts
}

/// The router selects a registered action and the handler selects the resource's organization.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (service_account && matching_organization && registered_action),
))]
pub fn scoped_service_account(
    service_account: bool,
    matching_organization: bool,
    registered_action: bool,
) -> bool {
    service_account && matching_organization && registered_action
}

/// Capture legacy proxy roles before changing the inherited browser source.
#[cfg_attr(verus_keep_ghost, verus_spec(capture => ensures
    capture == (used_shared_roles && !already_independent && browser_edit),
))]
pub fn snapshot_legacy_agent_roles(
    used_shared_roles: bool,
    already_independent: bool,
    browser_edit: bool,
) -> bool {
    used_shared_roles && !already_independent && browser_edit
}

/// Organization ownership comes from an authoritative binding of the current
/// credential subject. The selected list remains available for switching back.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    organization_mode ==> allowed == verified_organization_owner,
    !organization_mode ==> allowed == selected,
))]
pub fn service_account_mode_permits(
    organization_mode: bool,
    selected: bool,
    verified_organization_owner: bool,
) -> bool {
    if organization_mode {
        verified_organization_owner
    } else {
        selected
    }
}
