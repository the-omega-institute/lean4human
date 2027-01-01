#![cfg_attr(verus_keep_ghost, feature(proc_macro_hygiene))]
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;
#[cfg(verus_keep_ghost)]
use vstd::string::StringSliceAdditionalSpecFns;

#[derive(Clone, Copy)]
pub enum Text {
    State,
    Bearer,
    Organization,
    ConnectSecret,
}

#[cfg(verus_keep_ghost)]
verus! {
    pub open spec fn alpha_digit(c: u8) -> bool {
        48 <= c <= 57 || 65 <= c <= 90 || 97 <= c <= 122
    }
    pub open spec fn valid_byte(form: Text, i: int, c: u8) -> bool {
        match form {
            Text::Bearer => 33 <= c <= 126 && c != 44,
            Text::Organization if i == 0 => alpha_digit(c),
            _ => alpha_digit(c) || c == 45 || c == 95,
        }
    }
    pub open spec fn valid_length(form: Text, n: nat) -> bool {
        match form {
            Text::State => n == 43,
            Text::Bearer => 1 <= n <= 16384,
            Text::Organization => 1 <= n <= 128,
            Text::ConnectSecret => 0 < n,
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == valid_byte(form, i as int, c)))]
fn byte_allowed(form: Text, i: usize, c: u8) -> bool {
    let alnum = (48..=57).contains(&c) || (65..=90).contains(&c) || (97..=122).contains(&c);
    match form {
        Text::Bearer => (33..=126).contains(&c) && c != 44,
        Text::Organization if i == 0 => alnum,
        _ => alnum || c == 45 || c == 95,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (valid_length(form, bytes@.len()) && forall|k:int| 0 <= k < bytes@.len()
           ==> valid_byte(form, k, #[trigger] bytes@[k])),
))]
pub fn valid_text(form: Text, bytes: &[u8]) -> bool {
    let n = bytes.len();
    let length = match form {
        Text::State => n == 43,
        Text::Bearer => (1..=16384).contains(&n),
        Text::Organization => (1..=128).contains(&n),
        Text::ConnectSecret => n > 0,
    };
    if !length {
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(invariant
        valid_length(form, bytes@.len()), i <= bytes@.len(), n == bytes@.len(),
        forall|k:int| 0 <= k < i ==> valid_byte(form, k, #[trigger] bytes@[k]),
        decreases bytes@.len()-i,
    ))]
    while i < n {
        if !byte_allowed(form, i, bytes[i]) {
            return false;
        }
        i += 1;
    }
    true
}

pub enum Channel {
    Browser,
    Service,
    Proxy,
    Invalid,
}
#[cfg_attr(verus_keep_ghost, verus_spec(route => ensures
    (route is Browser) == (!authorization && !identity && !delegation),
    (route is Service) == (registered && authorization && !identity && !delegation),
    (route is Proxy) == identity,
    (route is Invalid) == (!identity && (authorization || delegation)
        && !(registered && authorization && !delegation)),
))]
pub fn channel(registered: bool, authorization: bool, identity: bool, delegation: bool) -> Channel {
    if identity {
        Channel::Proxy
    } else if registered && authorization && !delegation {
        Channel::Service
    } else if authorization || delegation {
        Channel::Invalid
    } else {
        Channel::Browser
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == ((https || (local && loopback && http)) && !user_info && !suffix.0 && !suffix.1 && trimmed),
))]
pub fn trusted_endpoint(
    https: bool,
    http: bool,
    local: bool,
    loopback: bool,
    user_info: bool,
    suffix: (bool, bool),
    trimmed: bool,
) -> bool {
    (https || (local && loopback && http)) && !user_info && !suffix.0 && !suffix.1 && trimmed
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (1 <= length <= 256 && !forbidden_character),
))]
pub fn identifier(length: usize, forbidden_character: bool) -> bool {
    (1..=256).contains(&length) && !forbidden_character
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (rs256 && (!proxy || jwt_type) && kid != Some(false) && (!proxy || kid.is_some())),
))]
pub fn jwt_header(rs256: bool, proxy: bool, jwt_type: bool, kid: Option<bool>) -> bool {
    rs256 && (!proxy || jwt_type) && kid.unwrap_or(!proxy)
}

#[cfg_attr(verus_keep_ghost, verus_spec(refresh => ensures
    refresh == (age_secs >= 300 || (missing_key && age_secs >= 5)),
))]
pub fn refresh_jwks(age_secs: u64, missing_key: bool) -> bool {
    age_secs >= 300 || (missing_key && age_secs >= 5)
}

