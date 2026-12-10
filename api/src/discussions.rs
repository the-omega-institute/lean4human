use super::*;
use crate::auth::{self, Actor};
use axum::{
    body::Bytes,
    extract::{Path, Query},
    http::Method,
};
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, oid::ObjectId, Bson, DateTime, Document},
    options::ReturnDocument,
};

type Params = HashMap<String, String>;
const PAGE_SIZE: usize = 20;
const BAD_DATA: ApiError = ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal_error");
// verus-boundary 23d980b8e079f754b3c993fc2f257a04ea60fab0c58ecf3af644ca2044784598 Registers discussion handlers and HTTP body limits on the Axum router.
pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/discussions/context", get(context))
        .route("/api/v1/threads", get(list).post(create))
        .route(
            "/api/v1/threads/{thread}",
            get(thread).patch(thread).delete(thread),
        )
        .route(
            "/api/v1/threads/{thread}/comments",
            get(comments).post(comments),
        )
        .route(
            "/api/v1/threads/{thread}/comments/{comment}",
            axum::routing::patch(comment).delete(comment),
        )
        .layer(axum::extract::DefaultBodyLimit::max(128 * 1024))
}
// verus-boundary 863c34f09f436b50a6e6a3aa161289223ff3c56469faae5209709c8b3f53a176 Applies canonical_discussion_id to the input bytes and calls the MongoDB ObjectId decoder.
fn id(value: &str) -> Result<ObjectId> {
    if !access_policy::canonical_discussion_id(value.as_bytes()) {
        return Err(MISSING);
    }
    ObjectId::parse_str(value).map_err(|_| MISSING)
}
// verus-boundary 258751c71d4010661ae95d26006f6aab2d8dc529cc39aee6896a80063e347c6e Decodes the optional HTTP pagination cursor through the canonical discussion ObjectId adapter.
fn before(q: &Params) -> Result<Option<ObjectId>> {
    q.get("before").map(|s| id(s)).transpose()
}
// verus-boundary 85bbefdc6839097bdde9936a1bf6788be08fd138c8e8942f1f8240ca5d3fb15c Checks the HTTP JSON media type, decodes serde_json bytes and enforces the endpoint's declared request object field names at the transport boundary.
fn input(h: &HeaderMap, data: &Bytes, allowed: &[&str]) -> Result<Value> {
    if !h
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(ApiError(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "expected_json",
        ));
    }
    let data: Value = serde_json::from_slice(data).map_err(|_| invalid("invalid_json"))?;
    if !data
        .as_object()
        .is_some_and(|m| m.keys().all(|k| allowed.contains(&k.as_str())))
    {
        return Err(invalid("invalid_input"));
    }
    Ok(data)
}
// Thread titles, thread bodies and comment bodies share the same plain-text presentation.
// verus-boundary 4e5e5f3421780cc8a39cde63f6a81838d43b780090cf931fdf9e85972decc8fb Maps a discussion JSON request’s displayed text fields to the verified plain-text validator and their HTTP JSON pointers.
fn check_display(data: &Value) -> std::result::Result<(), JsonError> {
    for (field, path) in [("title", "/title"), ("body", "/body")] {
        if let Some(text) = data[field].as_str() {
            publishing::display_plain(text, path)?;
        }
    }
    Ok(())
}

