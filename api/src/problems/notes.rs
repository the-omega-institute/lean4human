//! A private manuscript belongs to the accepted solver. A public note is an explicit opt-in.
use super::*;
use axum::extract::Query;

const DENIED: ApiError = ApiError(StatusCode::FORBIDDEN, "not_resolution_author");
const STALE: ApiError = ApiError(StatusCode::CONFLICT, "resolution_changed");
const INVALID: ApiError = ApiError(StatusCode::BAD_REQUEST, "invalid_resolution_note");
const NOTES: &str = "resolutionNotes";

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Note {
    invited: Vec<String>,
    authors: Vec<String>,
    title: String,
    text: String,
    shared: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reserved_doi: Option<String>,
    revision: String,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Edit {
    #[serde(default)]
    invited: Vec<String>,
    proof_sha: String,
    digest: String,
    revision: Option<String>,
    title: String,
    text: String,
    shared: bool,
    reserved_doi: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct View {
    can_credit: bool,
    credited: bool,
    solver: bool,
    note: Option<Note>,
}

#[derive(Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct Listing {
    problem_id: String,
    title: String,
    proof_sha: String,
}

#[derive(Deserialize)]
pub(super) struct Page {
    after: Option<String>,
}

struct Claim {
    key: Document,
    solver: String,
    proof_sha: String,
    digest: String,
}

// verus-boundary 14424660c68dcc6cd8a11bfc7db731364b657cdebeac4095452bfa3eb16de0e9 Decode the published receipt and bind note_eligible to the accepted solution and target.
fn claim(row: &Document) -> Result<Claim> {
    let evidence = row.get_document("publicEvidence").map_err(|_| MISSING)?;
    let receipt = evidence
        .get_document("acceptedProof")
        .map_err(|_| MISSING)?;
    let solver = receipt
        .get_document("author")
        .and_then(|author| author.get_str("githubId"))
        .map_err(|_| MISSING)?;
    let proof = receipt.get_str("proofSha").map_err(|_| MISSING)?;
    let merge = receipt.get_str("mergeSha").map_err(|_| MISSING)?;
    let status = evidence.get_str("status").map_err(|_| MISSING)?;
    let digest = row
        .get_document("target")
        .and_then(|target| target.get_str("digest"))
        .map_err(|_| MISSING)?;
    if !policy::note_eligible(
        matches!(
            proofs::projected_category(row).category,
            policy::HonorCategory::OpenResolution
        ),
        matches!(status, "proved" | "disproved"),
        receipt.get_str("verdict").ok() == Some(status),
        sha(proof)
            && proofs::decimal(solver)
            && receipt.get_str("runId").is_ok_and(proofs::decimal)
            && (receipt.get_i64("runAttempt").is_ok_and(|n| n > 0)
                || receipt.get_i32("runAttempt").is_ok_and(|n| n > 0)),
        sha(merge)
            && receipt
                .get_str("pullRequestNumber")
                .is_ok_and(proofs::decimal),
    ) {
        return Err(MISSING);
    }
    let id = row.get_str("problemId").map_err(|_| MISSING)?;
    Ok(Claim {
        key: doc! {"_id":format!("{id}:{proof}:{merge}:{solver}:{digest}"),"problemId":id,
        "solver":solver,"proofSha":proof,"digest":digest,"mergeSha":merge},
        solver: solver.into(),
        proof_sha: proof.into(),
        digest: digest.into(),
    })
}

// verus-boundary ca4346829587db3c2f8b48dbce01b79af7c42e558e2381729576767069ca8925 Read the ready problem's published evidence and resolve the solver's browser binding.
async fn context(
    app: &App,
    id: &str,
    headers: &HeaderMap,
    writing: bool,
) -> Result<(Claim, Option<String>)> {
    let mut filter = published_evidence();
    filter.extend(problem_identifier_filter(id).ok_or(MISSING)?);
    let collection = app.public_problems.evidence_collection(&app.store).await?;
    let row = collection
        .find_one(filter)
        .projection(doc! {"problemId":1,"publicEvidence":1,"tags":1,"target.digest":1})
        .max_time(MAX_TIME)
        .await?
        .ok_or(MISSING)?;
    let claim = claim(&row)?;
    let mut actor = None;
    if writing || headers.contains_key("x-chrono-expected-subject") {
        let (browser, session) = auth::verified_browser_session(app, headers)?;
        if writing {
            browser.origin(headers)?;
        }
        actor = app.github.binding(&session).await?.map(|b| b.github_id);
    }
    Ok((claim, actor))
}

// verus-boundary 5ca7ec13f1658b5e905a3ea9515b05d709385738a970e0f6d182ea531e448f8b Redact the solver's draft DOI and apply note_visible before serializing a draft.
fn view(solver: bool, actor: Option<&String>, note: Option<Note>) -> View {
    let mut note = note.filter(|n| policy::note_visible(solver, n.shared));
    let invited = actor.is_some_and(|id| note.as_ref().is_some_and(|n| n.invited.contains(id)));
    let can_credit =
        policy::note_can_credit(note.as_ref().is_some_and(|n| n.shared), invited, solver);
    let credited =
        can_credit && actor.is_some_and(|id| note.as_ref().is_some_and(|n| n.authors.contains(id)));
    if !solver {
        if let Some(public) = &mut note {
            public.reserved_doi = None;
            public.invited.clear();
        }
    }
    View {
        solver,
        note,
        can_credit,
        credited,
    }
}

#[utoipa::path(get,path="/api/v1/problems/{problemId}/note",operation_id="readResolutionNote",
    params(("problemId"=String,Path)),responses((status=200,body=View,description="Public manuscript or solver's private draft"),(status=404,description="No eligible first solution")))]