/// Only a stalled first identity GET may consume the remaining time.
#[cfg_attr(verus_keep_ghost, verus_spec(retry => ensures
    retry == (attempt == 1 && header_timeout && time_left),
))]
pub fn retry_identity_get(attempt: u8, header_timeout: bool, time_left: bool) -> bool {
    attempt == 1 && header_timeout && time_left
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (elapsed.is_none() || (elapsed matches Some(age) && age >= 5)),
))]
pub fn jwks_retry_ready(elapsed: Option<u64>) -> bool {
    match elapsed {
        Some(age) => age >= 5,
        None => true,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (kid != Some(false) && signature != Some(false) && rs256 != Some(false)),
))]
pub fn matching_key(kid: Option<bool>, signature: Option<bool>, rs256: Option<bool>) -> bool {
    kid.unwrap_or(true) && signature.unwrap_or(true) && rs256.unwrap_or(true)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (audience && !typed && subject && assertion_time
        && (not_before.is_none() || (not_before matches Some(Some(t)) && t < expiry))),
))]
pub fn assertion(
    audience: bool,
    typed: bool,
    subject: bool,
    assertion_time: bool,
    not_before: Option<Option<u64>>,
    expiry: u64,
) -> bool {
    audience
        && !typed
        && subject
        && assertion_time
        && match not_before {
            None => true,
            Some(Some(t)) => t < expiry,
            Some(None) => false,
        }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (subject && access && delegated && account_read && service_origin
        && (expiry matches Some(t) && t > now)),
))]
pub fn delegation(
    subject: bool,
    access: bool,
    delegated: bool,
    account_read: bool,
    service_origin: bool,
    expiry: Option<u64>,
    now: u64,
) -> bool {
    subject
        && access
        && delegated
        && account_read
        && service_origin
        && match expiry {
            Some(t) => t > now,
            None => false,
        }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (active && subject && issuer && access && (expiry matches Some(t) && t > now)),
))]
pub fn introspected(
    active: bool,
    subject: bool,
    issuer: bool,
    access: bool,
    expiry: Option<u64>,
    now: u64,
) -> bool {
    active
        && subject
        && issuer
        && access
        && match expiry {
            Some(t) => t > now,
            None => false,
        }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (id && org && general && active)))]
pub fn service_owner(id: bool, org: bool, general: bool, active: bool) -> bool {
    id && org && general && active
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (proxy && !has_token && same_subject),
))]
pub fn signed_viewer(proxy: bool, has_token: bool, same_subject: bool) -> bool {
    proxy && !has_token && same_subject
}

pub enum InventoryAnswer<T> {
    Full(T),
    MetadataOnly,
}
#[cfg_attr(verus_keep_ghost, verus_spec(rows => ensures
    rows.is_some() == (answer is Full),
    answer matches InventoryAnswer::Full(value) ==> rows == Some(value),
))]
pub fn full_inventory<T>(answer: InventoryAnswer<T>) -> Option<T> {
    match answer {
        InventoryAnswer::Full(rows) => Some(rows),
        InventoryAnswer::MetadataOnly => None,
    }
}

/// An unrecognized source cannot establish whether the caller already owns a connection.
pub enum KeyOwner {
    Personal,
    Org,
    Unknown,
}
#[cfg_attr(verus_keep_ghost, verus_spec(personal => ensures
    personal.is_none() == (owner is Unknown),
    (personal == Some(true)) == (owner is Personal),
    (personal == Some(false)) == (owner is Org),
))]
pub fn personal_key(owner: KeyOwner) -> Option<bool> {
    match owner {
        KeyOwner::Personal => Some(true),
        KeyOwner::Org => Some(false),
        KeyOwner::Unknown => None,
    }
}

/// Bound each successful management response, including bodies without a Content-Length.
#[cfg_attr(verus_keep_ghost, verus_spec)]
pub const SETUP_RESPONSE_LIMIT: usize = 20 * 1024 * 1024;

#[cfg_attr(verus_keep_ghost, verus_spec(accept => ensures
    accept == (received + chunk <= limit),
))]
pub fn setup_chunk(received: usize, chunk: usize, limit: usize) -> bool {
    received <= limit && chunk <= limit - received
}

pub enum Inventory {
    Ignore,
    Personal,
    Conflict,
}
#[cfg_attr(verus_keep_ghost, verus_spec(route => ensures
    (route is Conflict) == ((!id && slug == Some(true)) || (id && personal && slug == Some(false))),
    (route is Personal) == (id && personal && slug != Some(false)),
    (route is Ignore) == ((!id && slug != Some(true)) || (id && !personal)),
))]
pub fn inventory_key(id: bool, slug: Option<bool>, personal: bool) -> Inventory {
    if !id && matches!(slug, Some(true)) || id && personal && matches!(slug, Some(false)) {
        Inventory::Conflict
    } else if id && personal {
        Inventory::Personal
    } else {
        Inventory::Ignore
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!duplicate && length <= 4096),
))]
pub fn readable_cookie(duplicate: bool, length: usize) -> bool {
    !duplicate && length <= 4096
}

