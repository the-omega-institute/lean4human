//! Admit one immutable node to the existing Paper review pool.
use super::*;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::papers) struct Submission {
    revision: i64,
    node: String,
    /// On a newer frozen revision only, request the missing independent votes
    /// for this unchanged child by naming its last approved round.
    #[serde(rename = "supplementOf")]
    supplement_of: Option<String>,
    /// Direct current public changes-requested root round ID. Submit your own
    /// frozen root with public=true, the same source, and no supplementOf.
    supersedes: Option<String>,
    /// Consent to display this root and its descendants on the public Works page.
    #[serde(default)]
    public: bool,
    /// Standing inventory authority, if used.
    #[serde(rename = "researchConsentRevision")]
    research_consent_revision: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::papers) struct Lookup {
    revision: i64,
    node: String,
}

const WAIT: ApiError = ApiError(StatusCode::CONFLICT, "paper_child_pending");
const DEPENDENCY: ApiError = ApiError(StatusCode::CONFLICT, "paper_dependency_pending");
const NOT_FROZEN: ApiError = ApiError(StatusCode::CONFLICT, "paper_tree_not_frozen");
const DUPLICATE_RANGE: ApiError = ApiError(StatusCode::CONFLICT, "paper_range_already_submitted");
const STALE_SUPPLEMENT: ApiError = ApiError(StatusCode::CONFLICT, "paper_invalid_supplement");

// verus-boundary 947be89f7a6a6cf0a126cd31508cfbd26d0303d0fa95599fe695f19f78d4641c Joins inclusive page coordinates using the verified page_cursor and converts gaps back to JSON page pairs.
fn coverage([first, last]: [u32; 2], mut parts: Vec<[u32; 2]>) -> (Vec<[u64; 2]>, bool) {
    parts.sort_unstable();
    let mut cursor = u64::from(first);
    let mut overlap = false;
    let mut missing = vec![];
    for [a, b] in parts {
        let start = u64::from(a);
        if cursor < start {
            missing.push([cursor, start - 1]);
        }
        overlap |= start < cursor;
        cursor = workflow::page_cursor(cursor, b);
    }
    if cursor <= u64::from(last) {
        missing.push([cursor, u64::from(last)]);
    }
    (missing, overlap)
}

// verus-boundary ad6be3bcb135fb0458eea321fe4628fd1c56235ddff851aeeb8d5fb002b2d9a9 Decodes a node pin from the frozen root rather than reading the latest material.
fn digest<'a>(manifest: &'a Value, key: &str) -> Result<&'a str> {
    manifest["nodePins"][key]["reviewDigest"]
        .as_str()
        .filter(|s| sha256(s))
        .ok_or(DATA)
}

// verus-boundary 181a77cda1bc19bf1e006d8af4010b1fbd806b31a961fef3175d027222e03839 Decodes bilingual points and their per-kind evidence for the existing Paper disposition and display validators.
fn point(raw: &Value, index: usize) -> std::result::Result<Document, JsonError> {
    let path = format!("/points/{index}");
    points::validate_proposal(raw, &path)?;
    let invalid = || inventory_error(&path, "Provide a complete, version-bound point.");
    let mut converted = raw.clone();
    let fields = converted.as_object_mut().ok_or_else(invalid)?;
    let original = fields.remove("statement").ok_or_else(invalid)?;
    let statement = original["en"].as_str().ok_or_else(invalid)?;
    fields.insert("statement".into(), json!(statement));
    if raw["quote"].is_null() {
        fields.insert("quote".into(), json!(statement));
    }
    fields.insert("statements".into(), original);
    let evidence = &raw["evidence"];
    let target = match raw["disposition"].as_str() {
        Some("local") => &raw["problemId"],
        Some("derived") => &raw["derive"][0],
        Some("external") => &evidence["target"],
        _ => &Value::Null,
    };
    let mut proposal = json!({"kind":raw["disposition"],"reason":raw["reason"],"target":target,
        "leanDeclaration":evidence["leanDeclaration"],"searchEvidence":evidence["searchEvidence"],
        "publication":fields.remove("publication"),"proposal":fields.remove("proposal")});
    // An uncertain point may describe the outstanding search directly in its reason.
    if proposal["kind"] == "uncertain" && proposal["searchEvidence"].is_null() {
        proposal["searchEvidence"] = raw["reason"].clone();
    }
    let disposition: Disposition = serde_json::from_value(proposal).map_err(|_| {
        inventory_error(
            &format!("{path}/evidence"),
            "Provide evidence for this disposition.",
        )
    })?;
    disposition
        .validate()
        .map_err(|(field, hint)| inventory_error(&format!("{path}/evidence/{field}"), hint))?;
    disposition.check_display(&format!("{path}/evidence"))?;
    fields.insert("disposition".into(), json!(disposition));
    serialize_to_document(&converted).map_err(|_| invalid())
}

