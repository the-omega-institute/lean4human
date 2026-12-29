//! Public Work editions are explicit grants on a reviewed tree root. The
//! directory, detail and receipts all use the same live grant and pins.
use super::*;
use crate::papers::tree as manuscript;
use crate::publication_policy::work_tree as policy;

// verus-boundary 9919681cf1ece0091cc05f1d576d0d51d42cd00b2ffe93df47441cc9f44947f5 Encodes the shared MongoDB root consent and pinned-round join for the caller's chapter projection.
pub(super) fn granted_roots(
    work: Option<&str>,
    edition: Option<(&str, i64)>,
    chapter: Document,
    extra: Document,
) -> Vec<Document> {
    let visible = doc! {
        "contentLicense":"CC-BY-4.0", "treeScope.node":{"$type":"string"},
        "$or":[{"status":{"$in":PUBLIC_STATES.to_vec()}},{"status":"changes-requested","decisionSlot":{"$type":"string"}}]
    };
    let mut filter = visible.clone();
    filter.extend(doc! {"treeScope.node":"root","treeScope.public":true,"treeScope.pinnedRoundIds":{"$type":"array"}});
    // Legacy browser roots become visible after approval. Only an explicitly
    // public revision carries the server-derived lineage before approval.
    filter.insert(
        "$and",
        vec![doc! {"$or":[
            {"submissionChannel":"proxy"},
            {"submissionChannel":"browser","revisionTree":{"$type":"string"},"supersedes":{"$type":"string"}},
            {"status":{"$in":["verified","materializing","completed"]}}
        ]}],
    );
    if let Some(id) = work {
        filter.insert("workSource.id", id);
    }
    if let Some((id, revision)) = edition {
        filter.extend(doc! {"treeScope.treeId":id, "treeScope.revision":revision});
    }
    let mut root = doc! {"owner":1, "workSource":1,"status":1,"treeId":"$treeScope.treeId","revision":"$treeScope.revision",
    "pins":{"$concatArrays":[["$_id"],"$treeScope.pinnedRoundIds"]}};
    root.extend(extra);
    if edition.is_some() {
        root.insert("parentId",doc!{"$convert":{"input":"$supersedes","to":"objectId","onError":Bson::Null,"onNull":Bson::Null}});
        root.insert(
            "revisionLocations",
            doc! {"$cond":[{"$eq":["$status","changes-requested"]},
            {"$map":{"input":{"$filter":{"input":{"$ifNull":["$findings",[]]},"as":"f",
                "cond":{"$eq":["$$f.status","confirmed"]}}},"as":"f","in":"$$f.locator"}},
            "$$REMOVE"]},
        );
    }
    vec![
        doc! {"$match":filter},
        doc! {"$project":root},
        doc! {"$lookup":{"from":"papers","localField":"pins","foreignField":"_id",
        "pipeline":[{"$match":visible},{"$project":chapter}],"as":"chapters"}},
        doc! {"$match":{"$expr":{"$eq":[{"$size":"$pins"},{"$size":"$chapters"}]}}},
    ]
}

// verus-boundary 99f6cc77ba0ac7da2acbb7ffd3f9b6688bd6ddc5d5274e15db536d0b1aa4ac24 Projects the visible root's reading coordinates and lineage without loading chapter contents or problem reports.
fn progress_rows(mut extra: Document) -> Vec<Document> {
    extra.extend(doc! {
        "revisionTree":{"$ifNull":["$revisionTree","$treeScope.treeId"]},
        "revisionDepth":{"$ifNull":["$revisionDepth",0_i64]}
    });
    let mut stages = granted_roots(None, None, doc! {"_id":1}, extra);
    stages.push(doc! {"$project":{"status":1,"title":"$workSource.title",
    "revisionTree":1,"revisionDepth":1,"confirmed":1,
    "edition":{"workId":"$workSource.id","treeId":"$treeId","revision":"$revision"}}});
    stages
}