#[cfg_attr(verus_keep_ghost, verus_spec(count => ensures
    count <= existing, existing - count <= 3, existing >= 3 ==> existing - count == 3,
    existing <= 3 ==> count == 0,
))]
pub fn flows_to_clear(existing: usize) -> usize {
    existing.saturating_sub(3)
}

#[cfg_attr(verus_keep_ghost, verus_spec(expiry => ensures
    expiry <= session, expiry as int <= now as int + lifetime.unwrap_or(3600),
    expiry == session || expiry as int == now as int + lifetime.unwrap_or(3600),
))]
pub fn grant_expiry(session: u64, now: u64, lifetime: Option<u64>) -> u64 {
    session.min(now.saturating_add(lifetime.unwrap_or(3600)))
}

#[cfg_attr(verus_keep_ghost, verus_spec(expiry => ensures
    expiry >= login, expiry as int <= login as int + 2592000,
    expiry == u64::MAX || expiry as int == login as int + 2592000,
))]
pub fn login_deadline(login: u64) -> u64 {
    login.saturating_add(30 * 24 * 60 * 60)
}

/// Allow the two provider calls (8 seconds each) and the database commit.
/// An abandoned claim never permits a second exchange.
#[cfg_attr(verus_keep_ghost, verus_spec(active => ensures
    active == ((now as int - claimed as int) < 30000),
))]
pub fn claim_in_flight(claimed: i64, now: i64) -> bool {
    (now as i128 - claimed as i128) < 30_000
}

#[cfg_attr(verus_keep_ghost, verus_spec(expiry => ensures
    expiry <= deadline, expiry as int <= now as int + 3600,
    expiry as int <= now as int + lifetime,
    expiry == deadline || expiry as int == now as int + 3600 || expiry as int == now as int + lifetime,
))]
pub fn renewal_end(deadline: u64, now: u64, lifetime: u64) -> u64 {
    deadline.min(now.saturating_add(lifetime.min(3600)))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (bearer && access_len > 0 && refresh_len > 0 && rotated && lifetime > 0),
))]
pub fn rotated_tokens(
    bearer: bool,
    access_len: usize,
    refresh_len: usize,
    rotated: bool,
    lifetime: u64,
) -> bool {
    exchange_token(bearer, access_len) && refresh_len > 0 && rotated && lifetime > 0
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (bearer && token_length > 0),
))]
pub fn exchange_token(bearer: bool, token_length: usize) -> bool {
    bearer && token_length > 0
}

pub enum OrgReply {
    Read,
    SignIn,
    NoMembership,
    Unavailable,
}
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    (r is Read) == (status == 200), (r is SignIn) == (status == 401),
    (r is NoMembership) == ((status == 403 || status == 404) && membership),
    (r is Unavailable) == (status != 200 && status != 401 && !(membership && (status == 403 || status == 404))),
))]
pub fn org_reply(status: u16, membership: bool) -> OrgReply {
    match status {
        200 => OrgReply::Read,
        401 => OrgReply::SignIn,
        s if (s == 403 || s == 404) && membership => OrgReply::NoMembership,
        _ => OrgReply::Unavailable,
    }
}

pub enum LoginReply<T> {
    Exchange(T),
    Cancelled,
    Failed,
}
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    (r is Exchange) == (error.is_none() && code.is_some()),
    r matches LoginReply::Exchange(value) ==> code == Some(value),
    (r is Cancelled) == (error == Some(true)),
    (r is Failed) == (error == Some(false) || (error.is_none() && code.is_none())),
))]
pub fn login_reply<T>(error: Option<bool>, code: Option<T>) -> LoginReply<T> {
    match (error, code) {
        (Some(true), _) => LoginReply::Cancelled,
        (None, Some(code)) => LoginReply::Exchange(code),
        _ => LoginReply::Failed,
    }
}

/// Only a successful atomic claim for this account and login can permit an exchange.
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    (r is Exchange) == (claimed && denial.is_none() && (code matches Some(c) && 0 < c.len() <= 2048)),
    r matches LoginReply::Exchange(sent) ==> code == Some(sent),
    (r is Cancelled) == (claimed && denial == Some(true) && code.is_none()),
))]
pub fn claimed_reply(claimed: bool, denial: Option<bool>, code: Option<&str>) -> LoginReply<&str> {
    match (claimed, denial, code) {
        (true, None, Some(c)) if matches!(c.len(), 1..=2048) => LoginReply::Exchange(c),
        (true, Some(true), None) => LoginReply::Cancelled,
        _ => LoginReply::Failed,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!error && bearer && access && lifetime > 0 && exact_scopes && expected_identity),
))]
pub fn valid_oauth_grant(
    error: bool,
    bearer: bool,
    access: bool,
    lifetime: u64,
    exact_scopes: bool,
    expected_identity: bool,
) -> bool {
    !error && bearer && access && lifetime > 0 && exact_scopes && expected_identity
}