// verus-boundary 9691e96ed465b7a6ec3c8e9e4fabf46cbf7d499088551c56f2b7bc16f9f9da06 Encodes a stable election slot across concurrent setting changes and separates explicit supplements by predecessor.
fn decision_key(tree: &str, key: &str, digest: &str, previous: Option<&str>) -> String {
    auth::sha256(&json!(["tree-review-v2", tree, key, digest, previous]).to_string())
}

// verus-boundary 775a92835fbcbee5edf1e591215af0524176397ee5a2a018a41233f39ea23289 Reads both historical and current MongoDB receipts at the requested revision independently of mutable settings.
async fn latest(
    c: &Collection<Document>,
    owner: &str,
    tree: &str,
    node: &str,
    revision: i64,
    review: &str,
) -> Result<Option<Document>> {
    Ok(c.find_one(
        doc! {"owner":owner,"treeScope.treeId":tree,"treeScope.node":node,
        "treeScope.reviewDigest":review,"treeScope.revision":{"$lte":revision}},
    )
    .sort(doc! {"treeScope.revision":-1,"_id":-1})
    .await?)
}

// verus-boundary 50f530b3071d9a304871b34492d2da489d1675ce4d9b89f0d48c148fda53eb2f Decodes the election, protocol and outstanding findings on a persisted decision for child_approval.
fn approval(row: &Document, required: i32) -> Result<Option<bool>> {
    let decided = matches!(
        row.get_str("status").map_err(|_| DATA)?,
        "verified" | "materializing" | "completed"
    ) && row.get_str("decisionWork").ok() != Some("select")
        && community::finding_protocol(row)?;
    let clear = community::docs(row, "findings")?
        .iter()
        .all(|finding| finding.get_str("status").ok() == Some("dismissed"));
    Ok(policy::child_approval(
        decided,
        clear,
        row.get_i32("approvalThreshold").map_err(|_| DATA)?,
        row.get_i32("approvals").map_err(|_| DATA)?,
        required,
    ))
}

// verus-boundary 81dcfd08399631e5f7b63ae0d6a2b6f2e7dfe957b08c42242a0114982dd9f5d3 Encodes immutable external leaf evidence and resolved premise digests independently of the author's local tree and node names.
fn external_range(snapshot: &Value, node: &TreeNode, threshold: i32) -> Result<Option<String>> {
    let source = &snapshot["source"]["sourceSha256"];
    if !policy::external_leaf(source.is_string(), node.children.len()) {
        return Ok(None);
    }
    let mut evidence = Vec::new();
    for point in snapshot["points"].as_array().ok_or(DATA)? {
        let mut item = point.as_object().ok_or(DATA)?.clone();
        item.remove("node");
        item.remove("key");
        item.remove("cite");
        let mut premises = Vec::new();
        if let Some(edges) = item.remove("derive") {
            for target in edges.as_array().ok_or(DATA)? {
                let key = target.as_str().ok_or(DATA)?;
                premises.push(
                    snapshot["relations"]["byKey"][key]["digest"]
                        .as_str()
                        .ok_or(DATA)?,
                );
            }
        }
        evidence.push(material_digest(&json!([item, premises]).to_string()));
    }
    let material = json!([
        "external-leaf-v1",
        source,
        node.pages,
        snapshot["pins"][&node.key]["digest"],
        snapshot["contentLicense"],
        evidence,
        threshold
    ]);
    Ok(Some(material_digest(&material.to_string())))
}

enum Children {
    Ready(Vec<Document>, Vec<ObjectId>),
    Short(Value),
}

