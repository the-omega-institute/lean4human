//! Public works group visible round receipts and ready problem sources at read time.
use super::*;
use bson::Bson;
use std::time::Duration;

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Browse {
    locale: Option<String>,
    q: Option<String>,
    cursor: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Detail {
    locale: Option<String>,
    status: Option<String>,
    problem_cursor: Option<String>,
    round_cursor: Option<String>,
}

// Normalize the ready problem's direct references into rows with the same
// keys as public round receipts. Never infer a work from a problem title.
// verus-boundary f77f1bbf40457a83c00064f255090351d937f89a391607e3a096caf931bfd5fa Builds the MongoDB plan projecting work keys and original reference coordinates from ready problem records.
fn direct_rows(locale: &str, work: Option<&str>) -> Vec<Document> {
    let mut filter = problems::ready();
    if let Some(id) = work {
        // Provisional keys have a problem-scoped suffix; the final selection
        // below checks the complete key.
        filter.insert("workSources.id", id.split('.').next().unwrap_or(id));
    }
    let citation = format!("$ref.translations.{locale}.citation");
    let locator = format!("$ref.translations.{locale}.locator");
    vec![
        doc! {"$match":filter},
        doc! {"$unwind":"$workSources"},
        doc! {"$set":{"ref":{"$arrayElemAt":["$references","$workSources.ref"]}}},
        doc! {"$project":{"_id":0,"kind":{"$literal":"problem"},"key":"$problemId",
        "work":{"$cond":["$workSources.confirmed","$workSources.id",{"$concat":["$workSources.id",".","$problemId"]}]},
        "confirmed":"$workSources.confirmed","citationKey":"$workSources.citationKey","url":"$workSources.url",
        "label":{"$ifNull":[citation,"$ref.translations.en.citation","$ref.citation","$workSources.citationKey","$problemId"]},
        "citationTerms":{"$concat":[{"$ifNull":["$ref.citation",""]}," ",{"$ifNull":["$ref.translations.en.citation",""]}," ",{"$ifNull":["$ref.translations.zh.citation",""]}]},
        "locator":{"$ifNull":[locator,"$ref.translations.en.locator","$ref.locator", Bson::Null]},
        "title":problems::translated(locale,"title","$title"),"status":{"$ifNull":["$publicEvidence.status","unknown"]}}},
    ]
}

// The proof lookup filters receipt targets against the authoritative ready
// catalog. Only public rounds can supply edges and searchable titles here.
// verus-boundary 2af4996b852cbe1c9769ed38a2a655dfa7f34a09faadd489901c6c2d05406cac Builds the public round pipeline with the shared visibility predicate and a ready problem lookup for each local receipt.
fn round_rows(locale: &str, work: Option<&str>) -> Vec<Document> {
    let mut filter = corrections::public_filter(&["changes-requested"]);
    if let Some(id) = work {
        filter.insert("workSource.id", id);
    }
    let mut ready = problems::ready();
    ready.insert("$expr", doc! {"$eq":["$problemId","$$target"]});
    vec![
        doc! {"$match":filter},
        doc! {"$project":{"work":"$workSource.id","confirmed":"$workSource.confirmed","url":"$workSource.url","citationKey":"$workSource.citationKey",
        "label":"$workSource.title","pointCount":1,"status":1,"entries":{"$concatArrays":[[{"kind":"round"}], {"$filter":{"input":{"$ifNull":["$planResults",[]]},"as":"r","cond":{"$and":[
            {"$in":["$$r.kind",["create","local"]]}, {"$eq":[{"$type":"$$r.problemId"},"string"]}]}}}]}}},
        doc! {"$unwind":"$entries"},
        doc! {"$lookup":{"from":"proofProblems","let":{"target":{"$ifNull":["$entries.problemId",Bson::Null]}},"pipeline":[
            {"$match":ready},{"$project":{"title":problems::translated(locale,"title","$title"),"status":"$publicEvidence.status"}}
        ],"as":"visible"}},
        doc! {"$match":{"$or":[{"entries.kind":"round"},{"visible.0":{"$exists":true}}]}},
        doc! {"$project":{"_id":0,"work":1,"confirmed":1,"url":1,"citationKey":1,"label":1,"pointCount":1,"locator":"$entries.locator",
        "kind":{"$cond":[{"$eq":["$entries.kind","round"]},"round","problem"]},
        "key":{"$ifNull":["$entries.problemId",{"$toString":"$_id"}]},
        "status":{"$cond":[{"$eq":["$entries.kind","round"]},"$status",{"$ifNull":[{"$first":"$visible.status"},"unknown"]}]},
        "title":{"$ifNull":[{"$first":"$visible.title"},"$label"]}}},
    ]
}

// verus-boundary eb9e25c8df61e60460d2519463113b6d343edc78ce2ba20e87796c336c22bd59 Builds the MongoDB union, literal search and distinct work/entity grouping stages.
fn entities(locale: &str, id: Option<&str>, query: &str) -> Vec<Document> {
    let mut stages = direct_rows(locale, id);
    stages.push(doc! {"$unionWith":{"coll":"papers","pipeline":round_rows(locale,id)}});
    if let Some(id) = id {
        stages.push(doc! {"$match":{"work":id}});
    }
    let pattern = problems::literal_regex(query);
    let matched = if query.is_empty() {
        doc! {"$literal": true}
    } else {
        doc! {"$regexMatch":{"input":{"$concat":[{"$ifNull":["$label",""]}," ",{"$ifNull":["$citationTerms",""]}," ",{"$ifNull":["$citationKey",""]}," ",{"$ifNull":["$url",""]}]},"regex":pattern,"options":"i"}}
    };
    stages.extend([
        doc!{"$set":{"matched":matched}},
        doc!{"$sort":{"work":1,"kind":1,"key":1,"url":1,"locator":1}},
        doc!{"$group":{"_id":{"work":"$work","kind":"$kind","key":"$key"},
            "label":{"$first":"$label"},"url":{"$first":"$url"},"locator":{"$first":"$locator"},
            "confirmed":{"$first":"$confirmed"},"title":{"$first":"$title"},"status":{"$first":"$status"},
            "pointCount":{"$first":"$pointCount"},"matched":{"$max":"$matched"}}},
    ]);
    stages
}

// verus-boundary 696a9d0a02c6b383cbe96b96845d5208121639bcd4838ef91bbe117ddcd4b8a1 Encodes per-work MongoDB counters over the already deduplicated round and problem IDs.
fn summaries() -> Vec<Document> {
    let mut group = doc! {"_id":"$_id.work","roundCount":{"$sum":{"$cond":[{"$eq":["$_id.kind","round"]},1,0]}},
    "identityConfirmed":{"$max":"$confirmed"},"matched":{"$max":"$matched"},
    "title":{"$top":{"sortBy":{"_id.kind":-1,"_id.key":1},"output":"$label"}},
    "sourceUrl":{"$top":{"sortBy":{"_id.kind":-1,"_id.key":1},"output":"$url"}}};
    for state in ["proved", "unproved", "disproved", "unknown"] {
        group.insert(state,doc!{"$sum":{"$cond":[{"$and":[{"$eq":["$_id.kind","problem"]},{"$eq":["$status",state]}]},1,0]}});
    }
    vec![
        doc! {"$group":group},
        doc! {"$match":{"matched":true}},
        doc! {"$project":{"_id":0,"id":"$_id","title":1,"sourceUrl":1,"identityConfirmed":1,"roundCount":1,
        "problemCounts":{"unproved":"$unproved","proved":"$proved","disproved":"$disproved","unknown":"$unknown"}}},
    ]
}

// verus-boundary 50f0cc26c467900b9590982129c2826029a2ff3a817a4a8f5e6a6304ee35073a Builds MongoDB range, sort and limit stages for an opaque cursor.
fn page(key: &str, after: Option<&str>) -> Vec<Document> {
    let mut stages = Vec::new();
    if let Some(after) = after {
        stages.push(doc! {"$match":{key:{"$gt":after}}});
    }
    stages.extend([doc! {"$sort":{key:1}}, doc! {"$limit":(PAGE+1) as i64}]);
    stages
}

// verus-boundary ec0020d38f6d38bd48b6d9af49025239ff15583822f6f6d498bbac81ca2b0871 Runs the public work aggregation with the prepared read concern and deadline, then reads its single facet document.
async fn collect(app: &App, stages: Vec<Document>) -> Result<Document> {
    let concern = work_sources::prepare(app).await?;
    app.store
        .durable_collection("proofProblems")
        .aggregate(stages)
        .read_concern(concern)
        .max_time(Duration::from_secs(15))
        .await?
        .try_next()
        .await?
        .ok_or(DATA)
}

// verus-boundary c12590d3bd0ba1223da36f774cb46463353d1695ce73a871530d69173ff1086d Decodes MongoDB facet rows and invokes retain_page to derive a continuation cursor.
fn rows(doc: &Document, field: &str, id: &str) -> Result<(Vec<Value>, Option<String>)> {
    let mut rows: Vec<Value> = doc
        .get_array(field)
        .map_err(|_| DATA)?
        .iter()
        .map(|v| serde_json::to_value(v).map_err(|_| DATA))
        .collect::<Result<_>>()?;
    let next = crate::pagination::retain_page(&mut rows, PAGE)
        .map(|idx| rows[idx][id].as_str().map(str::to_owned).ok_or(DATA))
        .transpose()?;
    Ok((rows, next))
}

#[utoipa::path(get,path="/api/v1/paper-works",operation_id="listPaperWorks",
params(("q"=Option<String>, Query),("locale"=Option<String>, Query),("cursor"=Option<String>, Query)),
responses((status=200,description="Public works grouped by bibliographic identity. Returns works, total and nextCursor. Counts use distinct ready problem IDs and current public rounds.")))]
// verus-boundary aaa0a388eae71cd0b0261544056ffe09e55238de0283eeb1c933a8fbf73d1743 Decodes public search parameters, executes the work aggregation and serializes its bounded page and total.
pub(super) async fn list(
    State(app): State<App>,
    Query(query): Query<Browse>,
) -> Result<Json<Value>> {
    let locale = LocaleQuery {
        locale: query.locale,
    }
    .resolve()?;
    let term = query.q.as_deref().unwrap_or("").trim();
    if term.chars().count() > 120 || query.cursor.as_ref().is_some_and(|v| v.len() > 180) {
        return Err(BAD);
    }
    let key = work_sources::search_key(term);
    let mut stages = entities(
        locale,
        key.as_deref(),
        if key.is_some() { "" } else { term },
    );
    stages.extend(summaries());
    stages.push(
        doc! {"$facet":{"works":page("id",query.cursor.as_deref()),"total":[{"$count":"n"}]}},
    );
    let result = collect(&app, stages).await?;
    let (works, next) = rows(&result, "works", "id")?;
    let total = result
        .get_array("total")
        .map_err(|_| DATA)?
        .first()
        .and_then(Bson::as_document)
        .map(|v| v.get_i32("n").map_err(|_| DATA))
        .transpose()?
        .unwrap_or(0);
    Ok(Json(json!({"works":works,"total":total,"nextCursor":next})))
}

