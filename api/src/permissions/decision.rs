#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

/// Only automated principals use the action's signed-claim condition.
#[cfg_attr(verus_keep_ghost, verus_spec(selected => ensures
    principal is OrganizationRole ==> selected.is_none(),
    (principal is AgentRole || principal is ServiceAccount) ==> selected == configured,
))]
pub fn proxy_condition<T>(principal: Principal<'_>, configured: Option<T>) -> Option<T> {
    match principal {
        Principal::OrganizationRole(_) => None,
        Principal::AgentRole(_) | Principal::ServiceAccount(_) => configured,
    }
}

/// A missing condition leaves the organization grant unchanged. A failed condition narrows it.
#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (role_allowed && condition != Some(false)),
))]
pub fn permitted(role_allowed: bool, condition: Option<bool>) -> bool {
    role_allowed && condition.unwrap_or(true)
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

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (len > 0 && len <= 256 && trimmed && !has_control),
))]
pub fn valid_claim_value(len: usize, trimmed: bool, has_control: bool) -> bool {
    len > 0 && len <= 256 && trimmed && !has_control
}

#[cfg_attr(verus_keep_ghost, verus_spec(matched => ensures
    matched == (all_strings && any_selected),
))]
pub fn signed_claim_matches(all_strings: bool, any_selected: bool) -> bool {
    all_strings && any_selected
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (count > 0 && all_valid),
))]
pub fn valid_claim_alternatives(count: usize, all_valid: bool) -> bool {
    count > 0 && all_valid
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures
    allowed == (same_organization && known_principal),
))]
pub fn principal_in_organization(same_organization: bool, known_principal: bool) -> bool {
    same_organization && known_principal
}

#[cfg_attr(verus_keep_ghost, verus_spec(enabled => ensures
    enabled == (browser && identity && organization_has_account_id),
))]
pub fn grant_management_enabled(
    browser: bool,
    identity: bool,
    organization_has_account_id: bool,
) -> bool {
    browser && identity && organization_has_account_id
}

#[cfg_attr(verus_keep_ghost, verus_spec(allowed => ensures allowed == (browser && administrator)))]
pub fn browser_administrator(browser: bool, administrator: bool) -> bool {
    browser && administrator
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures valid == (valid_ids && !duplicated)))]
pub fn valid_account_selection(valid_ids: bool, duplicated: bool) -> bool {
    valid_ids && !duplicated
}

pub enum EditorIdentity {
    Current,
    OrganizationChanged,
    AccountChanged,
}

#[cfg_attr(verus_keep_ghost, verus_spec(identity => ensures
    (identity is Current) == (same_organization && same_account),
    (identity is OrganizationChanged) == !same_organization,
    (identity is AccountChanged) == (same_organization && !same_account),
))]
pub fn editor_identity(same_organization: bool, same_account: bool) -> EditorIdentity {
    if !same_organization {
        EditorIdentity::OrganizationChanged
    } else if !same_account {
        EditorIdentity::AccountChanged
    } else {
        EditorIdentity::Current
    }
}

pub enum AgentRoles<T> {
    Explicit(T),
    Browser,
    Defaults,
}

#[cfg_attr(verus_keep_ghost, verus_spec(source => ensures
    explicit matches Some(Some(value)) ==> source == AgentRoles::Explicit(value),
    (source is Browser) == (explicit.is_none() && shared),
    (source is Defaults) == (explicit == Some(None::<T>) || (explicit.is_none() && !shared)),
))]
pub fn agent_roles<T>(explicit: Option<Option<T>>, shared: bool) -> AgentRoles<T> {
    match explicit {
        Some(Some(roles)) => AgentRoles::Explicit(roles),
        None if shared => AgentRoles::Browser,
        _ => AgentRoles::Defaults,
    }
}

pub enum Roles<T, U> {
    Stored(T),
    Default(U),
}

#[cfg_attr(verus_keep_ghost, verus_spec(res => ensures
    current matches Some(roles) ==> res == (Roles::<T,U>::Stored(roles), true),
    current.is_none() ==> res == (Roles::<T,U>::Default(defaults), false),
))]
pub fn effective_roles<T, U>(current: Option<T>, defaults: U) -> (Roles<T, U>, bool) {
    match current {
        Some(roles) => (Roles::Stored(roles), true),
        None => (Roles::Default(defaults), false),
    }
}

#[cfg(verus_keep_ghost)]
verus! {
    pub open spec fn account_character(i: int, byte: u8) -> bool {
        if i == 8 || i == 13 || i == 18 || i == 23 { byte == 45 }
        else { 48 <= byte <= 57 || 97 <= byte <= 102 }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid => ensures
    valid == (subject@.len() == 36 &&
        forall|i: int| 0 <= i < 36 ==> account_character(i, #[trigger] subject@[i])),
))]
pub fn service_account_bytes(subject: &[u8]) -> bool {
    subject.len() == 36 && valid_account_suffix(subject, 0)
}

#[cfg_attr(verus_keep_ghost, verus_spec(valid =>
    requires subject@.len() == 36, i <= 36,
    ensures valid == (forall|j: int| i <= j < 36 ==> account_character(j, #[trigger] subject@[j])),
    decreases 36 - i,
))]
fn valid_account_suffix(subject: &[u8], i: usize) -> bool {
    if i == 36 {
        return true;
    }
    let byte = subject[i];
    let valid = if matches!(i, 8 | 13 | 18 | 23) {
        byte == 45
    } else {
        matches!(byte, 48..=57 | 97..=102)
    };
    valid && valid_account_suffix(subject, i + 1)
}