// verus-boundary 1f06f8cceb0161ae556a051e28d7db8bb33aca8fc5969a7589be8c92236e7cd4 Joins requested node pins to their latest MongoDB decisions, applying child_approval before pinning any round.
async fn approved_children(
    c: &Collection<Document>,
    owner: &str,
    tree: &str,
    children: &[String],
    snapshot: &Value,
    threshold: i32,
) -> Result<Children> {
    if children.is_empty() {
        return Ok(Children::Ready(vec![], vec![]));
    }
    let pins = children
        .iter()
        .map(|key| Ok(doc! {"treeScope.node":key,"treeScope.reviewDigest":digest(snapshot,key)?}))
        .collect::<Result<Vec<_>>>()?;
    let mut rows=c.find(doc!{"owner":owner,"treeScope.treeId":tree,"$or":pins,
        "treeScope.revision":{"$lte":snapshot["revision"].as_i64().ok_or(DATA)?}})
        .sort(doc!{"treeScope.revision":-1,"_id":-1})
        .projection(doc!{"approvalThreshold":1,"approvals":1,"status":1,"decisionWork":1,"reviewProtocol":1,
            "findings.status":1,"treeScope.node":1,"treeScope.pages":1,"treeScope.reviewDigest":1,
            "treeScope.pinnedRoundIds":1,"treeScope.revision":1,"planRoundId":1}).await?;
    let mut found = BTreeMap::new();
    while let Some(row) = rows.try_next().await? {
        let key = row
            .get_document("treeScope")
            .and_then(|s| s.get_str("node"))
            .map_err(|_| DATA)?;
        found.entry(key.to_owned()).or_insert(row);
    }
    let mut pinned = vec![];
    let mut refs = vec![];
    for key in children {
        let row = found.remove(key).ok_or(WAIT)?;
        let scope = row.get_document("treeScope").map_err(|_| DATA)?;
        let hash = digest(snapshot, key)?;
        if scope.get_str("reviewDigest").ok() != Some(hash)
            || scope.get_str("node").ok() != Some(key.as_str())
        {
            return Err(WAIT);
        }
        let id = row.get_object_id("_id").map_err(|_| DATA)?;
        if !approval(&row, threshold)?.ok_or(WAIT)? {
            return Ok(Children::Short(
                json!({"error":"paper_child_supplement_required",
                "node":key,"supplementOf":id.to_hex(),"approvals":row.get_i32("approvals").map_err(|_|DATA)?,
                "approvalThreshold":threshold,"revision":scope.get_i64("revision").map_err(|_|DATA)?}),
            ));
        }
        // Keep following the original, possibly still executing, leaf plan in
        // public work projections. Reviewers receive the actual supplement ID.
        pinned.push(row.get_object_id("planRoundId").unwrap_or(id));
        for descendant in scope.get_array("pinnedRoundIds").map_err(|_| DATA)? {
            pinned.push(descendant.as_object_id().ok_or(DATA)?);
        }
        refs.push(doc!{"roundId":id.to_hex(),"node":key,"reviewDigest":hash,"pages":scope.get("pages").ok_or(DATA)?.clone(),
            "revision":scope.get_i64("revision").map_err(|_|DATA)?});
    }
    Ok(Children::Ready(refs, pinned))
}

// verus-boundary daf986d027cc91135ce77bd97474c40f5ba5d7a2a2e306e1eeb02a8cd66e7a02 Preserves the old plan and account exclusions, referencing prior approvals without copying reports, assignments or credits.
fn inherit(row: &mut Document, prior: &Document, leaf: bool) -> Result<()> {
    let previous = prior.get_object_id("_id").map_err(|_| DATA)?;
    row.get_document_mut("treeScope")
        .map_err(|_| DATA)?
        .insert("supplementOf", previous.to_hex());
    if leaf {
        row.insert(
            "planRoundId",
            prior.get_object_id("planRoundId").unwrap_or(previous),
        );
    }
    let mut excluded = prior.get_array("reviewAuthors").map_err(|_| DATA)?.clone();
    let mut count = match prior.get("inheritedApprovals") {
        None => 0,
        Some(value) => value.as_i32().filter(|n| *n > 0).ok_or(DATA)?,
    };
    for vote in community::docs(prior, "votes")? {
        let account = vote.get_str("account").map_err(|_| DATA)?;
        if vote.get_bool("approved").map_err(|_| DATA)? {
            if excluded.iter().any(|key| key.as_str() == Some(account)) {
                return Err(DATA);
            }
            count = count.checked_add(1).ok_or(DATA)?;
        }
        excluded.push(account.into());
    }
    if count != prior.get_i32("approvals").map_err(|_| DATA)? {
        return Err(DATA);
    }
    row.insert("reviewAuthors", excluded);
    row.insert("inheritedApprovals", count);
    row.insert("approvals", count);
    Ok(())
}

