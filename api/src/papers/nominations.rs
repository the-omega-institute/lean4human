//! Authenticated, voluntary work selection, separate from research-watch tickets.
use super::community::text_field;
use super::*;
use crate::publication_policy::paper_nominations as policy;
use axum::{body::Bytes, routing::put};
use base64::{engine::general_purpose::STANDARD, Engine};
use mongodb::bson::{spec::BinarySubtype, Binary, DateTime};

const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "nomination_conflict");
const LIMIT: ApiError = ApiError(StatusCode::TOO_MANY_REQUESTS, "nomination_limit");
const INVALID: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_nomination");
const DENIED: ApiError = ApiError(StatusCode::FORBIDDEN, "paper_participation_restricted");
const DAY: i64 = 86_400_000;
const CHUNK: usize = 192 * 1024;

// verus-boundary 41c9e2e8b1a709e47dacd4f5007e44fac2cca3af25c8e077a5a0a7eba5ad460e Registers authenticated nomination metadata, action and binary routes in Axum.
pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/api/v1/account/paper-nominations", get(list).post(create))
        .route(
            "/api/v1/account/paper-nominations/{id}",
            get(read).post(act),
        )
        .route("/api/v1/account/paper-nominations/{id}/pdf", get(pdf))
        .route(
            "/api/v1/account/paper-nominations/pdf/{requestId}",
            put(upload).layer(DefaultBodyLimit::max(12 * 1024 * 1024)),
        )
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Create {
    request_id: String,
    doi: String,
}
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Action {
    /// claim, release or submit. Reuse a claim ID for this lease only.
    action: String,
    claim_id: String,
    /// Required only for submit. The claimant's public root round.
    paper_id: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct List {
    view: Option<String>,
    before: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct Consent {
    authorized: bool,
}
#[derive(Deserialize)]
pub(super) struct Chunk {
    offset: usize,
}

// verus-boundary df495fcbbe147a211d79860ca07b22bb7ea48882193095bd6934d9a4610ebc6f Initializes the MongoDB collection and unique source, request, seat and unit indexes.
async fn records(a: &App) -> Result<&Collection<Document>> {
    a.store
        .paper_nominations
        .get_or_try_init(|| async {
            let c = a.store.durable_collection("paperNominations");
            let unique = |keys, partial| {
                IndexModel::builder()
                    .keys(keys)
                    .options(
                        IndexOptions::builder()
                            .unique(true)
                            .partial_filter_expression(partial)
                            .build(),
                    )
                    .build()
            };
            c.create_indexes([
                unique(doc! {"owner":1,"requestId":1}, None),
                unique(doc! {"source":1}, Some(doc! {"charged":true})),
                unique(doc! {"owner":1,"unit":1}, Some(doc! {"charged":true})),
                unique(doc! {"owner":1,"seat":1}, Some(doc! {"active":true})),
                IndexModel::builder()
                    .keys(doc! {"owner":1,"_id":-1})
                    .build(),
                IndexModel::builder()
                    .keys(doc! {"active":1,"_id":-1})
                    .build(),
                IndexModel::builder()
                    .keys(doc! {"active":1,"expiresAt":1})
                    .build(),
                IndexModel::builder()
                    .keys(doc! {"claimant":1,"active":1,"_id":-1})
                    .build(),
            ])
            .await?;
            Ok::<_, ApiError>(c)
        })
        .await
}

// verus-boundary ad6301e9b237e341e9af97ee4092f2a1f3e904e6ccf6f4f7d680f0e42ecf6748 Authenticates the browser or NyxID principal and encodes the issuer-bound account key.
async fn account(a: &App, h: &HeaderMap, method: Method) -> Result<String> {
    let (issuer, sub, _) = auth::paper_principal(a, h, &method, false).await?;
    Ok(account_key(&issuer, &sub))
}

// verus-boundary 16a4363274c4a5daeff1310c2022c6a0171e2c128f505f1cad91a4813f138c05 Reads verified credit and governance decisions for the authenticated participant.
async fn eligible(a: &App, key: &str) -> Result<i64> {
    let credits = community::credits(collection(a).await?, key).await?;
    if community::submission_limit(a, key, credits).await? == 0 {
        return Err(DENIED);
    }
    Ok(credits)
}

// verus-boundary f0e19a05e3705407f028c8548392c9030dfea88d621795bf456c66bcda622f0a Decodes and checks the canonical RFC 4122 UUIDv4 request representation.
fn validate_uuid(raw: &str) -> Result<()> {
    if uuid::Uuid::parse_str(raw).is_ok_and(|v| {
        v.get_version_num() == 4
            && v.get_variant() == uuid::Variant::RFC4122
            && v.to_string() == raw
    }) {
        Ok(())
    } else {
        Err(INVALID)
    }
}

// verus-boundary 772bad5b3b90009d9d59ee2e7190a4bc8c28ff072b84cb6d71bfba1887f1b4de Executes the MongoDB deadline filter and discards expired reservation bytes.
async fn expire(c: &Collection<Document>, now: DateTime) -> Result<()> {
    c.update_many(
        doc! {"active":true,"expiresAt":{"$lte":now},"claimUntil":{"$lte":now}},
        doc! {"$set":{"active":false,"charged":false},"$unset":{"bytes":1}},
    )
    .await?;
    Ok(())
}

// verus-boundary 377670bfc31e5fc0dd22334e15a619087884ff0ac0c8dd0abf156b7eb2c69094 Decodes BSON timestamps as signed milliseconds.
fn time(row: &Document, key: &str) -> Result<i64> {
    Ok(row.get_datetime(key).map_err(|_| DATA)?.timestamp_millis())
}

// verus-boundary bb147dfb70168e039913f6688718a8b3dcddce97630d3a868aee9c1c262f7646 Projects the MongoDB receipt for the authorized reader using holder and BSON timestamps.
fn item(row: &Document, key: &str, now: DateTime) -> Result<Value> {
    let owner = text_field(row, "owner")? == key;
    let until = time(row, "claimUntil")?;
    let live = row.get_bool("active").map_err(|_| DATA)?;
    let leased = policy::holder(true, until, now.timestamp_millis(), live);
    let status = if row.contains_key("paperId") {
        "submitted"
    } else if leased {
        "preparing"
    } else if live && time(row, "expiresAt")? > now.timestamp_millis() {
        "nominated"
    } else {
        "expired"
    };
    let mut v = json!({"id":id(row)?,"status":status,"createdAt":time(row,"createdAt")?/1000,"expiresAt":time(row,"expiresAt")?/1000});
    for field in ["doi", "sha256", "size", "paperId"] {
        if let Some(value) = row.get(field) {
            v[field] = json!(value);
        }
    }
    if owner {
        v["requestId"] = json!(text_field(row, "requestId")?);
    }
    if leased {
        v["claimUntil"] = json!(until / 1000);
        if row.get_str("claimant").ok() == Some(key) {
            v["claimId"] = json!(text_field(row, "claimId")?);
        }
    }
    Ok(v)
}

// verus-boundary 994652b4620858fb0028396d42f2a24a2993d33d849882ea470cfd5bbb2af22e Reads charged units and active seats and computes the caller's verified available count.
async fn quota(c: &Collection<Document>, key: &str, credits: i64) -> Result<(i64, u64)> {
    let used = c.count_documents(doc! {"owner":key,"charged":true}).await?;
    let active = c.count_documents(doc! {"owner":key,"active":true}).await?;
    Ok((
        policy::available(credits, used.try_into().map_err(|_| DATA)?),
        active,
    ))
}

#[utoipa::path(get,path="/api/v1/account/paper-nominations",operation_id="listPaperNominations",
    params(("view"=Option<String>,Query,description="open, mine or claimed"),("before"=Option<String>,Query)),
    security(("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Available nomination units, active count, items and nextCursor")))]