/// Only the frozen edition set for this approved uploader can receive a grant.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (count > 0 && distinct_digests && uploader && unchanged),
))]
pub fn zenodo_submission(
    count: usize,
    distinct_digests: bool,
    uploader: bool,
    unchanged: bool,
) -> bool {
    count != 0 && distinct_digests && uploader && unchanged
}

#[cfg_attr(verus_keep_ghost, verus_spec(status => ensures
    (status@ == "linked"@) == (bound == Some(true)),
    (status@ == "conflict"@) == (bound == Some(false)),
    (status@ == "unavailable"@) == bound.is_none(),
))]
pub fn orcid_result(bound: Option<bool>) -> &'static str {
    #[cfg(verus_keep_ghost)]
    proof! {
        reveal_strlit("linked");
        reveal_strlit("conflict");
        reveal_strlit("unavailable");
        assert("linked"@.len() == 6);
        assert("conflict"@.len() == 8);
        assert("unavailable"@.len() == 11);
    }
    match bound {
        Some(true) => "linked",
        Some(false) => "conflict",
        None => "unavailable",
    }
}

pub enum Principal {
    Organization,
    Agent,
    Service,
}
#[cfg_attr(verus_keep_ghost, verus_spec(p => ensures
    (p is Organization) == browser, (p is Agent) == (!browser && proxy),
    (p is Service) == (!browser && !proxy),
))]
pub fn principal(browser: bool, proxy: bool) -> Principal {
    if browser {
        Principal::Organization
    } else if proxy {
        Principal::Agent
    } else {
        Principal::Service
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (admin || member || viewer)))]
pub fn known_role(admin: bool, member: bool, viewer: bool) -> bool {
    admin || member || viewer
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (id && active)))]
pub fn delegated_profile(id: bool, active: bool) -> bool {
    id && active
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (same_origin && same_issuer)))]
pub fn grant_provider(same_origin: bool, same_issuer: bool) -> bool {
    same_origin && same_issuer
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (same_slug && same_origin)))]
pub fn catalog_destination(same_slug: bool, same_origin: bool) -> bool {
    same_slug && same_origin
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (same_origin && valid_secret)))]
pub fn hosted_link(same_origin: bool, valid_secret: bool) -> bool {
    same_origin && valid_secret
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (1 <= length <= 255)))]
pub fn login_subject(length: usize) -> bool {
    (1..=255).contains(&length)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (length <= 16384)))]
pub fn identity_token(length: usize) -> bool {
    length <= 16384
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (bound && distinct && valid),
))]
pub fn catalog_override(bound: bool, distinct: bool, valid: bool) -> bool {
    bound && distinct && valid
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (if catalog { catalog_audience } else { primary_audience }),
))]
pub fn service_audience(catalog: bool, catalog_audience: bool, primary_audience: bool) -> bool {
    if catalog {
        catalog_audience
    } else {
        primary_audience
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(needs => ensures needs == (write && !actor)))]
pub fn needs_login(write: bool, actor: bool) -> bool {
    write && !actor
}

pub enum DeleteScope {
    Registered,
    BrowserOnly,
    MissingCredential,
}
#[cfg_attr(verus_keep_ghost, verus_spec(r => ensures
    (r is BrowserOnly) == (delete && !registered),
    (r is MissingCredential) == (delete && registered && !credential),
    (r is Registered) == (!delete || (registered && credential)),
))]
pub fn proxy_delete(delete: bool, registered: bool, credential: bool) -> DeleteScope {
    if delete && !registered {
        DeleteScope::BrowserOnly
    } else if delete && !credential {
        DeleteScope::MissingCredential
    } else {
        DeleteScope::Registered
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (valid_length(Text::Organization, value.spec_bytes().len()) &&
           forall|k:int| 0 <= k < value.spec_bytes().len() ==> valid_byte(Text::Organization, k, #[trigger] value.spec_bytes()[k])),
))]
pub(crate) fn org_id(value: &str) -> bool {
    valid_text(Text::Organization, value.as_bytes())
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (valid_length(Text::State, value.spec_bytes().len()) &&
           forall|k:int| 0 <= k < value.spec_bytes().len() ==> valid_byte(Text::State, k, #[trigger] value.spec_bytes()[k])),
))]
pub(crate) fn valid_state(value: &str) -> bool {
    valid_text(Text::State, value.as_bytes())
}

pub struct CookieFlags {
    pub prefix: &'static str,
    pub secure: &'static str,
}
#[cfg_attr(verus_keep_ghost, verus_spec(flags => ensures
    flags.prefix@ == if tls {"__Host-chrono-"@} else {"chrono-"@},
    flags.secure@ == if tls {"; Secure"@} else {""@},
))]
pub fn cookie_flags(tls: bool) -> CookieFlags {
    if tls {
        CookieFlags {
            prefix: "__Host-chrono-",
            secure: "; Secure",
        }
    } else {
        CookieFlags {
            prefix: "chrono-",
            secure: "",
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(locale => ensures
    registered ==> (requested matches Some(code) ==> locale == code),
    !registered || requested.is_none() ==> locale == default,
))]
pub fn account_language<T>(requested: Option<T>, registered: bool, default: T) -> T {
    match requested {
        Some(code) if registered => code,
        _ => default,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (length >= 12 + 16)))]