// verus-boundary b16730c2ef4a66dd218da1dfdd55b7b5a04fbfd695c4aea569525bddf7d9b59d Reads the last public root of this tree and the current granted edition with its source, then pins the direct parent, work, depth and reviewer exclusions for a fresh election.
async fn bind_revision(
    c: &Collection<Document>,
    row: &mut Document,
    q: &Submission,
) -> Result<Option<(ObjectId, u64)>> {
    let scope = row.get_document("treeScope").map_err(|_| DATA)?;
    let tree = scope.get_str("treeId").map_err(|_| DATA)?;
    let owner = row.get_str("owner").map_err(|_| DATA)?;
    let prior = c.find_one(doc! {"owner":owner,"treeScope.treeId":tree,
        "treeScope.node":"root","treeScope.public":true,
        "$or":[{"submissionChannel":"proxy"},{"revisionTree":{"$type":"string"}},
               {"status":{"$in":["verified","materializing","completed"]}}],
        "status":{"$in":PUBLIC_STATES.into_iter().chain(["changes-requested"]).collect::<Vec<_>>()}})
        .sort(doc! {"treeScope.revision":-1,"_id":-1})
        .projection(doc! {"status":1,"treeScope.revision":1})
        .await?;
    let parent = match (&q.supersedes, &prior) {
        (Some(id), _) => {
            let parsed = parse_id(id).map_err(|_| STALE)?;
            if parsed.to_hex() != *id {
                return Err(STALE);
            }
            parsed
        }
        (None, Some(old)) if old.get_str("status").ok() == Some("changes-requested") => {
            old.get_object_id("_id").map_err(|_| DATA)?
        }
        _ => return Ok(None),
    };
    let follows = prior.as_ref().is_none_or(|old| {
        old.get_object_id("_id").ok() == Some(parent)
            && old
                .get_document("treeScope")
                .and_then(|s| s.get_i64("revision"))
                .is_ok_and(|r| r < q.revision)
    });
    // Read this before eligibility. A concurrent insert then either disqualifies
    // the parent or competes for the same ID. Withdrawal never deletes a round.
    let preceding = c
        .count_documents(doc! {"supersedes":parent.to_hex(),
        "revisionTree":{"$type":"string"}})
        .await?;
    let mut candidates = revision_candidates(true);
    candidates.push(doc! {"$match":{"_id":parent,"edition":{"$exists":true}}});
    let current = c
        .aggregate(candidates)
        .await?
        .try_next()
        .await?
        .ok_or(STALE)?;
    let previous = c
        .find_one(doc! {"_id":parent,"treeScope.node":"root",
        "treeScope.public":true,"status":"changes-requested"})
        .projection(
            doc! {"owner":1,"reviewAuthors":1,"supersedes":1,"paperIdentity":1,
            "treeScope.source":1,"treeScope.reviewDigest":1},
        )
        .await?
        .ok_or(STALE)?;
    let old = previous.get_document("treeScope").map_err(|_| DATA)?;
    let source = |s: &Document, key: &str| {
        s.get_document("source")
            .ok()
            .and_then(|v| v.get_str(key).ok())
            .map(str::to_owned)
    };
    if !policy::revision_material(
        current.get_str("status").ok() == Some("changes-requested"),
        row.get("paperIdentity") == previous.get("paperIdentity"),
        source(scope, "sourceUrl") == source(old, "sourceUrl"),
        source(scope, "sourceSha256") == source(old, "sourceSha256"),
        scope.get_str("reviewDigest").map_err(|_| DATA)?
            != old.get_str("reviewDigest").map_err(|_| DATA)?,
        follows,
    ) {
        return Err(STALE);
    }
    let mut authors = publication_policy::paper_version_authors(
        community::authors(c, &previous).await?,
        owner.to_owned(),
        Vec::new(),
    );
    authors.sort();
    authors.dedup();
    let depth = current.get_i64("revisionDepth").map_err(|_| DATA)?;
    row.insert(
        "revisionDepth",
        policy::next_revision(depth, depth).ok_or(DATA)?,
    );
    row.insert(
        "revisionTree",
        current.get_str("revisionTree").map_err(|_| DATA)?,
    );
    row.insert(
        "revisionWork",
        current
            .get_document("edition")
            .and_then(|e| e.get_str("workId"))
            .map_err(|_| DATA)?,
    );
    row.insert("supersedes", parent.to_hex());
    row.insert("reviewAuthors", authors);
    Ok(Some((parent, preceding)))
}

// verus-boundary a62ff2bad3967774ff28a772b2b84908fba80e37379ebf875541ac2cfc2b5a55 Checks the requested predecessor against the persisted election before returning its original private receipt.
async fn reply(a: &App, row: &Document, q: &Submission) -> Result<Response> {
    if !policy::revision_replay(
        q.supersedes.is_some(),
        q.supersedes.as_deref() == row.get_str("supersedes").ok(),
    ) {
        return Err(STALE);
    }
    Ok(submission_receipt(a, row).await?.into_response())
}