// verus-boundary 250a5b4ddcadb073a5b963d30729bb991d3e6b207bdf2967e5118bb6ed9d4571 Reads a JSON string, normalizes its Unicode whitespace and length, and passes bytes and derived facts to verified discussion_text.
fn text(v: &Value, max: usize) -> Result<&str> {
    v.as_str()
        .filter(|s| {
            access_policy::discussion_text(
                s.as_bytes(),
                s.chars().count(),
                !s.trim().is_empty(),
                max,
            )
        })
        .map(str::trim)
        .ok_or(invalid("invalid_input"))
}
// verus-boundary c5e1386a4fea02c872d7c8493ce419c0698f96ab580462eb5150e44c972834c8 Maps HTTP visibility and owner strings to the inputs of the verified valid_thread_visibility decision.
fn visibility<'a>(owner: &str, value: &'a str) -> Result<&'a str> {
    use access_policy::ThreadVisibility;
    let visibility = match value {
        "public" => ThreadVisibility::Public,
        "private" => ThreadVisibility::Private,
        "internal" => ThreadVisibility::Internal,
        _ => ThreadVisibility::Unknown,
    };
    if access_policy::valid_thread_visibility(
        owner == "personal",
        owner == "organization",
        visibility,
    ) {
        Ok(value)
    } else {
        Err(invalid("invalid_visibility"))
    }
}
// verus-boundary a1692388447e5eda37f5d0b904299891b1742ade71a6fe1446df3343e5084592 Serializes a provider actor subject and display name into the embedded MongoDB author document.
fn author(who: &Actor) -> Document {
    doc! {"subject":&who.user.subject,"name":who.user.name.as_deref()}
}
// verus-boundary 7753c51dca6967029473d29abe22ffa81f9606631f9e41e7da330caed663b635 Reads the subject from the embedded BSON author document.
fn author_subject(row: &Document) -> Option<&str> {
    row.get_document("author").ok()?.get_str("subject").ok()
}
// verus-boundary 3d9fa53560a055a916200bc30178794ad1f5bedb788567e4d67d205a3025ec85 Reads a required BSON string or returns the stored-data decoding error.
fn field<'a>(row: &'a Document, k: &str) -> Result<&'a str> {
    row.get_str(k).map_err(|_| BAD_DATA)
}
// verus-boundary fcadb3b809790f273fa541bb984268ecbc6a340f8867680a673f2eae5b43f97a Forwards the optional actor to the external organization-role lookup.
async fn role(a: &App, who: Option<&Actor>, org: &str) -> Result<Option<String>> {
    match who {
        Some(w) => w.role(a, org).await,
        None => Ok(None),
    }
}
// verus-boundary 00690a88d60e70e90bbe87f2e059625a052a0b3243785d0d63aea8fac2a02716 Translates optional NyxID role strings into ThreadRole values consumed by the verified access-policy functions.
fn thread_role(role: Option<&str>) -> access_policy::ThreadRole {
    use access_policy::ThreadRole;
    match role {
        Some("admin") => ThreadRole::Admin,
        Some("member") => ThreadRole::Member,
        Some(_) => ThreadRole::Observer,
        None => ThreadRole::None,
    }
}

struct Access {
    edit: bool,
    browser: bool,
    manage: bool,
    org_role: Option<String>,
    comment: bool,
}
// verus-boundary c862be78e0be646074207bf5d17be086edb054a45544269676ad5135b120f00d Reads BSON ownership and author fields, retrieves organization roles according to thread_role_lookup, and maps verified thread_rights to HTTP permissions.
async fn access(a: &App, who: Option<&Actor>, row: &Document) -> Result<Access> {
    let personal = field(row, "ownerType")? == "personal";
    let owner = field(row, "ownerId")?;
    let public = field(row, "visibility")? == "public";
    use access_policy::RoleLookup;
    let role = match access_policy::thread_role_lookup(personal, public) {
        RoleLookup::Personal => None,
        RoleLookup::PublicOrganization => role(a, who, owner).await.unwrap_or(None),
        RoleLookup::RestrictedOrganization => role(a, who, owner).await?,
    };
    let own = personal && who.is_some_and(|w| w.user.subject == owner);
    let rights = access_policy::thread_rights(
        public,
        own,
        thread_role(role.as_deref()),
        who.is_some(),
        who.is_some_and(|w| author_subject(row) == Some(&w.user.subject)),
    );
    if !rights.visible {
        return Err(MISSING);
    }
    let browser = who.is_some_and(|w| w.kind == "browser");
    Ok(Access {
        browser,
        org_role: role,
        edit: rights.edit,
        manage: rights.manage,
        comment: rights.comment,
    })
}
// verus-boundary 2e0ce9c62b40418d8f2ff4fec532eecbd9836e3dab012d081f52853df348f3b8 Translates MongoDB object IDs, datetimes and BSON documents into the HTTP JSON representation.
fn view(mut row: Document) -> Result<Value> {
    if let Ok(id) = row.get_object_id("_id") {
        row.remove("_id");
        row.insert("id", id.to_hex());
    }
    for key in ["createdAt", "updatedAt"] {
        if let Ok(date) = row.get_datetime(key) {
            row.insert(key, date.try_to_rfc3339_string().map_err(|_| BAD_DATA)?);
        }
    }
    serde_json::to_value(row).map_err(|_| BAD_DATA)
}
// Keep complete, independently readable paragraphs. Authorised editors use the
// original value to correct their text. No source link is invented for a discussion.
// verus-boundary ac3814c29c15315cee89ea4446d7a398206eb996d3bc29a328d6a42bbf159527 Routes the discussion title and body JSON fields to the shared prose projection.
fn reading_view(mut value: Value) -> Value {
    let id = value["id"].as_str().unwrap_or_default().to_owned();
    publishing::reading_field(&mut value, "title", &id);
    publishing::reading_field(&mut value, "body", "");
    value
}