pub fn sealed_cookie(length: usize) -> bool {
    length >= 28
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (expiry > now)))]
pub fn unexpired(expiry: u64, now: u64) -> bool {
    expiry > now
}

/// Distinguish an absent optional header from multiple conflicting credentials.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result.is_none() == duplicate, !duplicate ==> result == Some(first),
))]
pub fn optional_header<T>(first: Option<T>, duplicate: bool) -> Option<Option<T>> {
    if duplicate {
        None
    } else {
        Some(first)
    }
}

/// Both halves must be configured before an Origin or a session is consumed.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result.is_some() == (service.is_some() && browser.is_some() && hosted),
    result matches Some((s, b)) ==> service == Some(s) && browser == Some(b),
))]
pub fn setup_binding<S, B>(service: Option<S>, browser: Option<B>, hosted: bool) -> Option<(S, B)> {
    match (service, browser) {
        (Some(service), Some(browser)) if hosted => Some((service, browser)),
        _ => None,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (subject@ == requested@),
))]
pub fn setup_subject(subject: &String, requested: &String) -> bool {
    String::eq(subject, requested)
}

#[cfg_attr(verus_keep_ghost, verus_spec(selected => ensures
    selected.is_some() == same_origin, same_origin ==> selected == Some(issuer),
))]
pub fn registration_issuer(issuer: &str, same_origin: bool) -> Option<&str> {
    if same_origin {
        Some(issuer)
    } else {
        None
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result.is_some() == (candidate matches Some(lang) && lang.len() < 24),
    result.is_some() ==> result == candidate,
))]
pub fn flow_language(candidate: Option<&str>) -> Option<&str> {
    match candidate {
        Some(lang) if lang.len() < 24 => Some(lang),
        _ => None,
    }
}

/// Inputs are trimmed names from the current verified profile and signed identity.
#[cfg_attr(verus_keep_ghost, verus_spec(name => ensures
    profile@.len() > 0 ==> name@ == profile@,
    profile@.len() == 0 ==> name@ == signed@,
))]
pub fn research_name<'a>(profile: &'a str, signed: &'a str) -> &'a str {
    if profile.is_empty() {
        signed
    } else {
        profile
    }
}

/// Classify only the available evidence. Missing names say nothing about consent.
#[cfg_attr(verus_keep_ghost, verus_spec(source => ensures
    profile@.len() > 0 ==> source@ == "profile"@,
    profile@.len() == 0 && signed@.len() > 0 ==> source@ == "signed"@,
    profile_checked && profile@.len() == 0 && signed@.len() == 0 ==> source@ == "absent"@,
    !profile_checked && profile@.len() == 0 && signed@.len() == 0 ==> source@ == "unchecked"@,
))]
pub fn research_name_source(profile_checked: bool, profile: &str, signed: &str) -> &'static str {
    if !profile.is_empty() {
        "profile"
    } else if !signed.is_empty() {
        "signed"
    } else if profile_checked {
        "absent"
    } else {
        "unchecked"
    }
}

/// Missing claims carry no update. An authenticated empty profile withdraws the fallback.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result.is_some() == (profile_checked || name@.len() > 0),
    result.is_some() ==> result == Some(name),
))]
pub fn research_name_update(profile_checked: bool, name: &str) -> Option<&str> {
    if profile_checked || !name.is_empty() {
        Some(name)
    } else {
        None
    }
}

/// Return a prefix of at most 120 Unicode scalar values, even for multibyte names.
#[cfg_attr(verus_keep_ghost, verus_spec(result => ensures
    result@ == value@.take(if value@.len() <= 120 { value@.len() as int } else { 120 }),
))]
pub fn display_chars(value: &str) -> Vec<char> {
    let mut chars = value.chars();
    let mut output = Vec::new();
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant output@.len() <= 120, output@.len() <= value@.len(),
            output@ == value@.take(output@.len() as int),
            chars@ == (output@.len() as int, value@),
        decreases 120 - output@.len(),
    ))]
    while output.len() < 120 {
        match chars.next() {
            Some(c) => output.push(c),
            None => return output,
        }
    }
    output
}

pub enum ReplayStream {
    Registered,
    Personal,
    Rejected,
}