// verus-boundary fdca006041651f123057e8d26553788af72db9313c4b0767f42209704fc3ebcb Read the keyed manuscript with majority read concern.
pub(super) async fn read(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<View>> {
    let (claim, actor) = context(&app, &id, &headers, false).await?;
    let solver = actor.as_ref() == Some(&claim.solver);
    let note = app
        .store
        .durable_collection(NOTES)
        .clone_with_type::<Note>()
        .find_one(claim.key)
        .await?;
    Ok(Json(view(solver, actor.as_ref(), note)))
}

// verus-boundary 44b114afdfe3432f25dfd563d6c1dce2c7400aded9c44c4dc8aa21391edf6cec Apply note_edit to the authenticated actor, the pinned evidence, trimmed fields and parsed Zenodo identifier.
fn update(claim: &Claim, solver: bool, edit: Edit) -> Result<(Document, Note)> {
    if !solver {
        return Err(DENIED);
    }
    let title = edit.title.trim();
    if !policy::note_invites(
        edit.invited.iter().all(|id| proofs::decimal(id)),
        edit.invited.contains(&claim.solver),
        edit.invited.len(),
        edit.invited.iter().collect::<HashSet<_>>().len(),
    ) {
        return Err(INVALID);
    }
    let text = edit.text.trim();
    let doi = edit
        .reserved_doi
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let same = edit.proof_sha == claim.proof_sha && edit.digest == claim.digest;
    if !policy::note_edit(
        solver,
        same,
        title.len(),
        text.len(),
        doi.is_none_or(|s| {
            s.strip_prefix("10.5281/zenodo.")
                .is_some_and(proofs::decimal)
        }),
    ) {
        return Err(if same { INVALID } else { STALE });
    }
    let mut key = claim.key.clone();
    if let Some(revision) = edit.revision {
        key.insert("revision", revision);
    } else {
        key.insert("revision", doc! {"$exists":false});
    }
    Ok((
        key,
        Note {
            invited: edit.invited,
            authors: vec![claim.solver.clone()],
            title: title.into(),
            text: text.into(),
            shared: edit.shared,
            reserved_doi: doi.map(str::to_owned),
            revision: uuid::Uuid::new_v4().to_string(),
        },
    ))
}

#[utoipa::path(put,path="/api/v1/problems/{problemId}/note",operation_id="editResolutionNote",
    params(("problemId"=String,Path)),request_body=Edit,responses((status=200,body=View,description="Saved manuscript"),
    (status=400,description="Invalid note"),(status=403,description="Only the accepted solver can write"),(status=409,description="Evidence or revision changed")))]
// verus-boundary b7fcb266b31251edaaba83f18fe75cd98e7b6eba1defb15c8766fcd7f3812bc5 Compare and set one durable MongoDB manuscript. A first-write collision must reload the existing revision.
pub(super) async fn write(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(edit): Json<Edit>,
) -> Result<Json<View>> {
    let (claim, actor) = context(&app, &id, &headers, true).await?;
    let solver = actor.as_ref() == Some(&claim.solver);
    let create = edit.revision.is_none();
    let (key, note) = update(&claim, solver, edit)?;
    let collection = app.store.durable_collection(NOTES);
    app.store
        .note_index
        .get_or_try_init(|| async {
            collection
                .create_index(
                    IndexModel::builder()
                        .keys(doc! {"authors":1,"shared":1,"problemId":1})
                        .build(),
                )
                .await
                .map(|_| ())
        })
        .await?;
    let mut replacement = claim.key;
    replacement.extend(doc! {
        "title":&note.title,"text":&note.text,"revision":&note.revision,"shared":note.shared,
        "reservedDoi":&note.reserved_doi,"invited":&note.invited,"authors":&note.authors
    });
    match collection
        .replace_one(key, replacement)
        .upsert(create)
        .await
    {
        Ok(r) if r.matched_count == 1 || r.upserted_id.is_some() => {
            Ok(Json(view(solver, actor.as_ref(), Some(note))))
        }
        Ok(_) => Err(STALE),
        Err(e) if store::duplicate_key(&e) => Err(STALE),
        Err(e) => Err(e.into()),
    }
}

#[utoipa::path(get,path="/api/v1/contributors/{githubId}/notes",operation_id="listResolutionNotes",
    params(("githubId"=String,Path),("after"=Option<String>,Query)),responses((status=200,body=Vec<Listing>,description="Up to 20 public papers, ordered by problem ID")))]