// verus-boundary 724c1c1e23cb65b4dcc19e5530ea9bd8a6620d4837d844e1c0a7e8a6a5371247 Converts a MongoDB thread to JSON and serializes its verified edit, deletion, visibility and comment permissions.
fn thread_view(mut row: Document, p: &Access) -> Result<Value> {
    row.remove("comments");
    let mut value = view(row)?;
    if !p.edit {
        value = reading_view(value);
    }
    value["permissions"] = json!({"edit":p.edit,"delete":access_policy::can_delete_thread(p.browser, p.edit),"changeVisibility":p.manage,"comment":p.comment});
    Ok(value)
}
// verus-boundary a034050d7999990a1bc16925d39cd7cf9146f687ae14e6fc4586744b2722a3f7 Loads thread ownership from BSON and executes the grant lookup selected by the verified moderation route.
async fn can_moderate_comments(a: &App, thread: &Document, p: &Access) -> Result<bool> {
    let deployment_org = if p.browser {
        let owner = field(thread, "ownerId")?;
        field(thread, "ownerType")? == "organization" && a.organization_id.as_deref() == Some(owner)
    } else {
        false
    };
    match access_policy::moderation(p.browser, deployment_org, p.org_role.is_some(), p.manage) {
        access_policy::Moderation::Deny => Ok(false),
        access_policy::Moderation::Allow => Ok(true),
        access_policy::Moderation::CheckGrant => {
            permissions::allowed(
                a,
                field(thread, "ownerId")?,
                permissions::Principal::OrganizationRole(p.org_role.as_deref().ok_or(BAD_DATA)?),
                &permissions::MODERATE_COMMENTS,
                None,
            )
            .await
        }
    }
}
// verus-boundary f9a668a0e2091301e7481f3e81c394ae14805c1b64c476e8d8a58fde552fd288 Reads the embedded BSON author subject, compares it to the actor identity, and calls the verified access_policy::reply_rights.
fn reply_rights(row: &Document, who: Option<&Actor>, p: &Access, moderate: bool) -> (bool, bool) {
    access_policy::reply_rights(
        p.comment,
        who.is_some_and(|u| author_subject(row) == Some(&u.user.subject)),
        p.browser,
        moderate,
    )
}
// verus-boundary e382633e6114db480d998ac48093b6b0a0cd0d5f2d9d5d3a4526f29ccb824e88 Converts a stored comment to JSON and attaches its verified reply rights.
fn reply_view(row: Document, who: Option<&Actor>, p: &Access, moderate: bool) -> Result<Value> {
    let (edit, delete) = reply_rights(&row, who, p, moderate);
    let mut value = view(row)?;
    if !edit {
        value = reading_view(value);
    }
    value["permissions"] = json!({"edit":edit,"delete":delete});
    Ok(value)
}
// verus-boundary 139ca99e1403efdaee82ec17eaf74697d100acf3ed94a6e97cbe4f585a030140 Serializes the rows and cursor selected by the verified retain_page function as JSON.
fn page(key: &str, mut rows: Vec<Value>) -> Json<Value> {
    let cursor = pagination::retain_page(&mut rows, PAGE_SIZE).map(|last| rows[last]["id"].clone());
    Json(json!({(key):rows,"nextCursor":cursor}))
}
// verus-boundary 52892d878e2ec933773018957dbc9024540774cd5adb08ad045b4fa6e0c8bf6d Reads the actor and organizations from the identity provider and maps either its result or its error to the context JSON.
async fn context(State(a): State<App>, h: HeaderMap) -> Result<Json<Value>> {
    let who = auth::actor(&a, &h, &Method::GET).await?;
    let orgs = match &who {
        Some(w) => w.organizations(&a).await,
        None => Ok(vec![]),
    };
    let err = orgs.as_ref().err().map(|e| e.1);
    Ok(Json(
        json!({"actor":who,"organizations":orgs.unwrap_or_default(),"organizationsUnavailable":err.is_some(),"organizationsError":err}),
    ))
}
// verus-boundary d7ffbbd590892ac34322483ab26552ac57d8eb4b6bb6c5c007a31dc7885fadf0 Decodes the requested space with verified query_space, retrieves the caller's organization role when required, then runs the scoped MongoDB query.
async fn list(State(a): State<App>, h: HeaderMap, Query(q): Query<Params>) -> Result<Json<Value>> {
    let who = auth::actor(&a, &h, &Method::GET).await?;
    let space = q.get("space").map(String::as_str).unwrap_or("public");
    use access_policy::QuerySpace;
    let mut filter = match access_policy::query_space(
        space == "public",
        space == "personal",
        space == "organization",
        who.is_some(),
    ) {
        QuerySpace::Public => doc! {"visibility":"public"},
        QuerySpace::Login => return Err(LOGIN),
        QuerySpace::Unknown => return Err(invalid("invalid_space")),
        QuerySpace::Personal => {
            doc! {"ownerType":"personal","ownerId":&who.as_ref().ok_or(LOGIN)?.user.subject}
        }
        QuerySpace::Organization => {
            let org_id = q.get("orgId").ok_or(MISSING)?;
            who.as_ref()
                .ok_or(LOGIN)?
                .role(&a, org_id)
                .await?
                .ok_or(MISSING)?;
            doc! {"ownerType":"organization","ownerId":org_id}
        }
    };
    if let Some(cursor) = before(&q)? {
        filter.insert("_id", doc! {"$lt":cursor});
    }
    let rows: Vec<Document> = a
        .store
        .threads()
        .await?
        .find(filter)
        .projection(doc! {"comments":0,"body":0})
        .sort(doc! {"_id":-1})
        .limit(PAGE_SIZE as i64 + 1)
        .await?
        .try_collect()
        .await?;
    Ok(page(
        "threads",
        rows.into_iter()
            .map(|row| view(row).map(reading_view))
            .collect::<Result<_>>()?,
    ))
}
// verus-boundary 61c40669d2e647f63b45fec18b29cb75c3e223b2acfe273b581035a899f209a6 Parses the HTTP owner and visibility, obtains the selected organization grant and calls the verified creation and creator_rights functions before inserting the BSON thread and reporting its permissions.
async fn create(State(a): State<App>, h: HeaderMap, body: Bytes) -> Result<Response> {
    let who = auth::action_actor(&a, &h, &Method::POST, Some(&permissions::CREATE_THREAD))
        .await?
        .ok_or(LOGIN)?;
    let data = input(
        &h,
        &body,
        &["ownerType", "orgId", "visibility", "title", "body"],
    )?;
    if let Err(error) = check_display(&data) {
        return Ok(error.into_response());
    }
    let owner = data["ownerType"].as_str().ok_or(invalid("invalid_owner"))?;
    let org = access_policy::organization_owner(
        owner == "personal",
        owner == "organization",
        data.get("orgId").is_some(),
    )
    .ok_or(invalid("invalid_owner"))?;
    let v = match data.get("visibility") {
        Some(v) => visibility(owner, v.as_str().ok_or(invalid("invalid_visibility"))?)?,
        None => access_policy::default_thread_visibility(org),
    };
    let owner_id = if org {
        text(&data["orgId"], 128)?
    } else {
        &who.user.subject
    };
    let service_account = who.kind == "service_account";
    use access_policy::ThreadCreator;
    let creator = if service_account {
        if !access_policy::service_thread_scope(org, v == "internal")
            || !permissions::service_account_allowed(
                &a,
                &who,
                owner_id,
                &permissions::CREATE_THREAD,
            )
            .await?
        {
            return Err(DENIED);
        }
        ThreadCreator::ServiceAccount
    } else if org {
        let role = who.role(&a, owner_id).await?.ok_or(DENIED)?;
        let role_kind = thread_role(Some(&role));
        let manager = if a.organization_id.as_deref() == Some(owner_id) {
            let granted = permissions::allowed(
                &a,
                owner_id,
                who.organization_principal(&role),
                &permissions::CREATE_THREAD,
                who.permission_claims.as_ref(),
            )
            .await?;
            access_policy::create_deployment_thread(granted, role_kind, v == "public")
                .ok_or(DENIED)?
        } else {
            access_policy::create_org_thread(role_kind, v == "public").ok_or(DENIED)?
        };
        ThreadCreator::Organization {
            manager,
            role: role_kind,
        }
    } else {
        ThreadCreator::Personal
    };
    let (manager, edit) = access_policy::creator_rights(creator);
    let now = DateTime::now();
    let row = doc! {"_id":ObjectId::new(),"ownerType":owner,"ownerId":owner_id,"visibility":v,"author":author(&who),"title":text(&data["title"],160)?,"body":text(&data["body"],16000)?,"commentCount":0,"comments":[],"createdAt":now,"updatedAt":now};
    a.store.threads().await?.insert_one(&row).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"thread":thread_view(row,&Access{edit,browser:who.kind=="browser",manage:manager,org_role:None,comment:edit})?})),
    )
        .into_response())
}
// verus-boundary 06125a323bfcb28bc7fef05d3f454ee3b8e28306ff06c7a7faf83dbaf376cb12 Composes the MongoDB load_row call with the access adapter for the retrieved thread.
async fn load(
    a: &App,
    who: Option<&Actor>,
    key: &str,
    projection: Document,
) -> Result<(Document, Access, Document)> {
    let (row, guard) = load_row(a, key, projection, None).await?;
    let p = access(a, who, &row).await?;
    Ok((row, p, guard))
}