/// Registered services bind to the configured audience; personal connections use the
/// portal origin and carry NyxID service-account identifiers for both service and subject.
#[cfg_attr(verus_keep_ghost, verus_spec(route => ensures
    (route is Registered) == (registered && configured_audience),
    (route is Personal) == (!registered && personal_audience && service_id && subject_id),
    (route is Rejected) == (!(registered && configured_audience)
        && !(!registered && personal_audience && service_id && subject_id)),
))]
pub fn replay_stream(
    registered: bool,
    configured_audience: bool,
    personal_audience: bool,
    service_id: bool,
    subject_id: bool,
) -> ReplayStream {
    if registered && configured_audience {
        ReplayStream::Registered
    } else if !registered && personal_audience && service_id && subject_id {
        ReplayStream::Personal
    } else {
        ReplayStream::Rejected
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!bearer && !assertion),
))]
pub fn cookie_session_allowed(bearer: bool, assertion: bool) -> bool {
    !bearer && !assertion
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (if proxy { !service_account } else { !agent_only }),
))]
pub fn paper_account(proxy: bool, service_account: bool, agent_only: bool) -> bool {
    if proxy {
        !service_account
    } else {
        !agent_only
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(plain => ensures
    plain == (alpha_digit(c) || c == 45 || c == 95 || c == 46 || c == 33 ||
              c == 126 || c == 42 || c == 39 || c == 40 || c == 41),
))]
pub fn literal_subject_byte(c: u8) -> bool {
    (48..=57).contains(&c)
        || (65..=90).contains(&c)
        || (97..=122).contains(&c)
        || matches!(c, 45 | 95 | 46 | 33 | 126 | 42 | 39 | 40 | 41)
}

/// Normalized fields from NyxID's live personal-connection record.
pub struct PersonalConnection {
    pub identity: bool,
    pub slug: bool,
    pub personal: bool,
    pub active: bool,
    pub custom: bool,
    pub catalog_id: bool,
    pub catalog_slug: bool,
    pub node_id: bool,
    pub node_binding: bool,
    pub endpoint: bool,
    pub jwt: bool,
    pub audience: bool,
    pub delegates: bool,
    pub scope: bool,
    pub forward_disabled: bool,
    pub no_auth: bool,
    pub no_credential: bool,
    pub no_api_key: bool,
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (
    c.identity && c.slug && c.personal && c.active && c.custom && !c.catalog_id && !c.catalog_slug
    && !c.node_id && !c.node_binding && c.endpoint && c.jwt && c.audience && c.delegates && c.scope
    && c.forward_disabled && c.no_auth && c.no_credential && c.no_api_key),
))]
pub fn personal_connection(c: PersonalConnection) -> bool {
    c.identity
        && c.slug
        && c.personal
        && c.active
        && c.custom
        && !c.catalog_id
        && !c.catalog_slug
        && !c.node_id
        && !c.node_binding
        && c.endpoint
        && c.jwt
        && c.audience
        && c.delegates
        && c.scope
        && c.forward_disabled
        && c.no_auth
        && c.no_credential
        && c.no_api_key
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (issued as int <= now as int + 5
    && now < expires && issued < expires && expires as int <= issued as int + 300),
))]
pub fn personal_token_time(issued: u64, expires: u64, now: u64) -> bool {
    issued <= now.saturating_add(5) && expires > now && issued < expires && expires - issued <= 300
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (audience && !service_account && live_delegation && timely)))]
pub fn personal_token(
    audience: bool,
    service_account: bool,
    live_delegation: bool,
    timely: bool,
) -> bool {
    audience && !service_account && live_delegation && timely
}

#[derive(Clone, Copy)]
#[cfg_attr(
    not(verus_keep_ghost),
    derive(serde::Deserialize, serde::Serialize, utoipa::ToSchema)
)]
#[cfg_attr(not(verus_keep_ghost), serde(rename_all = "lowercase"))]
pub(crate) enum OrcidSource {
    None,
    Linked,
    Manual,
}

/// Only a manual byline can supply an identifier. A linked iD always comes
/// from the signed-in account's immutable binding, never the submitted JSON.
#[cfg_attr(verus_keep_ghost, verus_spec(plan => ensures
    plan.is_some() == (if source is Manual { supplied && valid } else { !supplied }),
    (plan == Some(true)) == (source is Linked && !supplied),
))]
pub(crate) fn paper_orcid_lookup(source: OrcidSource, supplied: bool, valid: bool) -> Option<bool> {
    match source {
        OrcidSource::Manual if supplied && valid => Some(false),
        OrcidSource::None if !supplied => Some(false),
        OrcidSource::Linked if !supplied => Some(true),
        _ => None,
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (length <= 100 && !forbidden),
))]
pub(crate) fn paper_author_name(length: usize, forbidden: bool) -> bool {
    length <= 100 && !forbidden
}

/// An omitted given name denotes one indivisible public name. A supplied
/// second component must itself be valid, even if the full name is nonempty.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (family_valid && (!given_present || given_valid)),
))]
pub(crate) fn zenodo_name_parts(
    family_valid: bool,
    given_present: bool,
    given_valid: bool,
) -> bool {
    family_valid && (!given_present || given_valid)
}