#[utoipa::path(post,path="/api/v1/account/paper-trees/{id}/reviews",operation_id="submitPaperTreeReview",request_body=Submission,
    params(("id"=String,Path)),security(("NyxIDProxy"=[]),("BrowserSession"=[])),
    responses((status=200,description="Private Paper review round, or the existing receipt for an unchanged node."),
    (status=400,description="Missing review evidence."),(status=409,description="Freeze first. Resolve missing premises, child votes or missing page ranges. For paper_child_supplement_required, freeze a newer revision and submit the named child with supplementOf set to the returned round ID. For paper_range_already_submitted, keep the original node key for that material and range. For paper_review_changed, check your receipt and the current public predecessor before resubmitting."),
    (status=429,description="The ordinary pending Paper limit also applies to tree nodes.")))]
// verus-boundary 1b5e6fd0919cea468d9b95cfbb10e69f35f896e6cd9cc0d7226eab9d934a6cd1 Authenticates the owner, pins the citation format in the round, and admits a valid node through the existing frozen revision and receipt checks.
pub(in crate::papers) async fn submit_node(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(q): Json<Submission>,
) -> Result<Response> {
    let (issuer, subject, attribution) =
        auth::paper_principal(&a, &h, &Method::POST, false).await?;
    let owner = account_key(&issuer, &subject);
    let tree = parse_id(&id)?.to_hex();
    let snapshot = review_material(&a, &owner, &tree, q.revision, &q.node).await?;
    let nodes: Vec<TreeNode> =
        serde_json::from_value(snapshot["nodes"].clone()).map_err(|_| DATA)?;
    let node = nodes.iter().find(|n| n.key == q.node).ok_or(MISSING)?;
    let raw = snapshot["points"].as_array().ok_or(DATA)?;
    let root = node.key == "root";
    let revision_request = policy::revision_request(root, q.public, q.supplement_of.is_some());
    if q.supersedes.is_some() && !revision_request {
        return Err(STALE);
    }
    if !workflow::node_submission(
        snapshot["frozen"] == true,
        q.public,
        root,
        node.children.is_empty(),
        !raw.is_empty(),
    ) {
        return Err(NOT_FROZEN);
    }
    let license = workflow::confirmed_content_license(snapshot["contentLicense"].as_str())
        .ok_or(LICENSE_REQUIRED)?;
    let external = &snapshot["source"];
    let text = snapshot["material"]["text"].as_str();
    if !policy::has_material(
        text.is_some_and(|s| checked_text(s, 1024 * 1024)),
        external.is_object(),
        !raw.is_empty(),
        !node.children.is_empty(),
    ) {
        return Ok(
            inventory_error("/node", "No reviewable material in this node.").into_response(),
        );
    }
    let review = digest(&snapshot, &q.node)?;
    let c = collection(&a).await?;
    let prior = latest(c, &owner, &tree, &q.node, q.revision, review).await?;
    if let Some(old) = &prior {
        let scope = old.get_document("treeScope").map_err(|_| DATA)?;
        if q.supplement_of.is_none()
            || q.supplement_of.as_deref() == scope.get_str("supplementOf").ok()
        {
            return reply(&a, old, &q).await;
        }
    }
    let (threshold, quota) = settings::submission_settings(&a).await?;
    let initial = revisions::new_review(threshold).ok_or(DATA)?;
    if let Some(previous) = &q.supplement_of {
        let old = prior.as_ref().ok_or(STALE_SUPPLEMENT)?;
        if !policy::supplement(
            root,
            old.get_object_id("_id").map_err(|_| DATA)?.to_hex() == *previous,
            old.get_document("treeScope")
                .and_then(|v| v.get_i64("revision"))
                .map_err(|_| DATA)?,
            q.revision,
            approval(old, threshold)?,
        ) {
            return Err(STALE_SUPPLEMENT);
        }
    }
    let key = decision_key(&tree, &q.node, review, q.supplement_of.as_deref());
    let lookup =
        doc! {"owner":&owner,"inventoryKey":&key, "treeScope.revision":{"$lte":q.revision}};
    let mut points = vec![];
    for (i, p) in raw.iter().enumerate() {
        let k = p["key"].as_str().ok_or(DATA)?;
        if snapshot["relations"]["byKey"][k]["pending"] != false {
            return Err(DEPENDENCY);
        }
        match point(p, i) {
            Ok(converted) => points.push(converted),
            Err(e) => return Ok(e.into_response()),
        }
    }
    let (refs, pinned) = match approved_children(
        c,
        &owner,
        &tree,
        &node.children,
        &snapshot,
        initial.threshold,
    )
    .await?
    {
        Children::Ready(refs, pinned) => (refs, pinned),
        Children::Short(details) => {
            return Ok((StatusCode::CONFLICT, Json(details)).into_response())
        }
    };
    let range = external_range(&snapshot, node, initial.threshold)?;
    if let Some(hash) = &range {
        // Existing receipts predate treeRange. They remain readable under the original key.
        let prior = doc! {"owner":&owner,"inventoryKey":{"$ne":&key},"$or":[
            {"treeRange":hash},
            {"treeRange":{"$exists":false},"treeScope.reviewDigest":review,
             "treeScope.children":{"$size":0},"approvalThreshold":initial.threshold}
        ]};
        if c.find_one(prior)
            .projection(doc! {"_id":1})
            .await?
            .is_some()
        {
            return Err(DUPLICATE_RANGE);
        }
    }
    let mut overlap = false;
    if let Some(span) = node.pages.filter(|_| !node.children.is_empty()) {
        let ranges = nodes
            .iter()
            .filter(|n| node.children.contains(&n.key))
            .filter_map(|n| n.pages)
            .collect();
        let (missing, duplicate) = coverage(span, ranges);
        if !missing.is_empty() {
            return Ok((
                StatusCode::CONFLICT,
                Json(json!({"error":"paper_coverage_gap","missing":missing})),
            )
                .into_response());
        }
        overlap = duplicate;
    }
    let mut scope=serialize_to_document(&json!({"treeId":tree,"node":q.node,"revision":q.revision,
        "reviewDigest":review,"pages":node.pages,"public":q.public,"author":snapshot["author"],"origin":snapshot["origin"],
        "source":external,"overlap":overlap})).map_err(|_|DATA)?;
    if let Some(text) = text {
        scope.insert("text", text);
    }
    scope.insert("children", refs);
    scope.insert("pinnedRoundIds", pinned);
    let body_digest = text.map(material_digest);
    let source_digest = external["sourceSha256"]
        .as_str()
        .or(body_digest.as_deref())
        .unwrap_or(review);
    let mut row = doc! {"_id":ObjectId::new(),"owner":&owner,"submissionChannel":attribution,"inventoryKey":&key,
    "decisionSlot":&key,"decisionWork":"admit","approvalThreshold":initial.threshold,"reviewProtocol":FINDINGS_PROTOCOL,
    "status":"pending","active":false,"pointCount":points.len() as i32,"points":points,"contentLicense":license,
    "votes":[],"credits":[],"findings":[],"reviewAuthors":[&owner],"approvals":initial.approvals,
    "objections":initial.objections,"treeScope":scope,"sourceSha256":source_digest,"title":&node.title};
    row.insert("treeReaderCitation", true);
    if let Some(old) = prior {
        inherit(&mut row, &old, node.children.is_empty())?;
    }
    if let Some(hash) = &range {
        row.insert("treeRange", hash);
    }
    if let Some(url) = external["sourceUrl"].as_str() {
        row.insert("sourceUrl", url);
    }
    if let Some(identity) = snapshot["paperIdentity"].as_str() {
        row.insert("paperIdentity", identity);
    }
    let predecessor = if revision_request {
        match bind_revision(c, &mut row, &q).await {
            Ok(value) => value,
            Err(error) => {
                // A retry may race its first successful insert and see a stale parent.
                if let Some(old) = c.find_one(lookup.clone()).await? {
                    return reply(&a, &old, &q).await;
                }
                return Err(error);
            }
        }
    } else {
        None
    };
    row.insert("workSource", work_sources::round(&row));
    nominations::exclude_requester(&a, &mut row).await?;
    inventory_view(&row, MaterialUse::Submit)?;
    let points = community::credits(&a, &owner).await?;
    let limit = community::submission_limit(&a, &owner, points, quota).await?;
    if limit == 0 {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "paper_participation_restricted",
        ));
    }
    if decision::winner(&a, &key).await?.is_some() {
        let existing = c.find_one(lookup).await?.ok_or(STALE)?;
        return reply(&a, &existing, &q).await;
    }
    crate::research_consent::inventory_basis(&a, &owner, q.research_consent_revision, &mut row)
        .await?;
    if let Some((parent, preceding)) = predecessor {
        row.insert("_id", decision::revision_id(&a, parent, preceding).await?);
    }
    if insert_pending(c, &owner, limit, &mut row).await? {
        return reply(&a, &row, &q).await;
    }
    if let Some(old) = c.find_one(lookup).await? {
        return reply(&a, &old, &q).await;
    }
    if let Some(hash) = &range {
        if let Some(existing) = c.find_one(doc! {"owner":&owner,"treeRange":hash}).await? {
            if existing.get_str("inventoryKey").ok() == Some(key.as_str())
                && existing
                    .get_document("treeScope")
                    .and_then(|s| s.get_i64("revision"))
                    .is_ok_and(|r| r <= q.revision)
            {
                return reply(&a, &existing, &q).await;
            }
            return Err(DUPLICATE_RANGE);
        }
    }
    if predecessor.is_some()
        && c.find_one(doc! {"_id":row.get_object_id("_id").map_err(|_|DATA)?})
            .projection(doc! {"_id":1})
            .await?
            .is_some()
    {
        return Err(STALE);
    }
    Err(ApiError(
        StatusCode::TOO_MANY_REQUESTS,
        "paper_pending_limit",
    ))
}