// verus-boundary 626de7c9ea82f29cb56f9b9dcf628d34a49c6f9b7c6d8fc67f9747156d7f6dff Encode one MongoDB stream of public flat rounds and explicitly granted roots shared by all list and revision readers.
pub(in crate::papers) fn catalogue_rows(
    trees: bool,
    selected: Document,
    extra: Document,
) -> Vec<Document> {
    let mut filter = corrections::public_filter(&["changes-requested"]);
    filter.extend(selected.clone());
    let mut fields = doc! {"sourceSha256":1,"status":1,"title":1,"owner":1,"pointCount":1,
    "sourceUrl":1,"paperIdentity":1,"decisionSlot":1,"supersedes":1,"addressedComments":1,
    "planResults.kind":1};
    fields.extend(extra.clone());
    let mut stages = vec![doc! {"$match":filter}, doc! {"$project":fields}];
    if trees {
        let mut roots = progress_rows(extra);
        if !selected.is_empty() {
            roots.insert(0, doc! {"$match":selected});
        }
        stages.push(doc! {"$unionWith":{"coll":"papers","pipeline":roots}});
    }
    stages
}

// Group before a page cursor or round lookup so old rounds cannot reappear.
// Flat plans compete by original digest. Each tree successor may restart at
// revision 1, so generation takes precedence over frozen revision and ID.
// verus-boundary 088624a44669d1ee819be5f6d9afc309a87f76b289857fc211ec66df0aa5c4ef Encode the MongoDB grouping and busy-edition exclusion shared by all revision consumers.
pub(in crate::papers) fn current_revisions() -> Vec<Document> {
    vec![
        doc! {"$match":{"$or":[{"revisionTree":{"$type":"string"}},
        {"sourceSha256":{"$type":"string"},"decisionSlot":{"$type":"string"}}]}},
        doc! {"$group":{"_id":{"tree":"$revisionTree","source":"$sourceSha256"},
        "latest":{"$top":{"sortBy":{"revisionDepth":-1,"edition.revision":-1,"_id":-1},"output":"$$ROOT"}},
        "busy":{"$max":{"$and":[{"$ne":[{"$type":"$sourceSha256"},"missing"]},
            {"$ne":["$status","changes-requested"]}]}}}},
        doc! {"$match":{"busy":false,"latest.status":"changes-requested"}},
        doc! {"$replaceWith":"$latest"},
    ]
}

// verus-boundary 6bdfd30b96813c5eef5da3221090943ea4f47e94681c58f6062a2a16d4c9d77e Add MongoDB confirmed-finding counts to current public revision candidates for research_snapshot.
pub(crate) fn revision_candidates(trees: bool) -> Vec<Document> {
    let extra = doc! {"confirmed":{"$size":{"$filter":{"input":{"$ifNull":["$findings",[]]},
    "as":"f","cond":{"$eq":["$$f.status","confirmed"]}}}}};
    let mut stages = catalogue_rows(trees, doc! {}, extra);
    stages.extend(current_revisions());
    stages
}

// verus-boundary 79b5db6d0003817a95d38f1d669f2b6fc21c66d81fb6a0bfe90d664b02508a15 Joins the visible chapters' public execution receipts to ready problem titles and statuses in MongoDB.
pub(in crate::papers) fn roots(
    work: Option<&str>,
    edition: Option<(&str, i64)>,
    locale: &str,
) -> Vec<Document> {
    let chapter = doc! {"_id":0,"node":"$treeScope.node","digest":"$treeScope.reviewDigest","status":1,
        "roundId":{"$toString":"$_id"},
        "receipts":{"$map":{"input":{"$filter":{"input":{"$ifNull":["$planResults",[]]},"as":"result",
            "cond":{"$in":["$$result.kind",["local","create"]]}}},"as":"r",
            "in":{"problemId":"$$r.problemId","locator":"$$r.locator"}}}
    };
    let mut stages = granted_roots(work, edition, chapter, doc! {});
    if edition.is_some() {
        // Resolve the direct predecessor under its own grant and every pin.
        // The stored parent ID alone cannot authorize a link after withdrawal.
        let previous = progress_rows(doc! {});
        stages.extend([
            doc! {"$lookup":{"from":"papers","localField":"parentId","foreignField":"_id",
            "pipeline":previous,"as":"previous"}},
            doc! {"$set":{"supersedes":{"$cond":[{"$gt":[{"$size":"$previous"},0]},
            {"$toString":"$parentId"},"$$REMOVE"]},
            "previousEdition":{"$first":"$previous.edition"}}},
        ]);
    }
    stages.push(doc! {"$lookup":{"from":"proofProblems","localField":"chapters.receipts.problemId","foreignField":"problemId",
        "pipeline":[{"$match":problems::ready()},{"$project":{"_id":0,"problemId":1,"title":problems::translated(locale,"title","$title"),
            "status":{"$ifNull":["$publicEvidence.status","unknown"]}}}],"as":"ready"}});
    stages
}

