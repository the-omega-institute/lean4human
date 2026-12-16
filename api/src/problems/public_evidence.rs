//! Publish verified receipt fields in the problem document used by indexed catalog reads.
use crate::{proofs, store, ApiError, Result};
use futures_util::TryStreamExt;
use mongodb::{
    bson::{doc, Bson, Document},
    options::ReturnDocument,
    Collection,
};

/// Evaluate the same frozen-target, verdict, annotation and author checks as the public API.
/// The caller may stage a proposed decision, acceptance, publication or metadata edit first.
// verus-boundary e06a144e7bbc39b2dbf84d7122269f66c544dae6c3623e6068ef306fd1f32f09 Project the verified decision and its receipt time alongside the independent accepted proof and literature fields.
fn evidence_stages() -> [Document; 4] {
    [
        proofs::with_proof_decision(),
        proofs::with_contribution_receipt(),
        proofs::with_accepted_solution(),
        doc! {"$project": {
            "publicEvidence":1, "publicEvidenceFence":1, "changedSource":1,
            "resolvedAt":{"$toDate":{"$arrayElemAt":["$proofConclusion._id",0]}},
            "evidence": {
                "status":{"$ifNull":[proofs::decision_verdict(),"unproved"]},
                "acceptedProof":{"$let":{
                    "vars":{"receipt":{"$arrayElemAt":["$acceptedSolutionReceipt",0]}},
                    "in":{"$cond":[{"$eq":[{"$type":"$$receipt"},"object"]},
                        {"$mergeObjects":["$$receipt",{"mergeSha":"$acceptedSolution.mergeSha"}]},
                        "$$REMOVE"]}
                }},
                "verifiedContribution":{"$arrayElemAt":["$contributionReceipt",0]}
            }
        }},
    ]
}

/// A separate fence protects receipt-only repairs: two completed edits can have the same
/// public content while an older worker still holds an intermediate computation.
// verus-boundary 7c8ff16ac090d5ffe44ceb223edbb91f895445c37d8cc8d770c8df4e447d1049 Decodes stored BSON fields and binds the public_evidence_revision result and observed MongoDB fence to the replacement.
fn guarded_update(
    mut row: Document,
    filter: &Document,
    mut update: Document,
) -> Result<(Document, Document)> {
    let observed = row
        .remove("publicEvidenceFence")
        .map_or_else(|| doc! {"$exists":false}, |v| doc! {"$eq":v});
    let guard = doc! {"$and":[filter,{
        "_id":row.get("_id").ok_or(super::INVALID_RECORD)?,
        "publicEvidenceFence":observed
    }]};
    let mut previous = row
        .get_document("publicEvidence")
        .cloned()
        .unwrap_or_default();
    let prior_version = match previous.remove("version") {
        None => 0,
        Some(Bson::Int64(n)) => n,
        _ => return Err(super::INVALID_RECORD),
    };
    let mut evidence = row
        .get_document("evidence")
        .map_err(|_| super::INVALID_RECORD)?
        .clone();
    let changed = previous != evidence || row.get_bool("changedSource").unwrap_or(false);
    let next = crate::catalog_policy::portal::public_evidence_revision(prior_version, changed)
        .ok_or(super::INVALID_RECORD)?;
    evidence.insert("version", next);
    let set = update
        .get_document_mut("$set")
        .map_err(|_| super::INVALID_RECORD)?;
    set.insert("publicEvidence", evidence);
    set.insert("resolvedAt", row.remove("resolvedAt").unwrap_or(Bson::Null));
    set.insert("publicEvidenceFence", mongodb::bson::oid::ObjectId::new());
    Ok((guard, update))
}