// verus-boundary 42c659489b7ef7578e12d15533e158c0dbfbe018e317f1330db916826ab533d7 Join public notes to the current catalog and return only listings matching the current claim.
pub(super) async fn profile(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(page): Query<Page>,
) -> Result<Json<Vec<Listing>>> {
    if !proofs::decimal(&id)
        || page
            .after
            .as_deref()
            .is_some_and(|s| !crate::problem_ids::valid(s))
    {
        return Err(INVALID);
    }
    let mut filter = doc! {"authors":&id,"shared":true};
    if let Some(after) = page.after {
        filter.insert("problemId", doc! {"$gt":after});
    }
    let catalog = app.public_problems.evidence_collection(&app.store).await?;
    let mut cursor=app.store.durable_collection(NOTES).aggregate([
        doc!{"$match":filter},doc!{"$sort":{"problemId":1}},
        doc!{"$lookup":{"from":catalog.name(),"localField":"problemId","foreignField":"problemId",
            "pipeline":[{"$match":published_evidence()},{"$project":{"problemId":1,"publicEvidence":1,"target.digest":1,"tags":1}}],"as":"source"}},
        doc!{"$unwind":"$source"},
        doc!{"$project":{"problemId":1,"title":1,"proofSha":1,"source":1}}
    ]).max_time(MAX_TIME).await?;
    let mut rows = Vec::new();
    while let Some(row) = cursor.try_next().await? {
        let Ok(current) = claim(row.get_document("source").map_err(|_| INVALID_RECORD)?) else {
            continue;
        };
        if current.key.get("_id") != row.get("_id") {
            continue;
        }
        rows.push(mongodb::bson::deserialize_from_document(row).map_err(|_| INVALID_RECORD)?);
        if rows.len() == 20 {
            break;
        }
    }
    Ok(Json(rows))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Credit {
    revision: String,
    accept: bool,
}

#[utoipa::path(put,path="/api/v1/problems/{problemId}/note/credit",operation_id="confirmNoteCredit",
    params(("problemId"=String,Path)),request_body=Credit,responses((status=200,body=View,description="Coauthor profile preference for this revision"),(status=409,description="Stale or unavailable invitation")))]
// verus-boundary f0508cabcb81f8bd6adc9530ccceb8c8f30f0bccec960abf6d1ad2ee343911a0 Atomically match the invited bound identity and published revision, then add or remove that identity alone.
pub(super) async fn credit(
    State(app): State<App>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Json(input): Json<Credit>,
) -> Result<Json<View>> {
    let (claim, actor) = context(&app, &id, &headers, true).await?;
    let actor = actor.ok_or(DENIED)?;
    let mut key = claim.key;
    key.extend(doc! {"revision":input.revision,"shared":true,"invited":&actor});
    let operation = if input.accept {
        doc! {"$addToSet":{"authors":&actor}}
    } else {
        doc! {"$pull":{"authors":&actor}}
    };
    let result = app
        .store
        .durable_collection(NOTES)
        .clone_with_type::<Note>()
        .find_one_and_update(key, operation)
        .return_document(mongodb::options::ReturnDocument::After)
        .await?
        .ok_or(STALE)?;
    Ok(Json(view(false, Some(&actor), Some(result))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_requires_the_matched_solver_and_a_current_revision() {
        let mut row = doc! {"problemId":"p","target":{"digest":"d"},
        "tags":[{"category":"form","key":"conjecture"}],
        "publicEvidence":{"status":"disproved","acceptedProof":{"author":{"githubId":"42"},"verdict":"disproved","proofSha":"a".repeat(40),"mergeSha":"b".repeat(40),"pullRequestNumber":"3","runId":"25","runAttempt":2_i64}}};
        let key = claim(&row).unwrap();
        let input = || Edit {
            invited: vec![],
            title: " A disproof ".into(),
            text: " argument ".into(),
            proof_sha: "a".repeat(40),
            digest: "d".into(),
            reserved_doi: Some("10.5281/zenodo.111".into()),
            revision: Some("before".into()),
            shared: false,
        };
        assert!(update(&key, false, input()).is_err());
        assert!(update(
            &key,
            true,
            Edit {
                proof_sha: "b".repeat(40),
                ..input()
            }
        )
        .is_err());
        assert!(update(
            &key,
            true,
            Edit {
                reserved_doi: Some("10.5281/zenodo.bad".into()),
                ..input()
            }
        )
        .is_err());
        let (filter, note) = update(&key, true, input()).unwrap();
        assert_eq!(filter.get_str("revision").unwrap(), "before");
        assert_ne!(note.revision, "before");
        assert!(view(false, None, Some(note)).note.is_none());
        let (_, public) = update(
            &key,
            true,
            Edit {
                shared: true,
                ..input()
            },
        )
        .unwrap();
        let public = view(false, None, Some(public)).note.unwrap();
        assert_eq!(public.title, "A disproof");
        assert!(public.reserved_doi.is_none());
        row.insert(
            "tags",
            vec![doc! {"category":"form","key":"proved-in-source"}],
        );
        assert!(claim(&row).is_err());
    }
}