// verus-boundary fba6d527657326fdb89c6356fe653ee95d59fb2da35d14a649c55e205d9a5483 Applies view and cursor filters in MongoDB and renders authorized receipts with the current quota.
pub(super) async fn list(
    State(a): State<App>,
    h: HeaderMap,
    Query(q): Query<List>,
) -> Result<Json<Value>> {
    let key = account(&a, &h, Method::GET).await?;
    let c = records(&a).await?;
    let now = DateTime::now();
    expire(c, now).await?;
    let mut filter = match q.view.as_deref().unwrap_or("open") {
        "open" => {
            doc! {"owner":{"$ne":&key},"active":true,"claimUntil":{"$lte":now},"expiresAt":{"$gt":now}}
        }
        "mine" => doc! {"owner":&key},
        "claimed" => doc! {"claimant":&key,"active":true,"claimUntil":{"$gt":now}},
        _ => return Err(INVALID),
    };
    if let Some(before) = q.before {
        filter.insert("_id", doc! {"$lt":parse_id(&before)?});
    }
    let mut rows = c
        .find(filter)
        .projection(doc! {"bytes":0,"claims":0})
        .sort(doc! {"_id":-1})
        .limit(21)
        .await?;
    let mut items = Vec::new();
    while let Some(row) = rows.try_next().await? {
        items.push(visible_item(&a, &row, &key, now).await?);
    }
    let next = if items.len() > PAGE {
        items.pop();
        items.last().map(|v| &v["id"])
    } else {
        None
    };
    let (available, active) = quota(
        c,
        &key,
        community::credits(collection(&a).await?, &key).await?,
    )
    .await?;
    Ok(Json(
        json!({"available":available,"active":active,"items":items,"nextCursor":next}),
    ))
}