/// Revision zero is the absent document. Only that revision may insert.
/// Reserve one exact JSON integer for the successful write receipt.
#[cfg_attr(verus_keep_ghost, verus_spec(plan => ensures
    plan.is_some() == (0 <= expected < 9_007_199_254_740_991int),
    plan matches Some((next, insert)) ==> next == expected + 1 && (insert == (expected == 0)),
))]
pub(crate) fn paper_preference_write(expected: i64) -> Option<(i64, bool)> {
    if !(0..9_007_199_254_740_991).contains(&expected) {
        return None;
    }
    Some((expected + 1, expected == 0))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (if initial { inserted && matched == 0 } else { !inserted && matched == 1 }),
))]
pub(crate) fn paper_preference_saved(initial: bool, inserted: bool, matched: u64) -> bool {
    if initial {
        inserted && matched == 0
    } else {
        !inserted && matched == 1
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (1 <= revision <= 9_007_199_254_740_991int),
))]
pub(crate) fn stored_paper_revision(revision: i64) -> bool {
    (1..=9_007_199_254_740_991).contains(&revision)
}

/// Draft ownership is mandatory. A public GET can redact the owner.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (uploader > 0 && ((published && !disclosed) || (disclosed && owner == uploader))),
))]
pub fn zenodo_owner(uploader: u64, owner: u64, disclosed: bool, published: bool) -> bool {
    uploader != 0
        && if disclosed {
            owner == uploader
        } else {
            published
        }
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (cc_by && uncited && joint && approved && company && no_personal_doi),
))]
pub fn zenodo_eligible(
    cc_by: bool,
    uncited: bool,
    joint: bool,
    approved: bool,
    company: bool,
    no_personal_doi: bool,
) -> bool {
    cc_by && uncited && joint && approved && company && no_personal_doi
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (n > 0 && n <= 31457280 && valid_digest),
))]
pub fn zenodo_descriptor(n: u64, valid_digest: bool) -> bool {
    n != 0 && n <= 30 * 1024 * 1024 && valid_digest
}

/// A direct transfer can already be readable before its commit.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (same_file && ((upload && pending) || (completed && exact_size))),
))]
pub fn zenodo_file_receipt(
    same_file: bool,
    upload: bool,
    pending: bool,
    completed: bool,
    exact_size: bool,
) -> bool {
    same_file && ((upload && pending) || (completed && exact_size))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (if legacy { count == 2 } else { count == 1 }),
))]
pub fn zenodo_file_count(count: usize, legacy: bool) -> bool {
    count == if legacy { 2 } else { 1 }
}

/// The legacy and PDF-only plans have the same confirmed prefix up to init.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (prepared && (init == 1 || init == 2) && cursor <= init),
))]
pub fn zenodo_switch_to_pdf(cursor: usize, init: usize, prepared: bool) -> bool {
    prepared && (init == 1 || init == 2) && cursor <= init
}

/// Every earlier step must already be confirmed. An outstanding write
/// blocks every subsequent write, including a second publish.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == ((length==5 || length==6) && cursor < length && !uncertain &&
        ((prepared && !prior) || (rejected && prior && same_request))),
))]
pub fn zenodo_may_write(
    cursor: usize,
    length: usize,
    uncertain: bool,
    prepared: bool,
    rejected: bool,
    prior: bool,
    same_request: bool,
) -> bool {
    (length == 5 || length == 6)
        && cursor < length
        && !uncertain
        && ((prepared && !prior) || (rejected && prior && same_request))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (status == 400 || status == 401 || status == 403 || status == 413 ||
           status == 415 || status == 422 || status == 429),
))]
pub fn zenodo_rejected(status: u16) -> bool {
    matches!(status, 400 | 401 | 403 | 413 | 415 | 422 | 429)
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (canonical && (!pinned || matches)),
))]
pub fn zenodo_grant_owner(canonical: bool, pinned: bool, matches: bool) -> bool {
    canonical && (!pinned || matches)
}

/// A positive rejection ends the old exchange. Only a revalidated failed
/// GitHub release may supersede a pre-upgrade, unbound first claim.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (same_owner && (rejected || (witnessed_redelivery && unbound_initial))),
))]
pub fn zenodo_reacquire(
    same_owner: bool,
    rejected: bool,
    witnessed_redelivery: bool,
    unbound_initial: bool,
) -> bool {
    same_owner && (rejected || (witnessed_redelivery && unbound_initial))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == ((status == 400 || status == 401) && invalid_client),
))]
pub fn zenodo_client_rejected(status: u16, invalid_client: bool) -> bool {
    (status == 400 || status == 401) && invalid_client
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures ok == (status == 401)))]
pub fn zenodo_bearer_rejected(status: u16) -> bool {
    status == 401
}