#[utoipa::path(get,path="/api/v1/paper-works/{id}",operation_id="readPaperWork",
params(("id"=String,Path),("locale"=Option<String>,Query),("status"=Option<String>,Query),("problemCursor"=Option<String>,Query),("roundCursor"=Option<String>,Query)),
responses((status=200,description="A public work with independently pageable ready problems and submission rounds, located citations and current proof status."),(status=404,description="No visible source for this work.")))]
// verus-boundary fae680fad9f214b1947085b9a32566bf1f9f04a192d3ace791d3f514787a217b Decodes the public work ID and filters, then serializes the work with independent problem and round cursors.
pub(super) async fn read(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(q): Query<Detail>,
) -> Result<Json<Value>> {
    let locale = LocaleQuery { locale: q.locale }.resolve()?;
    if id.len() > 180 {
        return Err(MISSING);
    }
    let mut problem_filter = doc! {"_id.kind":"problem"};
    if let Some(status) = q.status.as_deref() {
        if !matches!(status, "unproved" | "proved" | "disproved" | "unknown") {
            return Err(BAD);
        }
        problem_filter.insert("status", status);
    }
    let mut problems = vec![
        doc! {"$match":problem_filter},
        doc! {"$project":{"_id":0,"problemId":"$_id.key","title":1,"status":1,"locator":{"$ifNull":["$locator",Bson::Null]},"sourceUrl":{"$ifNull":["$url",Bson::Null]}}},
    ];
    problems.extend(page("problemId", q.problem_cursor.as_deref()));
    let mut rounds = vec![
        doc! {"$match":{"_id.kind":"round"}},
        doc! {"$project":{"_id":0,"id":"$_id.key","title":1,"status":1,"pointCount":1}},
    ];
    rounds.extend(page("id", q.round_cursor.as_deref()));
    let mut stages = entities(locale, Some(&id), "");
    stages.push(doc! {"$facet":{"work":summaries(),"problems":problems,"rounds":rounds}});
    let result = collect(&app, stages).await?;
    let work = result
        .get_array("work")
        .map_err(|_| DATA)?
        .first()
        .ok_or(MISSING)?;
    let (problems, next_p) = rows(&result, "problems", "problemId")?;
    let (rounds, next_r) = rows(&result, "rounds", "id")?;
    Ok(Json(
        json!({"work":work,"problems":problems,"rounds":rounds,"nextProblemCursor":next_p,"nextRoundCursor":next_r}),
    ))
}