#[utoipa::path(get,path="/api/v1/account/paper-trees/{id}/reviews",operation_id="readPaperTreeReview",
    params(("id"=String,Path),("revision"=i64,Query),("node"=String,Query)),security(("NyxIDProxy"=[]),("BrowserSession"=[])),
    responses((status=200,description="Owner-only round for these pinned materials."),(status=404,description="Not submitted or not accessible.")))]
// verus-boundary 654e4ddebaa077968b916636e59f2c8a0547c5abb1af7f52837d420075000f9f Resolves the author's frozen content key and reads that exact node receipt, including an unchanged node shared with a prior root version.
pub(in crate::papers) async fn receipt(
    State(a): State<App>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Lookup>,
) -> Result<Response> {
    let (issuer, subject, _) = auth::paper_principal(&a, &h, &Method::GET, false).await?;
    let owner = account_key(&issuer, &subject);
    let tree = parse_id(&id)?.to_hex();
    let snapshot = at_revision(&a, &owner, &tree, q.revision, &q.node).await?;
    let review = digest(&snapshot, &q.node);
    if !policy::receipt(snapshot["frozen"].as_bool().ok_or(DATA)?, review.is_ok()).ok_or(DATA)? {
        return Err(MISSING);
    }
    let row = latest(
        collection(&a).await?,
        &owner,
        &tree,
        &q.node,
        q.revision,
        review?,
    )
    .await?
    .ok_or(MISSING)?;
    Ok(Json(view(&row)?).into_response())
}