#[utoipa::path(get,path="/api/v1/account/paper-nominations/{id}",operation_id="readPaperNomination",params(("id"=String,Path)),
security(("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Nomination metadata and caller's own receipt")))]
// verus-boundary a615b8f4a82f02b9f5a42173b8b8ccb3f67b6c00c86085022d79bc16f745bd04 Retrieves a single receipt without PDF bytes and renders the caller's view.
pub(super) async fn read(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
) -> Result<Json<Value>> {
    let key = account(&a, &h, Method::GET).await?;
    let row = records(&a)
        .await?
        .find_one(doc! {"_id":parse_id(&raw)?})
        .projection(doc! {"bytes":0,"claims":0})
        .await?
        .ok_or(MISSING)?;
    Ok(Json(visible_item(&a, &row, &key, DateTime::now()).await?))
}

// verus-boundary 517e34cb509d21a0b8fcca26af964792e7cee82eb5b2f3691b8a7d60fdc61c23 Checks current public visibility in MongoDB before including the linked round identifier.
async fn visible_item(a: &App, row: &Document, key: &str, now: DateTime) -> Result<Value> {
    let mut result = item(row, key, now)?;
    if let Ok(raw) = row.get_str("paperId") {
        if !published(a, doc! {"_id":parse_id(raw)?}).await? {
            result["paperId"] = Value::Null;
        }
    }
    Ok(result)
}

// verus-boundary 0c99e465f3a24b453c2ef97beb5d1f66c45ad872ee0caf2325fd0c2e09c19989 Encodes the DOI work key or exact PDF digest as a MongoDB query.
fn source_filter(source: &str) -> Document {
    if let Some(sha) = source.strip_prefix("pdf:") {
        doc! {"sourceSha256":sha}
    } else {
        doc! {"workSource.id":auth::sha256(source)}
    }
}

// verus-boundary 57e6399b8d96aaf2ee4fd15bc2b4933edcc01899a5d8fae6c3a66fce90e73522 Reads the public flat inventory filter or the pinned public root aggregation.
async fn published(a: &App, identity: Document) -> Result<bool> {
    let c = collection(a).await?;
    let mut flat = corrections::public_filter(&["changes-requested"]);
    flat.extend(identity.clone());
    if c.find_one(flat).projection(doc! {"_id":1}).await?.is_some() {
        return Ok(true);
    }
    if a.paper_trees_paused {
        return Ok(false);
    }
    let mut stages = works::tree::roots(None, None, "en");
    stages.insert(0, doc! {"$match":identity});
    stages.push(doc! {"$limit":1});
    Ok(c.aggregate(stages).await?.try_next().await?.is_some())
}

// verus-boundary f8d717381bef781bbdb0058dc3a286725a8be1ef9afd837496be2a54199a1da2 Compares the persisted source key before serializing an idempotent POST response.
fn replay(row: &Document, source: &str, key: &str, now: DateTime) -> Result<Json<Value>> {
    if text_field(row, "source")? != source {
        return Err(CONFLICT);
    }
    Ok(Json(item(row, key, now)?))
}