// verus-boundary 94b4521769aa8cbe6f21b173c02d17c68d6b61613e9c35055e0227fe2ea9c606 Converts consenting root editions and their ready receipts to the existing work entity grouping keys.
pub(super) fn entries(locale: &str, work: Option<&str>) -> Vec<Document> {
    let mut stages = roots(work, None, locale);
    stages.extend([
        doc! {"$project":{"work":"$workSource.id","confirmed":"$workSource.confirmed","url":"$workSource.url",
            "citationKey":"$workSource.citationKey","label":"$workSource.title","treeId":1,"revision":1,
            "entries":{"$concatArrays":[[{"kind":"edition","key":{"$toString":"$_id"},"status":"$status","title":"$workSource.title"}],
                {"$map":{"input":"$ready","as":"p","in":{"kind":"problem","key":"$$p.problemId","status":"$$p.status","title":"$$p.title"}}}]}}},
        doc! {"$unwind":"$entries"},
        doc! {"$project":{"_id":0,"work":1,"confirmed":1,"url":1,"citationKey":1,"label":1,"treeId":1,"revision":1,"added":{"$toDate":"$_id"},
            "kind":"$entries.kind","key":"$entries.key","title":"$entries.title","status":"$entries.status","charted":{"$literal":false}}},
    ]);
    stages
}