#[utoipa::path(post,path="/api/v1/account/paper-trees/{id}/reviews/{paper_id}/unpublish",operation_id="unpublishPaperTreeReview",
    params(("id"=String,Path),("paper_id"=String,Path)),security(("NyxIDProxy"=[]),("BrowserSession"=[])),
    responses((status=200,description="Public consent revoked. Replaying a submission never restores consent."),(status=404,description="Unknown or inaccessible root.")))]
// verus-boundary 8d670f6f902a866566b31218522859300335ddde28882ca3ddc1f4d006ac6a73 Revokes root consent in MongoDB and reconciles files tied to that exact root version.
pub(in crate::papers) async fn unpublish(
    State(a): State<App>,
    h: HeaderMap,
    Path((id, round)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let (issuer, subject, _) = auth::paper_principal(&a, &h, &Method::POST, false).await?;
    let row = collection(&a)
        .await?
        .find_one_and_update(
            doc! {"owner":account_key(&issuer,&subject),"_id":parse_id(&round)?,
            "treeScope.treeId":parse_id(&id)?.to_hex(),"treeScope.node":"root"},
            doc! {"$set":{"treeScope.public":false}},
        )
        .return_document(ReturnDocument::After)
        .await?
        .ok_or(MISSING)?;
    let revision = row
        .get_document("treeScope")
        .and_then(|scope| scope.get_i64("revision"))
        .map_err(|_| DATA)?;
    crate::papers::files::revoke(&a, &account_key(&issuer, &subject), &id, revision).await?;
    Ok(Json(view(&row)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_threshold_cannot_elect_an_unfinished_or_disputed_child() {
        let mut old = doc! {"approvalThreshold":3,"approvals":3,"status":"completed",
        "reviewProtocol":FINDINGS_PROTOCOL,"findings":[{"status":"dismissed"}]};
        assert_eq!(approval(&old, 2).unwrap(), Some(true));
        assert_eq!(approval(&old, 4).unwrap(), Some(false));
        for (field, value) in [
            ("status", "pending"),
            ("status", "changes-requested"),
            ("decisionWork", "select"),
        ] {
            let mut blocked = old.clone();
            blocked.insert(field, value);
            assert_eq!(approval(&blocked, 2).unwrap(), None);
        }
        for state in ["pending", "confirmed"] {
            old.insert("findings", vec![doc! {"status":state}]);
            assert_eq!(approval(&old, 2).unwrap(), None);
        }
        old.remove("findings");
        old.insert("approvals", 2);
        assert_eq!(approval(&old, 2).unwrap(), None);
    }

    #[test]
    fn a_supplement_preserves_the_original_plan_and_rejects_duplicate_votes() {
        let plan = ObjectId::new();
        let mut old = doc! {"_id":plan,"approvals":2,"reviewAuthors":["author"],
        "votes":[{"account":"reader-1","approved":true},{"account":"reader-2","approved":true}]};
        let mut next = doc! {"_id":ObjectId::new(),"treeScope":{}};
        inherit(&mut next, &old, true).unwrap();
        assert_eq!(next.get_object_id("planRoundId").unwrap(), plan);
        assert_eq!(next.get_i32("approvals").unwrap(), 2);
        assert!(!next.contains_key("votes"));
        next.insert("votes", vec![doc! {"account":"reader-3","approved":true}]);
        next.insert("approvals", 3);
        let mut final_row = doc! {"treeScope":{}};
        inherit(&mut final_row, &next, true).unwrap();
        assert_eq!(final_row.get_object_id("planRoundId").unwrap(), plan);
        old.insert("reviewAuthors", vec!["author", "reader-1"]);
        assert!(inherit(&mut final_row, &old, true).is_err());
    }
    #[test]
    fn external_scope_ignores_aliases_but_preserves_evidence_and_approval_rules() {
        let mut node = TreeNode {
            key: "leaf".into(),
            title: "Section".into(),
            children: vec![],
            pages: Some([2, 6]),
        };
        let mut snapshot = json!({
            "source":{"sourceSha256":"a".repeat(64)},
            "pins":{"leaf":{"digest":"text"}},
            "points":[{"node":"leaf","key":"result","locator":"Theorem 1","derive":["premise"]}],
            "relations":{"byKey":{"premise":{"digest":"original"}}}
        });
        let key = external_range(&snapshot, &node, 3).unwrap();
        assert!(key.is_some());
        snapshot["points"][0]["node"] = json!("other");
        snapshot["points"][0]["key"] = json!("renamed");
        snapshot["points"][0]["cite"] = json!(["bibliography"]);
        assert_eq!(external_range(&snapshot, &node, 3).unwrap(), key);
        assert_ne!(external_range(&snapshot, &node, 4).unwrap(), key);
        snapshot["relations"]["byKey"]["premise"]["digest"] = json!("revised");
        assert_ne!(external_range(&snapshot, &node, 3).unwrap(), key);
        snapshot["relations"]["byKey"]["premise"]["digest"] = json!("original");
        snapshot["pins"]["leaf"]["digest"] = json!("amended");
        assert_ne!(external_range(&snapshot, &node, 3).unwrap(), key);
        node.children.push("child".into());
        assert_eq!(external_range(&snapshot, &node, 3).unwrap(), None);
        node.children.clear();
        snapshot["source"] = Value::Null;
        assert_eq!(external_range(&snapshot, &node, 3).unwrap(), None);
    }

    #[test]
    fn child_votes_cannot_fill_gaps_or_hide_overlaps() {
        assert_eq!(
            coverage([1, 100], vec![[51, 100], [1, 40]]),
            (vec![[41, 50]], false)
        );
        assert_eq!(
            coverage([1, 100], vec![[1, 100], [1, 1], [50, 80]]),
            (vec![], true)
        );
        assert_eq!(
            coverage([1, 100], vec![[4, 10], [11, 95]]),
            (vec![[1, 3], [96, 100]], false)
        );
        assert_eq!(
            coverage([1, u32::MAX], vec![[1, u32::MAX]]),
            (vec![], false)
        );
        assert_eq!(coverage([1, 2], vec![]), (vec![[1, 2]], false));
    }
    #[test]
    fn freeze_and_explicit_overlap_evidence_gate_independent_votes() {
        assert!(!workflow::node_submission(false, false, true, true, false));
        assert!(!workflow::node_submission(true, true, false, true, true));
        assert!(!workflow::node_submission(true, false, true, false, true));
        assert!(workflow::node_submission(true, false, false, true, true));
        assert!(workflow::node_submission(true, true, true, false, false));
        assert!(!workflow::node_report(false, true, false, true));
        assert!(!workflow::node_report(true, true, true, false));
        assert!(workflow::node_report(true, true, true, true));
        assert!(workflow::node_report(true, false, true, false));
    }
}