// verus-boundary 2f4827cf7b659b7a488e942384a72a73879cefb350efbe6ea666fd9345ca2e3c Reads the MongoDB document using its ID and optional organization selector and prepares a conditional-write filter from its observed visibility.
async fn load_row(
    a: &App,
    key: &str,
    projection: Document,
    organization: Option<&str>,
) -> Result<(Document, Document)> {
    let mut guard = doc! {"_id":id(key)?};
    if let Some(organization) = organization {
        guard.insert("ownerType", "organization");
        guard.insert("ownerId", organization);
    }
    let row = a
        .store
        .threads()
        .await?
        .find_one(guard.clone())
        .projection(projection)
        .await?
        .ok_or(MISSING)?;
    guard.insert("visibility", field(&row, "visibility")?);
    Ok((row, guard))
}

// verus-boundary b521833ab4a28b2766697589df41cb89ec68b05f5c6ad032c5f28006dce41c74 Reads the BSON visibility field and converts an unsuccessful verified current_visibility comparison into the HTTP conflict error.
fn check_visibility(row: &Document, expected: Option<&str>) -> Result<()> {
    if !access_policy::current_visibility(
        expected.map(str::as_bytes),
        field(row, "visibility")?.as_bytes(),
    ) {
        return Err(CHANGED);
    }
    Ok(())
}
// verus-boundary 1399a682469456a54e4c26f632dab7b2c9844c4014aa5d1170e448e7195ac92f Translates the HTTP read, edit or delete action to MongoDB operations and applies thread rights, current_visibility, has_thread_edit and visibility_change before conditional writes.
async fn thread(
    State(a): State<App>,
    Path(key): Path<String>,
    Query(q): Query<Params>,
    h: HeaderMap,
    method: Method,
    body: Bytes,
) -> Result<Response> {
    let who = auth::actor(&a, &h, &method).await?;
    let (row, p, mut guard) = load(&a, who.as_ref(), &key, doc! {"comments":0}).await?;
    if method == Method::GET {
        return Ok(Json(json!({"thread":thread_view(row,&p)?})).into_response());
    }
    if !p.edit {
        return Err(DENIED);
    }
    let coll = a.store.threads().await?;
    if method == Method::DELETE {
        if let Some(v) = q.get("expectedVisibility") {
            check_visibility(&row, Some(v))?
        }
        if coll.delete_one(guard).await?.deleted_count == 0 {
            return Err(CHANGED);
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let data = input(
        &h,
        &body,
        &["title", "body", "expectedVisibility", "visibility"],
    )?;
    if let Err(error) = check_display(&data) {
        return Ok(error.into_response());
    }
    check_visibility(&row, data["expectedVisibility"].as_str())?;
    if !access_policy::has_thread_edit(
        data.get("expectedVisibility").is_some(),
        data.as_object().unwrap().len(),
    ) {
        return Err(invalid("invalid_input"));
    }
    let mut set = doc! {"updatedAt":DateTime::now()};
    for (field, max) in [("title", 160), ("body", 16000)] {
        if let Some(v) = data.get(field) {
            set.insert(field, text(v, max)?);
        }
    }
    if let Some(v) = data.get("visibility") {
        let v = visibility(
            field(&row, "ownerType")?,
            v.as_str().ok_or(invalid("invalid_visibility"))?,
        )?;
        use access_policy::VisibilityChange;
        match access_policy::visibility_change(
            field(&row, "visibility")? == v,
            p.manage,
            v == "public",
        ) {
            VisibilityChange::Keep => (),
            VisibilityChange::Deny => return Err(DENIED),
            VisibilityChange::Publish => {
                set.insert("visibility", v);
                guard.insert("commentCount", 0);
            }
            VisibilityChange::Restrict => {
                set.insert("visibility", v);
            }
        }
    }
    let new = coll
        .find_one_and_update(guard, doc! {"$set":set})
        .return_document(ReturnDocument::After)
        .projection(doc! {"comments":0})
        .await?
        .ok_or(CHANGED)?;
    Ok(Json(json!({"thread":thread_view(new,&p)?})).into_response())
}
// verus-boundary 3797a589d4bfd369ae7a3f667b0ccd00781c5eda0fb37d5b190be3b5acafe840 Constructs the BSON field projection for a thread and its caller-supplied comment expression.
fn projection(comments: Bson) -> Document {
    doc! {"ownerType":1,"ownerId":1,"visibility":1,"author":1,"commentCount":1,"comments":comments}
}
// verus-boundary 2a95d8e5f8cfc9f87f8f33c10a016ea9f18740bcf98ceb35b7064159ccccfd8c Fetches and renders a MongoDB comment page, or appends with the verified capacity limit and interprets the write through append_comment.
async fn comments(
    State(a): State<App>,
    Path(key): Path<String>,
    Query(q): Query<Params>,
    h: HeaderMap,
    method: Method,
    body: Bytes,
) -> Result<Response> {
    let who = auth::actor(&a, &h, &method).await?;
    if method == Method::GET {
        let cond = before(&q)?
            .map(|id| Bson::Document(doc! {"$lt":["$$c.id",id.to_hex()]}))
            .unwrap_or(Bson::Boolean(true));
        let selection = doc! {"$slice":[{"$sortArray":{"input":{"$filter":{"input":"$comments","as":"c","cond":cond}},"sortBy":{"id":-1}}},PAGE_SIZE as i64 + 1]};
        let (row, p, _) = load(&a, who.as_ref(), &key, projection(selection.into())).await?;
        let moderate = can_moderate_comments(&a, &row, &p).await?;
        let items = row
            .get_array("comments")
            .map_err(|_| BAD_DATA)?
            .iter()
            .map(|c| {
                reply_view(
                    c.as_document().ok_or(BAD_DATA)?.clone(),
                    who.as_ref(),
                    &p,
                    moderate,
                )
            })
            .collect::<Result<_>>()?;
        return Ok(page("comments", items).into_response());
    }
    let w = who.as_ref().ok_or(LOGIN)?;
    let (row, p, mut guard) = load(&a, Some(w), &key, doc! {"comments":0}).await?;
    if !p.comment {
        return Err(DENIED);
    }
    let data = input(&h, &body, &["body", "expectedVisibility"])?;
    if let Err(error) = check_display(&data) {
        return Ok(error.into_response());
    }
    check_visibility(&row, data["expectedVisibility"].as_str())?;
    let now = DateTime::now();
    let item = doc! {"id":ObjectId::new().to_hex(),"author":author(w),"body":text(&data["body"],2000)?,"createdAt":now,"updatedAt":now};
    guard.insert("commentCount", doc! {"$lt":access_policy::comment_limit()});
    let matched = a
        .store
        .threads()
        .await?
        .update_one(
            guard,
            doc! {"$push":{"comments":&item},"$inc":{"commentCount":1}},
        )
        .await?
        .matched_count;
    match access_policy::append_comment(matched, row.get_i32("commentCount").unwrap_or(0)) {
        access_policy::AppendComment::Written => (),
        access_policy::AppendComment::Full => {
            return Err(ApiError(StatusCode::CONFLICT, "thread_full"))
        }
        access_policy::AppendComment::Changed => return Err(CHANGED),
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({"comment":reply_view(item,Some(w),&p,false)?})),
    )
        .into_response())
}
// verus-boundary 99dc12538c038fcacb333d6f93b78268e5527825b11ef4ad48338d3cefd6e090 Maps the HTTP verb and credentials through comment_actor, obtains external grants, passes its authorization to verified comment_mutation_rights and checks current_visibility before the guarded MongoDB write.
async fn comment(
    State(a): State<App>,
    Path((key, cid)): Path<(String, String)>,
    Query(q): Query<Params>,
    h: HeaderMap,
    method: Method,
    body: Bytes,
) -> Result<Response> {
    let action = (method == Method::DELETE).then_some(&permissions::MODERATE_COMMENTS);
    let who = auth::action_actor(&a, &h, &method, action).await?;
    id(&cid)?;
    let selected = projection(doc! {"$elemMatch":{"id":&cid}}.into());
    use access_policy::CommentActor;
    let path = access_policy::comment_actor(
        method == Method::DELETE,
        who.is_some(),
        who.as_ref().is_some_and(|w| w.kind == "browser"),
        who.as_ref().is_some_and(|w| w.kind == "service_account"),
    );
    let (row, access, mut guard) = if !matches!(path, CommentActor::ThreadParticipant) {
        let actor = who.as_ref().ok_or(LOGIN)?;
        let org = a.organization_id.as_deref().ok_or(DENIED)?;
        let action = &permissions::MODERATE_COMMENTS;
        let allowed = if matches!(path, CommentActor::ServiceModerator) {
            permissions::service_account_allowed(&a, actor, org, action).await?
        } else {
            let role = actor.role(&a, org).await?.ok_or(DENIED)?;
            permissions::allowed(
                &a,
                org,
                actor.organization_principal(&role),
                action,
                actor.permission_claims.as_ref(),
            )
            .await?
        };
        if !allowed {
            return Err(DENIED);
        }
        let (row, guard) = load_row(&a, &key, selected, Some(org)).await?;
        (row, None, guard)
    } else {
        let (row, access, guard) = load(&a, who.as_ref(), &key, selected).await?;
        (row, Some(access), guard)
    };
    let mut item = row
        .get_array("comments")
        .ok()
        .and_then(|c| c.first())
        .and_then(Bson::as_document)
        .ok_or(MISSING)?
        .clone();
    use access_policy::ReplyAuthorization;
    let authorization = if let Some(access) = &access {
        let moderate = can_moderate_comments(&a, &row, access).await?;
        let (edit, delete) = reply_rights(&item, who.as_ref(), access, moderate);
        ReplyAuthorization::Participant {
            edit,
            delete,
            moderate,
        }
    } else {
        ReplyAuthorization::GrantedModerator
    };
    let (edit, delete, moderate) = access_policy::comment_mutation_rights(authorization);
    guard.insert("comments.id", &cid);
    let coll = a.store.threads().await?;
    if method == Method::DELETE {
        if !delete {
            return Err(DENIED);
        }
        if let Some(v) = q.get("expectedVisibility") {
            check_visibility(&row, Some(v))?
        }
        if coll
            .update_one(
                guard,
                doc! {"$pull":{"comments":{"id":cid}},"$inc":{"commentCount":-1}},
            )
            .await?
            .matched_count
            == 0
        {
            return Err(CHANGED);
        }
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if !edit {
        return Err(DENIED);
    }
    let p = access.as_ref().ok_or(DENIED)?;
    let data = input(&h, &body, &["body", "expectedVisibility"])?;
    if let Err(error) = check_display(&data) {
        return Ok(error.into_response());
    }
    check_visibility(&row, data["expectedVisibility"].as_str())?;
    let body = text(&data["body"], 2000)?;
    let now = DateTime::now();
    item.insert("body", body);
    item.insert("updatedAt", now);
    if coll
        .update_one(
            guard,
            doc! {"$set":{"comments.$.body":body,"comments.$.updatedAt":now}},
        )
        .await?
        .matched_count
        == 0
    {
        return Err(CHANGED);
    }
    Ok(Json(json!({"comment":reply_view(item,who.as_ref(),p,moderate)?})).into_response())
}
