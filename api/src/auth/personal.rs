use super::*;

fn personal_connection(row: &Value, id: &str, slug: &str, origin: &str) -> bool {
    row["id"] == id
        && row["slug"] == slug
        && row["credential_source"]["type"] == "personal"
        && row["is_active"] == true
        && row["source"] == "custom"
        && row["catalog_service_id"].is_null()
        && row["catalog_service_slug"].is_null()
        && row["node_id"].is_null()
        && row["has_node_binding"] == false
        && row["endpoint_url"]
            .as_str()
            .and_then(|s| endpoint(s, false).ok())
            .is_some_and(|u| u.path() == "/" && u.origin().ascii_serialization() == origin)
        && matches!(
            row["identity_propagation_mode"].as_str(),
            Some("jwt" | "both")
        )
        && row["identity_jwt_audience"] == origin
        && row["inject_delegation_token"] == true
        && row["delegation_token_scope"] == "account:read"
        && row["forward_access_token"] == false
        && row["auth_method"] == "none"
        && row["credential_type"] == "none"
        && row["api_key_id"].is_null()
}

pub(crate) async fn account_assertion(a: &App, h: &HeaderMap) -> Result<Value> {
    let browser = a.browser.as_ref();
    let (assertion, personal) = a
        .identity
        .verify_connection(&a.http, h, browser.map(|b| b.origin.as_str()))
        .await?;
    if !personal {
        return Ok(assertion);
    }
    if h.contains_key("authorization") || assertion["sa"] == true {
        return Err(BAD);
    }
    let delegation = valid_token(one(h, DELEGATION_HEADER)?.ok_or(BAD)?)?;
    let browser = browser.ok_or(BAD)?;
    let provider = browser.provider(&a.http).await?;
    if provider.issuer != assertion["iss"]
        || a.org_base.origin() != provider.token_endpoint.origin()
    {
        return Err(ORG_DOWN);
    }
    let token = browser
        .keys
        .claims(
            &a.http,
            &provider.jwks_uri,
            &provider.issuer,
            &[&provider.issuer],
            delegation,
            false,
        )
        .await?;
    let issued = token["iat"].as_u64().ok_or(BAD)?;
    let expires = token["exp"].as_u64().ok_or(BAD)?;
    let time = now();
    if token["aud"] != provider.issuer
        || token["sub"] != assertion["sub"]
        || token["sa"] == true
        || token["token_type"] != "access"
        || token["delegation_origin"] != "service"
        || token["delegated"] != true
        || token["scope"] != "account:read"
        || issued > time.saturating_add(5)
        || expires <= time
        || issued >= expires
        || expires - issued > 300
    {
        return Err(BAD);
    }
    let slug = token["act"]["sub"]
        .as_str()
        .filter(|s| identity::ident(s))
        .ok_or(BAD)?;
    let id = assertion["nyx_service_id"].as_str().ok_or(BAD)?;
    let key = read_org(a, &format!("/api/v1/keys/{id}"), delegation, true).await?;
    if !personal_connection(&key, id, slug, &browser.origin) {
        return Err(DENIED);
    }
    let profile = read_org(a, "/api/v1/users/me", delegation, true).await?;
    if profile["id"] != assertion["sub"]
        || profile["user_type"] != "person"
        || profile["is_active"] != true
    {
        return Err(DENIED);
    }
    let checked_at = now();
    if assertion["exp"].as_u64().ok_or(BAD)? <= checked_at || expires <= checked_at {
        return Err(BAD);
    }
    Ok(assertion)
}
