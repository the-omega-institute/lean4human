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
fn id(value: &str) -> Result<ObjectId> {
    if value.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(MISSING);
    }
    ObjectId::parse_str(value).map_err(|_| MISSING)
}
fn before(q: &Params) -> Result<Option<ObjectId>> {
    q.get("before").map(|s| id(s)).transpose()
}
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
fn text(v: &Value, max: usize) -> Result<&str> {
    v.as_str()
        .filter(|s| {
            !s.trim().is_empty()
                && s.chars().count() <= max
                && !s
                    .chars()
                    .any(|c| c.is_ascii_control() && !matches!(c, '\n' | '\r' | '\t'))
        })
        .map(str::trim)
        .ok_or(invalid("invalid_input"))
}
fn visibility<'a>(owner: &str, value: &'a str) -> Result<&'a str> {
    if value == "public"
        || (owner == "personal" && value == "private")
        || (owner == "organization" && value == "internal")
    {
        Ok(value)
    } else {
        Err(invalid("invalid_visibility"))
    }
}
fn author(who: &Actor) -> Document {
    doc! {"subject":&who.user.subject,"name":who.user.name.as_deref()}
}
fn author_subject(row: &Document) -> Option<&str> {
    row.get_document("author").ok()?.get_str("subject").ok()
}
fn field<'a>(row: &'a Document, k: &str) -> Result<&'a str> {
    row.get_str(k).map_err(|_| BAD_DATA)
}
async fn role(a: &App, who: Option<&Actor>, org: &str) -> Result<Option<String>> {
    match who {
        Some(w) => w.role(a, org).await,
        None => Ok(None),
    }
}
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
async fn access(a: &App, who: Option<&Actor>, row: &Document) -> Result<Access> {
    let personal = field(row, "ownerType")? == "personal";
    let owner = field(row, "ownerId")?;
    let public = field(row, "visibility")? == "public";
    let role = if !personal {
        match role(a, who, owner).await {
            Err(_) if public => None,
            other => other?,
        }
    } else {
        None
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
fn thread_view(mut row: Document, p: &Access) -> Result<Value> {
    row.remove("comments");
    let mut value = view(row)?;
    value["permissions"] = json!({"edit":p.edit,"delete":p.browser && p.edit,"changeVisibility":p.manage,"comment":p.comment});
    Ok(value)
}
async fn can_moderate_comments(a: &App, thread: &Document, p: &Access) -> Result<bool> {
    if !p.browser {
        return Ok(false);
    }
    let owner = field(thread, "ownerId")?;
    if field(thread, "ownerType")? == "organization" && a.organization_id.as_deref() == Some(owner)
    {
        return match p.org_role.as_deref() {
            Some(role) => {
                permissions::allowed(
                    a,
                    owner,
                    permissions::Principal::OrganizationRole(role),
                    &permissions::MODERATE_COMMENTS,
                    None,
                )
                .await
            }
            None => Ok(false),
        };
    }
    Ok(p.manage)
}
fn reply_rights(row: &Document, who: Option<&Actor>, p: &Access, moderate: bool) -> (bool, bool) {
    access_policy::reply_rights(
        p.comment,
        who.is_some_and(|u| author_subject(row) == Some(&u.user.subject)),
        p.browser,
        moderate,
    )
}
fn reply_view(row: Document, who: Option<&Actor>, p: &Access, moderate: bool) -> Result<Value> {
    let (edit, delete) = reply_rights(&row, who, p, moderate);
    let mut value = view(row)?;
    value["permissions"] = json!({"edit":edit,"delete":delete});
    Ok(value)
}
fn page(key: &str, mut rows: Vec<Value>) -> Json<Value> {
    let cursor = pagination::retain_page(&mut rows, PAGE_SIZE).map(|last| rows[last]["id"].clone());
    Json(json!({(key):rows,"nextCursor":cursor}))
}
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
async fn list(State(a): State<App>, h: HeaderMap, Query(q): Query<Params>) -> Result<Json<Value>> {
    let who = auth::actor(&a, &h, &Method::GET).await?;
    let mut filter = match q.get("space").map(String::as_str).unwrap_or("public") {
        "public" => doc! {"visibility":"public"},
        space => {
            let w = who.as_ref().ok_or(LOGIN)?;
            match space {
                "personal" => doc! {"ownerType":"personal","ownerId":&w.user.subject},
                "organization" => {
                    let id = q.get("orgId").ok_or(MISSING)?;
                    w.role(&a, id).await?.ok_or(MISSING)?;
                    doc! {"ownerType":"organization","ownerId":id}
                }
                _ => return Err(invalid("invalid_space")),
            }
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
        rows.into_iter().map(view).collect::<Result<_>>()?,
    ))
}
async fn create(State(a): State<App>, h: HeaderMap, body: Bytes) -> Result<Response> {
    let who = auth::action_actor(&a, &h, &Method::POST, Some(&permissions::CREATE_THREAD))
        .await?
        .ok_or(LOGIN)?;
    let data = input(
        &h,
        &body,
        &["ownerType", "orgId", "visibility", "title", "body"],
    )?;
    let owner = data["ownerType"].as_str().ok_or(invalid("invalid_owner"))?;
    let org = match owner {
        "personal" if data.get("orgId").is_none() => false,
        "organization" => true,
        _ => return Err(invalid("invalid_owner")),
    };
    let v = match data.get("visibility") {
        Some(v) => visibility(owner, v.as_str().ok_or(invalid("invalid_visibility"))?)?,
        None if org => "internal",
        None => "private",
    };
    let owner_id = if org {
        text(&data["orgId"], 128)?
    } else {
        &who.user.subject
    };
    let service_account = who.kind == "service_account";
    let (manager, edit) = if service_account {
        if !org
            || v != "internal"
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
        (false, false)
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
        (manager, manager || role == "member")
    } else {
        (true, true)
    };
    let now = DateTime::now();
    let row = doc! {"_id":ObjectId::new(),"ownerType":owner,"ownerId":owner_id,"visibility":v,"author":author(&who),"title":text(&data["title"],160)?,"body":text(&data["body"],16000)?,"commentCount":0,"comments":[],"createdAt":now,"updatedAt":now};
    a.store.threads().await?.insert_one(&row).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"thread":thread_view(row,&Access{edit,browser:who.kind=="browser",manage:manager,org_role:None,comment:edit})?})),
    )
        .into_response())
}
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