// verus-boundary 9c30535c4209af29dfa8729217a2a9a12e6eb8a53029359f87091c5dc7eb7a5a Applies can_reserve to MongoDB seats and commits both unique constraints in one indexed insert.
async fn reserve(
    a: &App,
    key: String,
    request: String,
    source: String,
    mut row: Document,
) -> Result<Json<Value>> {
    validate_uuid(&request)?;
    let c = records(a).await?;
    let now = DateTime::now();
    let lookup = doc! {"owner":&key,"requestId":&request};
    if let Some(old) = c
        .find_one(lookup.clone())
        .projection(doc! {"bytes":0})
        .await?
    {
        return replay(&old, &source, &key, now);
    }
    let credits = eligible(a, &key).await?;
    if published(a, source_filter(&source)).await? {
        return Err(CONFLICT);
    }
    expire(c, now).await?;
    row.extend(lookup.clone());
    row.extend(doc!{"_id":ObjectId::new(),"source":&source,"createdAt":now,"expiresAt":DateTime::from_millis(now.timestamp_millis()+7*DAY),
        "claimUntil":DateTime::from_millis(0),"charged":true,"active":true});
    // Every reservation needs both a distinct earned unit and one of the three active seats.
    // Concurrent attempts for the same holes contend on the unique indexes.
    for _ in 0..3 {
        if let Some(old) = c
            .find_one(doc! {"$or":[lookup.clone(),doc!{"source":&source,"charged":true}]})
            .projection(doc! {"bytes":0})
            .await?
        {
            if old.get_str("owner").ok() != Some(&key)
                || old.get_str("requestId").ok() != Some(&request)
            {
                return Err(CONFLICT);
            }
            return replay(&old, &source, &key, now);
        }
        let mut occupied = c
            .find(doc! {"owner":&key,"charged":true})
            .projection(doc! {"unit":1,"seat":1,"active":1})
            .sort(doc! {"unit":1})
            .await?;
        let mut unit = 0i64;
        let mut used = 0i64;
        let mut seats = HashSet::new();
        while let Some(existing) = occupied.try_next().await? {
            if existing.get_i64("unit").map_err(|_| DATA)? == unit {
                unit += 1;
            }
            used += 1;
            if existing.get_bool("active").map_err(|_| DATA)? {
                seats.insert(existing.get_i32("seat").map_err(|_| DATA)?);
            }
        }
        if !policy::can_reserve(policy::available(credits, used), seats.len() as u64) {
            if let Some(old) = c
                .find_one(lookup.clone())
                .projection(doc! {"bytes":0})
                .await?
            {
                return replay(&old, &source, &key, now);
            }
            return Err(LIMIT);
        }
        row.insert("unit", unit);
        row.insert("seat", (0i32..3).find(|s| !seats.contains(s)).ok_or(LIMIT)?);
        match c.insert_one(&row).await {
            Ok(_) => return Ok(Json(item(&row, &key, now)?)),
            Err(e) if store::duplicate_key(&e) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    if let Some(old) = c.find_one(lookup).projection(doc! {"bytes":0}).await? {
        return replay(&old, &source, &key, now);
    }
    Err(LIMIT)
}

#[utoipa::path(post,path="/api/v1/account/paper-nominations",operation_id="createPaperNomination",request_body=Create,
security(("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Nomination receipt"),(status=409,description="Duplicate source or conflicting request"),(status=429,description="Insufficient nomination units or three active nominations")))]
// verus-boundary d07ad38537b244f4d975f607a86975c3a7e7fd56b8b738b15ad22fb84967acc4 Decodes the DOI with the shared identifier parser and persists a reservation.
pub(super) async fn create(
    State(a): State<App>,
    h: HeaderMap,
    Json(q): Json<Create>,
) -> Result<Json<Value>> {
    let key = account(&a, &h, Method::POST).await?;
    let doi = supplements::doi(&q.doi).ok_or(INVALID)?;
    reserve(
        &a,
        key,
        q.request_id,
        format!("doi:{doi}"),
        doc! {"doi":doi},
    )
    .await
}