// verus-boundary b8d1dbe33077574dd791fe051e6f1f9f0929fe194387eaf4e12d2113b9ec5ae1 Evaluates the proposed fields in MongoDB and conditionally publishes the verified revision together with the source edit.
pub(crate) async fn publish(
    problems: &Collection<Document>,
    filter: Document,
    update: Document,
    returned: ReturnDocument,
) -> Result<Option<Document>> {
    let fields = update
        .get_document("$set")
        .map_err(|_| super::INVALID_RECORD)?;
    let mut proposed = Document::new();
    let mut differences = vec![doc! {"$literal": update.contains_key("$inc")}];
    for (key, value) in fields {
        let literal = doc! {"$literal":value};
        differences.push(doc! {"$ne":[format!("${key}"), &literal]});
        proposed.insert(key, literal);
    }
    let mut pipeline = vec![
        doc! {"$match": &filter},
        doc! {"$limit":1},
        doc! {"$set":{"changedSource":{"$or":differences}}},
    ];
    if !proposed.is_empty() {
        pipeline.push(doc! {"$set":proposed});
    }
    pipeline.extend(evidence_stages());
    tokio::time::timeout(super::MAX_TIME, async {
        loop {
            let Some(row) = problems
                .aggregate(pipeline.clone())
                .collation(super::catalog_collation())
                .max_time(super::MAX_TIME)
                .await?
                .try_next()
                .await?
            else {
                return Ok(None);
            };
            let (guard, update) = guarded_update(row, &filter, update.clone())?;
            let result = problems
                .find_one_and_update(guard, update)
                .return_document(returned.clone())
                .collation(super::catalog_collation())
                .await?;
            if result.is_some() {
                return Ok(result);
            }
        }
    })
    .await
    .map_err(|_| super::INVALID_RECORD)?
}

// verus-boundary 97b32504190f67991146502a2c98633f73b525492dcf47e6a9c59899ff21da48 Reads a single ready problem by canonical identifier and publishes its verified MongoDB evidence.
pub(crate) async fn rebuild_one(store: &store::Store, id: &str) -> Result<bool> {
    let mut filter = super::ready();
    filter.insert("problemId", id);
    Ok(publish(
        &store.problems_with_decisions(),
        filter,
        doc! {"$set":{}},
        ReturnDocument::Before,
    )
    .await?
    .is_some())
}

// verus-boundary 36447ce9c6bc6185066db1c70c0ec9d21ef9ea7cd68d8fca26e2070edff1d763 Runs the single-problem database rebuild and ignores a missing or withdrawn target.
pub(crate) async fn refresh_one(store: &store::Store, id: &str) -> Result<()> {
    rebuild_one(store, id).await.map(|_| ())
}

/// The migration streams batches from a single cursor. Each application write fences a
/// concurrent older scan. A losing scan recomputes just the affected problem.
// verus-boundary 8c682869b11fafd2a1f081bcdc0b0a55bc3ef35153a17f28e3b15c7021e57151 Streams MongoDB evidence batches and repairs each changed row with conditional writes or a fresh lookup after contention.
async fn rebuild(store: &store::Store, selection: Document) -> Result<()> {
    store.initialize_catalog_indexes().await?;
    repair_attributions(store, doc! {}).await?;
    let problems = store.problems_with_decisions();
    let mut pipeline = vec![doc! {"$match":&selection}];
    pipeline.extend(evidence_stages());
    let rows = problems
        .aggregate(pipeline)
        .collation(super::catalog_collation())
        .batch_size(64)
        .await?;
    rows.map_err(ApiError::from)
        .try_for_each_concurrent(4, |row| {
            let problems = &problems;
            let mut filter = selection.clone();
            async move {
                filter.insert("_id", row.get("_id").ok_or(super::INVALID_RECORD)?);
                let (guard, update) = guarded_update(row, &filter, doc! {"$set":{}})?;
                if problems
                    .update_one(guard, update)
                    .collation(super::catalog_collation())
                    .await?
                    .matched_count
                    == 0
                {
                    publish(problems, filter, doc! {"$set":{}}, ReturnDocument::Before).await?;
                }
                Ok(())
            }
        })
        .await
}