// verus-boundary 72a6b97a7c564c6265137feb2dada6aaf1c16aaf0f0c4f320e72aab58faa9a0a Decodes inclusive page coordinates, sorts ranges and folds unseen suffixes from the verified uncovered policy into coverage and gaps.
fn coverage(scope: Option<[u32; 2]>, mut spans: Vec<[u32; 2]>) -> Result<Value> {
    spans.sort_unstable();
    let mut cursor = scope.map_or(1, |[first, _]| u64::from(first));
    let mut checked = 0;
    let mut missing = Vec::new();
    for [first, last] in spans {
        if scope.is_some_and(|[a, b]| first < a || last > b) || first == 0 || last < first {
            return Err(DATA);
        }
        if let Some((start, end)) = policy::uncovered(first, last, cursor) {
            if scope.is_some() && start > cursor {
                missing.push([cursor, start - 1]);
            }
            checked += end - start;
            cursor = end;
        }
    }
    let total = if let Some([first, last]) = scope {
        if first == 0 || last < first {
            return Err(DATA);
        }
        if cursor <= u64::from(last) {
            missing.push([cursor, u64::from(last)]);
        }
        Some(u64::from(last) - u64::from(first) + 1)
    } else {
        None
    };
    Ok(json!({"checked":checked,"total":total,"missing":missing}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::papers) struct Selection {
    locale: Option<String>,
    node: Option<String>,
    point: Option<String>,
    after: Option<usize>,
    disposition: Option<String>,
    pending: Option<bool>,
}

// verus-boundary db7aac8466117c3518347eb1ecef614f39fcd46d79c683ab66d270da476696b8 Encodes the selected edition, authorized revision locations, point columns, proof outcomes and review status of its pinned nodes.
fn render(root: &Value, view: &Value, node: &str, query: &Selection) -> Result<Value> {
    let chapters: BTreeMap<_, _> = root["chapters"]
        .as_array()
        .ok_or(DATA)?
        .iter()
        .map(|r| Ok((r["node"].as_str().ok_or(DATA)?, r)))
        .collect::<Result<_>>()?;
    let mut ready = BTreeMap::new();
    let mut counts = json!({"proved":0,"unproved":0,"disproved":0,"unknown":0});
    for problem in root["ready"].as_array().ok_or(DATA)? {
        let id = problem["problemId"].as_str().ok_or(DATA)?;
        let status = problem["status"]
            .as_str()
            .filter(|s| matches!(*s, "proved" | "unproved" | "disproved"))
            .unwrap_or("unknown");
        if ready.insert(id, status).is_none() {
            counts[status] = json!(counts[status].as_u64().ok_or(DATA)? + 1);
        }
    }
    let mut nodes = Vec::new();
    let mut scope = None;
    let mut spans = Vec::new();
    let (mut verified, mut total) = (0u64, 0u64);
    for item in view["nodes"].as_array().ok_or(DATA)? {
        let key = item["key"].as_str().ok_or(DATA)?;
        let round = chapters.get(key).ok_or(MISSING)?;
        let status = round["status"].as_str().ok_or(DATA)?;
        let digest = view["nodePins"][key]["reviewDigest"].as_str().ok_or(DATA)?;
        let same = round["digest"] == digest;
        if !same {
            return Err(MISSING);
        }
        let approved = policy::approved(
            same,
            status == "verified",
            status == "materializing",
            status == "completed",
        );
        let pages: Option<[u32; 2]> =
            serde_json::from_value(item["pages"].clone()).map_err(|_| DATA)?;
        if key == "root" {
            scope = pages;
        }
        let count = view["pointPins"][key]["count"].as_u64().unwrap_or(0);
        if item["children"].as_array().ok_or(DATA)?.is_empty() {
            total += count;
            if approved {
                verified += count;
                if let Some(range) = pages {
                    spans.push(range);
                }
            }
        }
        nodes.push(json!({"key":key,"title":item["title"],"pages":pages,"children":item["children"],"status":status,
            "pointCount":count,"roundId":round["roundId"],"revision":view["nodePins"][key]["revision"]}));
    }
    let chapter = chapters.get(node).ok_or(MISSING)?;
    let points: Vec<_> = view["points"]
        .as_array()
        .ok_or(DATA)?
        .iter()
        .filter(|p| {
            query
                .disposition
                .as_deref()
                .is_none_or(|kind| p["disposition"] == kind)
        })
        .filter(|p| {
            query.pending.is_none_or(|pending| {
                p["key"]
                    .as_str()
                    .is_some_and(|key| view["relations"]["byKey"][key]["pending"] == pending)
            })
        })
        .collect();
    let start = if let Some(target) = query.point.as_deref() {
        points
            .iter()
            .position(|p| p["key"] == target)
            .ok_or(MISSING)?
            / PAGE
            * PAGE
    } else {
        query.after.unwrap_or(0)
    };
    if start > points.len() {
        return Err(BAD);
    }
    let mut page = Vec::new();
    for p in points.iter().skip(start).take(PAGE) {
        let key = p["key"].as_str().ok_or(DATA)?;
        let edges = &view["relations"]["byKey"][key];
        let mut public = json!({"node":node});
        for field in [
            "key",
            "locator",
            "statement",
            "form",
            "assumptions",
            "reason",
            "disposition",
        ] {
            if !p[field].is_null() {
                public[field] = p[field].clone();
            }
        }
        for field in ["derive", "cite", "usedBy", "citedBy"] {
            let visible: Vec<_> = edges[field]
                .as_array()
                .ok_or(DATA)?
                .iter()
                .filter_map(Value::as_str)
                .filter(|target| {
                    if target.contains(':') {
                        return view["relations"]["byKey"].get(*target).is_some();
                    }
                    view["relations"]["byKey"][*target]["node"]
                        .as_str()
                        .is_some_and(|key| chapters.contains_key(key))
                })
                .collect();
            public[field] = json!(visible);
        }
        public["pending"] = edges.get("pending").ok_or(DATA)?.clone();
        if p["disposition"] == "external" {
            public["evidence"] = json!({"target":p["evidence"]["target"],"leanDeclaration":p["evidence"]["leanDeclaration"]});
        }
        let receipt = chapter["receipts"]
            .as_array()
            .ok_or(DATA)?
            .iter()
            .find(|r| r["locator"] == p["locator"]);
        if let Some(id) = receipt.and_then(|r| r["problemId"].as_str()) {
            if let Some(status) = ready.get(id) {
                public["problemId"] = json!(id);
                public["problemStatus"] = json!(status);
            }
        }
        page.push(public);
    }
    let next = (start + page.len() < points.len()).then_some(start + page.len());
    let mut output = json!({"treeId":view["treeId"],"revision":view["revision"],"rootStatus":root["status"],
        "nodes":nodes,"node":node,"points":page,"nextCursor":next,
        "metrics":{"coverage":coverage(scope,spans)?,"points":{"verified":verified,"total":total},"problems":counts}});
    if let Some(text) = view["material"]["text"].as_str() {
        output["text"] = json!(text);
    }
    if let Some(locations) = root.get("revisionLocations") {
        output["revisionLocations"] = locations.clone();
    }
    if let (Some(parent), Some(edition)) = (root.get("supersedes"), root.get("previousEdition")) {
        output["supersedes"] = parent.clone();
        output["previousEdition"] = edition.clone();
    }
    if let Some(identity) = view["paperIdentity"].as_str() {
        output["paperIdentity"] = json!(identity);
    }
    if let Some(source) = view["source"].as_object() {
        output["source"] = json!({"sourceUrl":source.get("sourceUrl"),"sourceSha256":source.get("sourceSha256"),"edition":source.get("edition")});
    }
    Ok(output)
}

#[utoipa::path(get,path="/api/v1/paper-works/{id}/trees/{treeId}/{revision}",operation_id="readPaperWorkTree",
params(("id"=String,Path),("treeId"=String,Path),("revision"=i64,Path),("locale"=Option<String>,Query),
    ("node"=Option<String>,Query),("point"=Option<String>,Query),("after"=Option<usize>,Query),
    ("disposition"=Option<String>,Query),("pending"=Option<bool>,Query)),
responses((status=200,description="A public fixed edition. Returns the outline, one node's text and 20 points per page, whole-edition coverage, verified point counts, distinct ready proof results and paperIdentity when present. A readable predecessor is linked by supersedes and previousEdition (workId, treeId, revision). Set point to locate its page or nextCursor as after."),(status=404,description="No readable edition or location.")))]
// verus-boundary c363fb456f31c7d0d14fa62686ae89867b74119f24f2b0b46fb412e3e4658318 Resolves the public work and revision, checks pins, and joins authorized chapter locations before serializing the response.
pub(in crate::papers) async fn read(
    State(app): State<App>,
    Path((work, tree, revision)): Path<(String, String, i64)>,
    Query(query): Query<Selection>,
) -> Result<Json<Value>> {
    let locale = LocaleQuery {
        locale: query.locale.clone(),
    }
    .resolve()?;
    if work.len() > 180
        || tree.len() != 24
        || revision <= 0
        || query.point.is_some() && query.after.is_some()
        || query.disposition.as_deref().is_some_and(|s| {
            !matches!(s, "create" | "local" | "external" | "uncertain" | "derived")
        })
        || query.point.as_deref().is_some_and(|s| s.contains(':'))
    {
        return Err(BAD);
    }
    let concern = work_sources::prepare(&app).await?;
    let row = app
        .store
        .durable_collection("papers")
        .aggregate(roots(Some(&work), Some((&tree, revision)), locale))
        .read_concern(concern)
        .max_time(Duration::from_secs(15))
        .await?
        .try_next()
        .await?
        .ok_or(MISSING)?;
    let owner = text_field(&row, "owner")?;
    let mut node = query.node.as_deref().unwrap_or("root").to_owned();
    let mut view = manuscript::review_material(&app, owner, &tree, revision, &node).await?;
    if let Some(target) = query.point.as_deref() {
        let key = view["relations"]["byKey"][target]["node"]
            .as_str()
            .ok_or(MISSING)?;
        if key != node {
            node = key.to_owned();
            view = manuscript::review_material(&app, owner, &tree, revision, &node).await?;
        }
    }
    let root = plain_row(&row)?;
    let mut page = render(&root, &view, &node, &query)?;
    match manuscript::locations::reading(&app, owner, &view, &root, &node, locale).await {
        Ok(reading) => page["reading"] = reading,
        Err(err) => {
            tracing::warn!(error = err.1, "paper_locations_unavailable");
            page["readingUnavailable"] = json!(true);
        }
    }
    Ok(Json(page))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection() -> Selection {
        Selection {
            node: None,
            point: None,
            after: None,
            disposition: None,
            pending: None,
            locale: None,
        }
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn current_same_tree_revision_precedes_id_order_and_cursor_filters() {
        let (_, db) = crate::auth::tests::mongo_fixture().await;
        let papers = db.collection::<Document>("papers");
        let oldest = ObjectId::new();
        let latest = ObjectId::new();
        let previous = ObjectId::new();
        let round = |id: ObjectId, revision: i64| {
            doc! {
                "_id":id,"owner":"author","submissionChannel":"proxy","workSource":{"id":"work","title":"Shared"},
                "status":"changes-requested","decisionSlot":id.to_hex(),"contentLicense":"CC-BY-4.0",
                "treeScope":{"node":"root","public":true,"treeId":"one","revision":revision,"pinnedRoundIds":[]}
            }
        };
        papers
            .insert_many([round(oldest, 1), round(previous, 2), round(latest, 3)])
            .await
            .unwrap();
        let read = async |selection: Document| {
            let mut pipeline = revision_candidates(true);
            pipeline.push(doc! {"$match":selection});
            papers
                .aggregate(pipeline)
                .await
                .unwrap()
                .try_collect::<Vec<Document>>()
                .await
                .unwrap()
        };
        let all = read(doc! {}).await;
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].get_object_id("_id").unwrap(), latest);
        assert!(read(doc! {"_id":previous}).await.is_empty());
        assert!(read(doc! {"_id":{"$lt":latest}}).await.is_empty());
        let history = papers
            .aggregate(roots(Some("work"), Some(("one", 2)), "en"))
            .await
            .unwrap()
            .try_next()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(history.get_object_id("_id").unwrap(), previous);
        papers
            .update_one(doc! {"_id":latest}, doc! {"$set":{"status":"pending"}})
            .await
            .unwrap();
        assert!(read(doc! {}).await.is_empty());
        papers
            .update_one(doc! {"_id":latest}, doc! {"$set":{"status":"withdrawn"}})
            .await
            .unwrap();
        assert_eq!(
            read(doc! {}).await[0].get_object_id("_id").unwrap(),
            previous
        );
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn public_revision_parent_is_hidden_when_the_parent_or_a_pin_is_no_longer_public() {
        let (_, db) = crate::auth::tests::mongo_fixture().await;
        let papers = db.collection::<Document>("papers");
        let child = ObjectId::new();
        let parent = ObjectId::new();
        let successor = ObjectId::new();
        papers.insert_many([
            doc!{"_id":child,"status":"verified","contentLicense":"CC-BY-4.0",
                "treeScope":{"node":"chapter","public":false,"reviewDigest":"pin","revision":1_i64}},
            doc!{"_id":parent,"owner":"first","submissionChannel":"proxy","workSource":{"id":"work"},
                "status":"changes-requested","decisionSlot":"slot","contentLicense":"CC-BY-4.0",
                "treeScope":{"node":"root","public":true,"treeId":"one","revision":6_i64,"pinnedRoundIds":[child]}},
            doc!{"_id":successor,"owner":"next","submissionChannel":"browser","workSource":{"id":"work"},
                "status":"pending","revisionTree":"one","revisionDepth":1_i64,"supersedes":parent.to_hex(),
                "contentLicense":"CC-BY-4.0","treeScope":{"node":"root","public":true,"treeId":"two",
                "reviewDigest":"next","revision":1_i64,"pinnedRoundIds":[]}},
        ]).await.unwrap();
        let read = async || {
            let row = papers
                .aggregate(roots(Some("work"), Some(("two", 1)), "en"))
                .await
                .unwrap()
                .try_next()
                .await
                .unwrap()
                .unwrap();
            let mut view = json!({"nodes":[{"key":"root","children":[]}],"nodePins":{"root":{"reviewDigest":"next"}},
                "source":{"sourceSha256":"sha","sourceUrl":"url","authorization":"private"},"paperIdentity":"identity",
                "points":[],"relations":{"byKey":{}}});
            let root = plain_row(&row).unwrap();
            let page = render(&root, &view, "root", &selection()).unwrap();
            view.as_object_mut().unwrap().remove("source");
            let native = render(&root, &view, "root", &selection()).unwrap();
            assert_eq!(native["paperIdentity"], "identity");
            assert!(native.get("source").is_none());
            page
        };
        let page = read().await;
        assert_eq!(page["supersedes"], parent.to_hex());
        assert_eq!(
            page["previousEdition"],
            json!({"workId":"work","treeId":"one","revision":6})
        );
        assert_eq!(page["paperIdentity"], "identity");
        assert!(!page.to_string().contains("private"));
        papers
            .update_one(doc! {"_id":child}, doc! {"$set":{"status":"withdrawn"}})
            .await
            .unwrap();
        let page = read().await;
        assert!(!page.to_string().contains(&parent.to_hex()));
        assert!(page.get("previousEdition").is_none());
        papers
            .update_one(doc! {"_id":child}, doc! {"$set":{"status":"verified"}})
            .await
            .unwrap();
        papers
            .update_one(
                doc! {"_id":parent},
                doc! {"$set":{"treeScope.public":false}},
            )
            .await
            .unwrap();
        let page = read().await;
        assert!(page.get("supersedes").is_none() && page.get("previousEdition").is_none());
        db.drop().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires TEST_MONGODB_URI"]
    async fn directory_requires_live_grant_and_all_pins_and_deduplicates_public_receipts() {
        let (_, db) = crate::auth::tests::mongo_fixture().await;
        let papers = db.collection::<Document>("papers");
        let root = ObjectId::new();
        let child = ObjectId::new();
        let visible = "L4H-20261211-031638-F772-Visible";
        let hidden = "L4H-20261211-031638-F771-Hidden";
        db.collection::<Document>("proofProblems").insert_many([
            doc!{"problemId":visible,"title":"Result","stage":"ready","publicEvidence":{"status":"proved"}},
            doc!{"problemId":hidden,"title":"Private","stage":"draft"}
        ]).await.unwrap();
        papers.insert_many([
            doc!{"_id":root,"owner":"owner","submissionChannel":"proxy","workSource":{"id":"work","title":"Edition","confirmed":false},
                "status":"pending","contentLicense":"CC-BY-4.0","treeScope":{"node":"root","public":true,
                    "pinnedRoundIds":[child],"treeId":"tree","revision":2_i64}},
            doc!{"_id":child,"status":"verified","contentLicense":"CC-BY-4.0","treeScope":{"node":"chapter","public":false,"revision":1_i64},
                "planResults":[{"kind":"local","problemId":visible,"locator":"A"},{"kind":"local","problemId":visible,"locator":"B"},
                    {"kind":"local","problemId":hidden,"locator":"C"}]}
        ]).await.unwrap();
        let rows: Vec<Document> = papers
            .aggregate(entries("en", Some("work")))
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get_str("kind").unwrap(), "edition");
        assert_eq!(rows[1].get_str("key").unwrap(), visible);
        papers
            .update_one(doc! {"_id":root}, doc! {"$set":{"treeScope.public":false}})
            .await
            .unwrap();
        assert!(papers
            .aggregate(entries("en", None))
            .await
            .unwrap()
            .try_next()
            .await
            .unwrap()
            .is_none());
        papers
            .update_one(doc! {"_id":child}, doc! {"$set":{"status":"withdrawn"}})
            .await
            .unwrap();
        papers
            .update_one(doc! {"_id":root}, doc! {"$set":{"treeScope.public":true}})
            .await
            .unwrap();
        assert!(papers
            .aggregate(roots(Some("work"), Some(("tree", 2)), "en"))
            .await
            .unwrap()
            .try_next()
            .await
            .unwrap()
            .is_none());
        db.drop().await.unwrap();
    }

    #[test]
    fn overlap_missing_appendix_and_unknown_denominator_are_distinct() {
        assert_eq!(
            coverage(
                Some([1, 100]),
                vec![[51, 75], [1, 20], [76, 100], [20, 40], [4, 8]]
            )
            .unwrap(),
            json!({"checked":90,"total":100,"missing":[[41,50]]})
        );
        assert_eq!(
            coverage(Some([1, 12]), vec![[1, 8]]).unwrap()["missing"],
            json!([[9, 12]])
        );
        assert_eq!(
            coverage(None, vec![]).unwrap(),
            json!({"checked":0,"total":null,"missing":[]})
        );
        assert_eq!(
            coverage(None, vec![[5, 10], [7, 12]]).unwrap(),
            json!({"checked":8,"total":null,"missing":[]})
        );
        assert!(coverage(Some([4, 12]), vec![[2, 3]]).is_err());
        assert_eq!(
            coverage(Some([1, u32::MAX]), vec![[1, u32::MAX]]).unwrap()["checked"],
            u32::MAX
        );
    }

    #[test]
    fn leaf_progress_problem_outcomes_and_root_approval_remain_independent() {
        let mut view = json!({"nodes":[{"key":"root","pages":[1,12],"children":["a","b","c"]},
            {"key":"a","pages":[1,4],"children":[]},{"key":"b","pages":[5,8],"children":[]},{"key":"c","pages":[9,12],"children":[]}],
            "nodePins":{},"pointPins":{"a":{"count":300},"b":{"count":320},"c":{"count":230}},
            "points":[], "source":{"authorization":"private"}});
        let mut chapters = Vec::new();
        for key in ["root", "a", "b", "c"] {
            let status = if matches!(key, "a" | "b") {
                "verified"
            } else {
                "changes-requested"
            };
            chapters.push(json!({"node":key,"digest":key,"status":status,"receipts":[]}));
            view["nodePins"][key] = json!({"reviewDigest":key});
        }
        let mut ready: Vec<_> = (0..300)
            .map(|i| {
                let state = match i {
                    0..80 => "proved",
                    80..120 => "disproved",
                    120..290 => "unproved",
                    _ => "unknown",
                };
                json!({"problemId":i.to_string(),"status":state})
            })
            .collect();
        ready.push(ready[0].clone());
        let mut root = json!({"status":"changes-requested","chapters":chapters,"ready":ready,"owner":"private"});
        let detail = render(&root, &view, "root", &selection()).unwrap();
        assert_eq!(
            detail["metrics"],
            json!({"coverage":{"checked":8,"total":12,"missing":[[9,12]]},
            "points":{"verified":620,"total":850},"problems":{"proved":80,"disproved":40,"unproved":170,"unknown":10}})
        );
        assert!(!detail.to_string().contains("private"));
        root["chapters"][3]["status"] = json!("verified");
        let filled = render(&root, &view, "root", &selection()).unwrap();
        assert_eq!(filled["metrics"]["coverage"]["checked"], 12);
        assert_eq!(filled["rootStatus"], "changes-requested");
        root["chapters"][2]["digest"] = json!("changed");
        assert!(render(&root, &view, "root", &selection()).is_err());
    }

    #[test]
    fn a_fixed_location_can_open_its_page_without_disclosing_hidden_receipts() {
        let root = json!({"status":"completed","ready":[{"problemId":"ready-id","status":"proved"}],
            "chapters":[{"node":"root","status":"completed","digest":"root",
                "receipts":[{"locator":"item-0","problemId":"private"},{"locator":"item-20","problemId":"ready-id"}]}]});
        let mut view = json!({"nodes":[{"key":"root","children":[]}],
            "nodePins":{"root":{"reviewDigest":"root"}},"pointPins":{"root":{"count":21}},
            "points":[],"relations":{"byKey":{}}});
        for i in 0..21 {
            let key = format!("item-{i}");
            view["points"]
                .as_array_mut()
                .unwrap()
                .push(json!({"key":key,"locator":key,"problemId":"private","proposal":"private"}));
            view["relations"]["byKey"][&key] =
                json!({"derive":[],"cite":[],"usedBy":[],"citedBy":[],"pending":false});
        }
        let first = render(&root, &view, "root", &selection()).unwrap();
        assert_eq!(first["nextCursor"], 20);
        assert_eq!(first["points"].as_array().unwrap().len(), 20);
        assert!(!first.to_string().contains("private"));
        let mut page = selection();
        page.after = Some(20);
        let last = render(&root, &view, "root", &page).unwrap();
        assert!(last["nextCursor"].is_null());
        assert_eq!(last["points"][0]["problemId"], "ready-id");
        assert_eq!(first["metrics"], last["metrics"]);
        assert!(last["metrics"]["coverage"]["total"].is_null());
        let mut by_key = selection();
        by_key.point = Some("item-20".into());
        assert_eq!(render(&root, &view, "root", &by_key).unwrap(), last);
        let mut pending = selection();
        pending.pending = Some(true);
        let empty = render(&root, &view, "root", &pending).unwrap();
        assert_eq!(empty["points"], json!([]));
        assert_eq!(empty["metrics"], last["metrics"]);
    }
}