#[utoipa::path(put,path="/api/v1/account/paper-nominations/pdf/{requestId}",operation_id="uploadPaperNomination",
params(("requestId"=String,Path),("authorized"=bool,Query,description="Permission to share this file with community claimants")),
request_body(content=Vec<u8>,content_type="application/pdf"),security(("BrowserSession"=[])),responses((status=200,description="Nomination receipt, maximum 12 MiB")))]
// verus-boundary 4722abd446b00870a91d6fa1c6499b7550d7c5b792cfc02822f80c686f9b8c6f Authenticates a browser transfer, runs upload and the existing PDF parser and persists the original bytes.
pub(super) async fn upload(
    State(a): State<App>,
    h: HeaderMap,
    Path(request): Path<String>,
    Query(q): Query<Consent>,
    bytes: Bytes,
) -> Result<Json<Value>> {
    if auth::proxy_request(&h) {
        return Err(DENIED);
    }
    let key = account(&a, &h, Method::PUT).await?;
    validate_uuid(&request)?;
    let pdf = h.get("content-type").and_then(|v| v.to_str().ok()) == Some("application/pdf");
    if !policy::upload(q.authorized, pdf, bytes.len()) {
        return Err(INVALID);
    }
    let (sha, bytes) = tokio::task::spawn_blocking(move || {
        let sha: String = ring::digest::digest(&ring::digest::SHA256, &bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        files::inspect(&bytes, bytes.len() as i64, &sha)?;
        Ok::<_, ApiError>((sha, bytes))
    })
    .await
    .map_err(|_| DATA)??;
    reserve(&a,key,request,format!("pdf:{sha}"),doc!{"sha256":sha,"size":bytes.len() as i64,"authorized":true,"bytes":Binary{subtype:BinarySubtype::Generic,bytes:bytes.to_vec()}}).await
}

// verus-boundary 958406d9f463da09924e4625502b91c720ed6c955881e49aa36c2397ea3fa445 Finds active matching claims in MongoDB before binding exclusions to an immutable submission.
pub(super) async fn exclude_requester(a: &App, row: &mut Document) -> Result<()> {
    let owner = text_field(row, "owner")?;
    let mut sources = vec![format!("pdf:{}", text_field(row, "sourceSha256")?)];
    if let Some(doi) = row.get_str("paperIdentity").ok().and_then(supplements::doi) {
        sources.push(format!("doi:{doi}"));
    }
    let c = a.store.durable_collection("paperNominations");
    let mut cursor=c.find(doc!{"source":{"$in":sources},"active":true,"claimant":owner,"claimUntil":{"$gt":DateTime::now()}})
        .projection(doc!{"owner":1}).await?;
    while let Some(n) = cursor.try_next().await? {
        row.get_array_mut("reviewAuthors")
            .map_err(|_| DATA)?
            .push(text_field(&n, "owner")?.into());
    }
    Ok(())
}

// verus-boundary 4e441a996727c69485fd462fe099b8ab9195d15e8b2d2ab96888a405d18d8408 Reads public evidence and applies handoff to the round, authorship and originating source.
async fn check_round(a: &App, row: &Document, key: &str, paper: &str) -> Result<()> {
    let oid = parse_id(paper)?;
    let source = text_field(row, "source")?;
    let round = collection(a)
        .await?
        .find_one(doc! {"_id":oid})
        .projection(doc! {"reviewAuthors":1,"owner":1,"sourceSha256":1,"workSource.id":1})
        .await?
        .ok_or(CONFLICT)?;
    let requester = text_field(row, "owner")?;
    let excluded = round
        .get_array("reviewAuthors")
        .map_err(|_| DATA)?
        .iter()
        .any(|v| v.as_str() == Some(requester));
    let exact = if let Some(sha) = source.strip_prefix("pdf:") {
        round.get_str("sourceSha256").ok() == Some(sha)
    } else {
        round
            .get_document("workSource")
            .and_then(|work| work.get_str("id"))
            .ok()
            == Some(auth::sha256(source).as_str())
    };
    if !policy::handoff(
        text_field(&round, "owner")? == key,
        published(a, doc! {"_id":oid}).await?,
        exact,
        excluded,
    ) {
        return Err(CONFLICT);
    }
    Ok(())
}

#[utoipa::path(post,path="/api/v1/account/paper-nominations/{id}",operation_id="actOnPaperNomination",
params(("id"=String,Path)),request_body=Action,security(("NyxIDProxy"=[]),("BrowserSession"=[])),
responses((status=200,description="Claim, release or submit receipt"),(status=409,description="Stale claim or source mismatch")))]
// verus-boundary a2e275409c97636284192bed8155781f0d9c2decfef10b0c685bf4ac06658b55 Uses holder, can_claim and check_round to perform conditional MongoDB lease transitions and recover lost replies.
pub(super) async fn act(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Json(q): Json<Action>,
) -> Result<Json<Value>> {
    let key = account(&a, &h, Method::POST).await?;
    validate_uuid(&q.claim_id)?;
    let c = records(&a).await?;
    let oid = parse_id(&raw)?;
    let row = c
        .find_one(doc! {"_id":oid})
        .projection(doc! {"bytes":0})
        .await?
        .ok_or(MISSING)?;
    let now = DateTime::now();
    let same = row.get_str("claimant").ok() == Some(&key)
        && row.get_str("claimId").ok() == Some(&q.claim_id);
    let until = time(&row, "claimUntil")?;
    let live = policy::holder(
        same,
        until,
        now.timestamp_millis(),
        row.get_bool("active").map_err(|_| DATA)?,
    );
    let mut filter = doc! {"_id":oid,"active":true};
    let change = match (q.action.as_str(), q.paper_id.as_deref()) {
        ("claim", None) => {
            eligible(&a, &key).await?;
            if live {
                return Ok(Json(item(&row, &key, now)?));
            }
            let fresh = !row
                .get_array("claims")
                .is_ok_and(|v| v.iter().any(|v| v.as_str() == Some(&q.claim_id)));
            if !policy::can_claim(
                text_field(&row, "owner")? != key,
                time(&row, "expiresAt")?,
                until,
                now.timestamp_millis(),
                fresh,
            ) {
                return Err(CONFLICT);
            }
            filter.extend(doc!{"expiresAt":{"$gt":now},"claimUntil":{"$lte":now},"claims":{"$ne":&q.claim_id}});
            doc! {"$set":{"claimant":&key,"claimId":&q.claim_id,"claimUntil":DateTime::from_millis(now.timestamp_millis()+DAY)},"$push":{"claims":&q.claim_id}}
        }
        ("release", None) => {
            if same && until == 0 {
                return Ok(Json(item(&row, &key, now)?));
            }
            if !live {
                return Err(CONFLICT);
            }
            filter.extend(doc! {"claimant":&key,"claimId":&q.claim_id,"claimUntil":{"$gt":now}});
            doc! {"$set":{"claimUntil":DateTime::from_millis(0)}}
        }
        ("submit", Some(paper)) => {
            if same && row.get_str("paperId").ok() == Some(paper) {
                return Ok(Json(item(&row, &key, now)?));
            }
            if !live {
                return Err(CONFLICT);
            }
            eligible(&a, &key).await?;
            check_round(&a, &row, &key, paper).await?;
            filter.extend(
                doc! {"claimant":&key,"claimId":&q.claim_id,"claimUntil":{"$gt":DateTime::now()}},
            );
            doc! {"$set":{"active":false,"paperId":paper},"$unset":{"bytes":1}}
        }
        _ => return Err(INVALID),
    };
    let saved = c
        .find_one_and_update(filter, change)
        .projection(doc! {"bytes":0,"claims":0})
        .return_document(ReturnDocument::After)
        .await?;
    let saved = match saved {
        Some(receipt) => receipt,
        None => {
            let mut applied = doc! {"_id":oid, "claimant":key.as_str(),"claimId":&q.claim_id};
            match q.action.as_str() {
                "claim" => {
                    applied.extend(doc! {"active":true,"claimUntil":{"$gt":DateTime::now()}})
                }
                "release" => applied.extend(doc! {"claimUntil":DateTime::from_millis(0)}),
                "submit" => applied.extend(doc! {"paperId":q.paper_id.ok_or(INVALID)?}),
                _ => return Err(INVALID),
            }
            c.find_one(applied)
                .projection(doc! {"bytes":0,"claims":0})
                .await?
                .ok_or(CONFLICT)?
        }
    };
    Ok(Json(item(&saved, &key, now)?))
}