fn check_visibility(row: &Document, expected: Option<&str>) -> Result<()> {
    if expected != Some(field(row, "visibility")?) {
        return Err(CHANGED);
    }
    Ok(())
}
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
    check_visibility(&row, data["expectedVisibility"].as_str())?;
    if data.as_object().unwrap().len() < 2 {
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
        if field(&row, "visibility")? != v {
            if !p.manage {
                return Err(DENIED);
            }
            set.insert("visibility", v);
            if v == "public" {
                guard.insert("commentCount", 0);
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
fn projection(comments: Bson) -> Document {
    doc! {"ownerType":1,"ownerId":1,"visibility":1,"author":1,"commentCount":1,"comments":comments}
}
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
    check_visibility(&row, data["expectedVisibility"].as_str())?;
    let now = DateTime::now();
    let item = doc! {"id":ObjectId::new().to_hex(),"author":author(w),"body":text(&data["body"],2000)?,"createdAt":now,"updatedAt":now};
    guard.insert("commentCount", doc! {"$lt":1000});
    if a.store
        .threads()
        .await?
        .update_one(
            guard,
            doc! {"$push":{"comments":&item},"$inc":{"commentCount":1}},
        )
        .await?
        .matched_count
        == 0
    {
        if row.get_i32("commentCount").unwrap_or(0) >= 1000 {
            return Err(ApiError(StatusCode::CONFLICT, "thread_full"));
        }
        return Err(CHANGED);
    }
    Ok((
        StatusCode::CREATED,
        Json(json!({"comment":reply_view(item,Some(w),&p,false)?})),
    )
        .into_response())
}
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
    let (row, access, mut guard) = if let Some(actor) = who
        .as_ref()
        .filter(|actor| action.is_some() && actor.kind != "browser")
    {
        let org = a.organization_id.as_deref().ok_or(DENIED)?;
        let action = &permissions::MODERATE_COMMENTS;
        let allowed = if actor.kind == "service_account" {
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
    let (edit, delete, moderate) = if let Some(access) = &access {
        let moderate = can_moderate_comments(&a, &row, access).await?;
        let (edit, delete) = reply_rights(&item, who.as_ref(), access, moderate);
        (edit, delete, moderate)
    } else {
        (false, true, true)
    };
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