/// Delay before the next automatic intake, in seconds. A timer never
/// authorizes an exchange or a deposit, and only a pinned edition can retry.
#[cfg_attr(verus_keep_ghost, verus_spec(delay => ensures
    delay == (if !transient || !pinned || completed < 0 || completed >= 12 { 0i64 }
        else if completed == 0 { 60 } else if completed == 1 { 300 }
        else if completed == 2 { 900 } else { 3600 }),
))]
pub fn zenodo_intake_delay(transient: bool, pinned: bool, completed: i64) -> i64 {
    if !transient || !pinned {
        return 0;
    }
    match completed {
        0 => 60,
        1 => 300,
        2 => 900,
        3..=11 => 3600,
        _ => 0,
    }
}

/// Only the archived delivery in #2107 is evidence of a pre-upgrade HTTP 403.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (same_site && same_release && run == 52005823765 && attempt == 1),
))]
pub fn zenodo_refused_delivery(
    same_site: bool,
    same_release: bool,
    run: u64,
    attempt: i64,
) -> bool {
    same_site && same_release && run == 52005823765 && attempt == 1
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (if historical { appointed && distinct && !standing } else { standing }),
))]
pub fn zenodo_joint_authority(
    historical: bool,
    appointed: bool,
    distinct: bool,
    standing: bool,
) -> bool {
    if historical {
        appointed && distinct && !standing
    } else {
        standing
    }
}

/// Return only the first unmet prerequisite. Fail closed on server-bound
/// authority and account checks before describing the caller's own material.
pub(crate) enum EditionCheck {
    Unverified,
    Evidence,
    Publication,
    Deposit,
    Byline,
    Allowed,
}

#[cfg_attr(verus_keep_ghost, verus_spec(check => ensures
    (check is Unverified) == (!authority || !account || (!registering && !(evidence && publication && deposit && byline))),
    (check is Evidence) == (registering && authority && account && !evidence),
    (check is Publication) == (registering && authority && account && evidence && !publication),
    (check is Deposit) == (registering && authority && account && evidence && publication && !deposit),
    (check is Byline) == (registering && authority && account && evidence && publication && deposit && !byline),
    (check is Allowed) == (authority && account && evidence && publication && deposit && byline),
))]
pub(crate) fn zenodo_edition(
    registering: bool,
    authority: bool,
    account: bool,
    evidence: bool,
    publication: bool,
    deposit: bool,
    byline: bool,
) -> EditionCheck {
    if authority && account && evidence && publication && deposit && byline {
        EditionCheck::Allowed
    } else if !registering || !authority || !account {
        EditionCheck::Unverified
    } else if !evidence {
        EditionCheck::Evidence
    } else if !publication {
        EditionCheck::Publication
    } else if !deposit {
        EditionCheck::Deposit
    } else {
        EditionCheck::Byline
    }
}

/// Failed completions invalidate an older link. Only success enters the release inbox.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (completed && push && main && same_repository && valid_commit),
))]
pub fn paper_completion(
    completed: bool,
    push: bool,
    main: bool,
    same_repository: bool,
    valid_commit: bool,
) -> bool {
    completed && push && main && same_repository && valid_commit
}

pub(crate) struct ConsentScopes {
    pub empty: bool,
    pub duplicate: bool,
    pub research: bool,
    pub paper: bool,
    pub joint: bool,
    pub identity: bool,
    pub transfer: bool,
    pub github: bool,
    pub zenodo: bool,
}

/// Reject impossible choices without silently adding permission.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!s.duplicate && (s.empty || s.research)
        && (!s.joint || s.paper)
        && (!s.github || (s.identity && s.transfer && s.paper))
        && (!s.zenodo || (s.github && s.joint))),
))]
pub(crate) fn consent_scopes(s: ConsentScopes) -> bool {
    !s.duplicate
        && (s.empty || s.research)
        && (!s.joint || s.paper)
        && (!s.github || (s.identity && s.transfer && s.paper))
        && (!s.zenodo || (s.github && s.joint))
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (terms_match && in_scope && 0 < revision && current == revision),
))]
pub(crate) fn consent_authorizes(
    current: i64,
    revision: i64,
    terms_match: bool,
    in_scope: bool,
) -> bool {
    terms_match && in_scope && revision > 0 && current == revision
}

#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (terms_match && current == proposed && choice_matches),
))]
pub(crate) fn consent_replay(
    current: i64,
    proposed: i64,
    terms_match: bool,
    choice_matches: bool,
) -> bool {
    current == proposed && terms_match && choice_matches
}

/// Only browser reads carry ambient cookie authority. Reject explicit foreign
/// origins or fetch metadata even on navigations that omit Origin.
#[cfg_attr(verus_keep_ghost, verus_spec(ok => ensures
    ok == (!browser || (origin_allowed && !foreign_fetch)),
))]
pub(crate) fn consent_read(browser: bool, origin_allowed: bool, foreign_fetch: bool) -> bool {
    !browser || (origin_allowed && !foreign_fetch)
}