#[utoipa::path(get,path="/api/v1/account/paper-nominations/{id}/pdf",operation_id="readPaperNominationPdf",
params(("id"=String,Path),("offset"=usize,Query)),security(("NyxIDProxy"=[]),("BrowserSession"=[])),responses((status=200,description="Base64 data and nextOffset, null on final chunk")))]
// verus-boundary a350225a4708d761879d01ed3acfc95d4fe5ddda58c991761d628245f7a7507f Reads only a current authorized lease's binary and encodes a bounded Base64 response.
pub(super) async fn pdf(
    State(a): State<App>,
    h: HeaderMap,
    Path(raw): Path<String>,
    Query(q): Query<Chunk>,
) -> Result<Json<Value>> {
    let key = account(&a, &h, Method::GET).await?;
    eligible(&a, &key).await?;
    let c = records(&a).await?;
    let row=c.find_one(doc!{"_id":parse_id(&raw)?,"active":true,"claimant":key,"claimUntil":{"$gt":DateTime::now()},"authorized":true})
        .projection(doc!{"bytes":1}).await?.ok_or(MISSING)?;
    let bytes = row.get_binary_generic("bytes").map_err(|_| MISSING)?;
    if q.offset >= bytes.len() {
        return Err(INVALID);
    }
    let end = (q.offset + CHUNK).min(bytes.len());
    Ok(Json(
        json!({"data":STANDARD.encode(&bytes[q.offset..end]),"nextOffset":(end<bytes.len()).then_some(end)}),
    ))
}