pub struct Action {
    pub id: &'static str,
    pub(crate) default_roles: &'static [&'static str],
    pub(crate) independent_agent_roles: &'static [&'static str],
    pub(crate) legacy_shared_roles: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(action => ensures
    action.id == id, action.default_roles == default_roles, action.legacy_shared_roles == legacy_shared_roles,
    action.independent_agent_roles == default_agent_roles,
))]
pub(crate) const fn registered_action(
    id: &'static str,
    default_roles: &'static [&'static str],
    legacy_shared_roles: bool,
    default_agent_roles: &'static [&'static str],
) -> Action {
    Action {
        id,
        default_roles,
        independent_agent_roles: default_agent_roles,
        legacy_shared_roles,
    }
}

impl Action {
    #[cfg_attr(verus_keep_ghost, verus_spec(roles => ensures
        self.legacy_shared_roles ==> roles == self.default_roles,
        !self.legacy_shared_roles ==> roles == self.independent_agent_roles,
    ))]
    pub(crate) fn default_agent_roles(&self) -> &'static [&'static str] {
        if self.legacy_shared_roles {
            self.default_roles
        } else {
            self.independent_agent_roles
        }
    }
}

#[derive(Clone, Copy)]
pub enum Principal<'a> {
    OrganizationRole(&'a str),
    AgentRole(&'a str),
    ServiceAccount(&'a str),
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<'a> Principal<'a> {
    #[cfg_attr(verus_keep_ghost, verus_spec(pair => ensures
        self matches Principal::OrganizationRole(role) ==> pair == ("role", role),
        self matches Principal::AgentRole(role) ==> pair == ("agent_role", role),
        self matches Principal::ServiceAccount(subject) ==> pair == ("service_account", subject),
    ))]
    pub(crate) fn fields(self) -> (&'static str, &'a str) {
        match self {
            Self::OrganizationRole(role) => ("role", role),
            Self::AgentRole(role) => ("agent_role", role),
            Self::ServiceAccount(subject) => ("service_account", subject),
        }
    }
}

/// Require every signed/configured value, or accept any matching path. The returned
/// result is backed by the callback observations for those same slice elements.
#[cfg_attr(verus_keep_ghost, verus_spec(result =>
    requires forall|i: int| 0 <= i < items@.len() ==> #[trigger] predicate.requires((&items@[i],)),
    ensures
        result == every ==> (forall|i: int| 0 <= i < items@.len() ==> #[trigger] predicate.ensures((&items@[i],), every)),
        result != every ==> (exists|i: int| 0 <= i < items@.len() && predicate.ensures((&(#[trigger] items@[i]),), !every)),
))]
pub fn evaluate_claims<T, F: Fn(&T) -> bool>(items: &[T], every: bool, predicate: F) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant i <= items@.len(),
            forall|k: int| 0 <= k < items@.len() ==> #[trigger] predicate.requires((&items@[k],)),
            forall|j: int| 0 <= j < i ==> #[trigger] predicate.ensures((&items@[j],), every),
        decreases items@.len() - i,
    ))]
    while i < items.len() {
        if predicate(&items[i]) != every {
            return !every;
        }
        i += 1;
    }
    every
}

#[cfg_attr(verus_keep_ghost, verus_spec(revision => ensures
    current < i64::MAX ==> revision == Some((current + 1) as i64),
    current == i64::MAX ==> revision.is_none(),
))]
pub fn next_revision(current: i64) -> Option<i64> {
    current.checked_add(1)
}

#[cfg_attr(verus_keep_ghost, verus_spec(complete => ensures
    complete == (submitted == (if administrator { 1int } else { 0int })
        + (if member { 1int } else { 0int }) + (if viewer { 1int } else { 0int })),
))]
pub fn valid_role_selection(
    submitted: usize,
    administrator: bool,
    member: bool,
    viewer: bool,
) -> bool {
    submitted == administrator as usize + member as usize + viewer as usize
}

#[cfg_attr(verus_keep_ghost, verus_spec(selection => ensures
    values@.len() == 0 ==> selection.is_none(),
    values@.len() > 0 ==> selection == Some(values),
))]
pub fn selected_claim_values<T>(values: Vec<T>) -> Option<Vec<T>> {
    if values.is_empty() {
        None
    } else {
        Some(values)
    }
}

/// Bind the grant-management handler to a configured service, canonical subject, and registered action.
#[cfg_attr(verus_keep_ghost, verus_spec(selected => ensures
    enabled && canonical_subject ==> selected == action,
    (!enabled || !canonical_subject) ==> selected.is_none(),
))]
pub fn grant_action<T>(enabled: bool, canonical_subject: bool, action: Option<T>) -> Option<T> {
    if enabled && canonical_subject {
        action
    } else {
        None
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(accepted => ensures
    accepted == (previously_granted || verified_owner == Some(true))
))]
pub fn accept_grantee(previously_granted: bool, verified_owner: Option<bool>) -> bool {
    previously_granted || verified_owner.unwrap_or(false)
}

#[cfg_attr(verus_keep_ghost, verus_spec(same => ensures
    same == (stored == submitted),
))]
pub fn current_revision(stored: i64, submitted: i64) -> bool {
    stored == submitted
}