// verus-boundary a9e948a380c55fd5a5891100fe161078664ce07fac02bab84325e65a686d2f97 Select ready rows missing evidence or a settled decision time for the resumable MongoDB rebuild.
pub(crate) async fn backfill(store: &store::Store) -> Result<()> {
    let mut missing = super::ready();
    missing.insert("publicEvidence.version", doc! {"$exists":false});
    rebuild(store, missing).await?;

    // Installing a sort key must not republish a conclusion or advance its version.
    let problems = store.problems_with_decisions();
    let mut settled = super::published_evidence();
    settled.insert("publicEvidence.status", doc! {"$in":["proved","disproved"]});
    settled.insert("resolvedAt", Bson::Null);
    settled.insert("proofDecision", doc! {"$type":"objectId"});
    problems
        .update_many(
            settled.clone(),
            vec![doc! {"$set":{"resolvedAt":{"$toDate":"$proofDecision"}}}],
        )
        .collation(super::catalog_collation())
        .await?;

    // Historical receipts predate the decision pointer. Use the same verified lookup.
    settled.insert("proofDecision", doc! {"$exists":false});
    let mut rows = problems.aggregate([
        doc! {"$match":&settled},
        proofs::with_proof_decision(),
        doc! {"$match":{"proofConclusion.0._id":{"$type":"objectId"},
            "$expr":{"$eq":["$publicEvidence.status",proofs::decision_verdict()]}}},
        doc! {"$project":{"receipt":{"$arrayElemAt":["$proofConclusion._id",0]},"publicEvidenceFence":1}},
    ]).collation(super::catalog_collation()).await?;
    while let Some(row) = rows.try_next().await? {
        let mut guard = settled.clone();
        guard.insert("_id", row.get("_id").ok_or(super::INVALID_RECORD)?);
        guard.insert(
            "publicEvidenceFence",
            row.get("publicEvidenceFence")
                .cloned()
                .unwrap_or(Bson::Null),
        );
        let receipt = row
            .get_object_id("receipt")
            .map_err(|_| super::INVALID_RECORD)?;
        problems
            .update_one(guard, doc! {"$set":{"resolvedAt":receipt.timestamp()}})
            .await?;
    }
    Ok(())
}

// verus-boundary 079666ffad173a0c3b59d8d35c482bad59020397fb55f90ad0adbac5c3dec99c Runs the verified evidence rebuild over all ready problems to repair older publications.
pub(crate) async fn reconcile(store: &store::Store) -> Result<()> {
    rebuild(store, super::ready()).await
}

/// The raw receipt and this repair token are committed together. A process lost before
/// publishing the changed author/date leaves the token for the next recovery pass.
// verus-boundary 1d81227f7ef028e8fc961998724ab9598a004118f6c59b0323366c71ba6d7977 Uses the pending receipt marker and repository index to refresh affected problems before acknowledging the exact repair token.
pub(crate) async fn repair_attributions(store: &store::Store, selection: Document) -> Result<()> {
    let records = store.durable_collection(store::PROOF_RECORDS);
    let problems = store.problems_with_decisions();
    let mut pending = records
        .find(doc! {"$and":[selection,
        {"catalogAttributionPending":{"$type":"objectId"}}]})
        .projection(doc! {"_id":1,"catalogAttributionPending":1,"repositoryId":1,"problemId":1})
        .await?;
    while let Some(row) = pending.try_next().await? {
        let mut public = super::ready();
        // Fence a concurrent first acceptance even if it has not installed the pointer yet.
        public.insert(
            "repository.id",
            row.get_str("repositoryId")
                .map_err(|_| super::INVALID_RECORD)?,
        );
        if let Some(id) = row.get("problemId") {
            public.insert("problemId", id);
        }
        let mut affected = problems
            .find(public)
            .projection(doc! {"problemId":1})
            .await?;
        while let Some(problem) = affected.try_next().await? {
            refresh_one(
                store,
                problem
                    .get_str("problemId")
                    .map_err(|_| super::INVALID_RECORD)?,
            )
            .await?;
        }
        records
            .update_one(row, doc! {"$unset":{"catalogAttributionPending":""}})
            .await?;
    }
    Ok(())
}
