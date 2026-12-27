//! The GitHub workflow is the intake. No browser principal or account binding is involved.
use super::*;

const RELEASES: &str = "zenodoReleases";
pub(crate) const MARKER: &str = "% Lean4Human-Zenodo-v1 ";

// verus-boundary 7cc2c6e2f17645f593d95fc2f627aa63ac4c272b4a8cc4fd11b7deca461cf8a4 Only look for a legacy record when this release has no active or completed platform publication.
pub(crate) async fn legacy_lookup(app: &App, repo: u64, commit: &str) -> Result<bool> {
    let pending = app.store.durable_collection(RELEASES)
        .find_one(doc! {"_id": format!("{repo}:{commit}"), "origin": site(app)?, "state":{"$ne":"files_only"}})
        .projection(doc! {"_id":1})
        .await?;
    Ok(pending.is_none())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Person {
    given: String,
    family: String,
    orcid: Option<String>,
    affiliation: Option<String>,
    contribution: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    title: String,
    r#abstract: String,
    authors: Vec<Person>,
    project_contribution: String,
    ai_use: String,
}

// verus-boundary 761957c6f2463df339230dceef58a169d8ac46e154bd2e78d6c9517c6f97230c Domain-separate signed GitHub submissions from login identities using immutable repository and pull identifiers.
pub(crate) fn source_key(work: &Value) -> String {
    auth::sha256(
        &json!([
            "lean4human.github-release.v1",
            work["repository_id"],
            work["github_pull"],
            work["github_submitter"],
            work["commit"]
        ])
        .to_string(),
    )
}

// verus-boundary 3944483cf22ad7c90190858a26014dd0e852eefcfb2749b832c33492e3933fb3 Parse the single explicit joint publication instruction in the verified Git blob without interpreting TeX or trusting it for routing.
pub(super) fn byline(work: &mut Value, tex: &[u8]) -> Result<bool> {
    let text = std::str::from_utf8(tex).map_err(|_| INVALID)?;
    let mut lines = text.lines().filter_map(|s| s.strip_prefix(MARKER));
    let Some(line) = lines.next() else {
        return Ok(false);
    };
    if lines.next().is_some()
        || !line.starts_with('{')
        || line.len() > 65536
        || !text
            .trim_end()
            .ends_with(&format!("{MARKER}{}", line.trim_end()))
    {
        return Err(INVALID);
    }
    let note: Note = serde_json::from_str(line).map_err(|_| INVALID)?;
    if note.authors.is_empty() || note.authors.len() > 99 {
        return Err(INVALID);
    }
    let mut authors = Vec::new();
    let mut creators = Vec::new();
    let mut credits = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in note.authors {
        let mut author = json!({"name":format!("{} {}",p.given,p.family)});
        let mut creator = json!({"person_or_org":{"type":"personal","given_name":p.given,"family_name":p.family}});
        if let Some(id) = p.orcid {
            if crate::papers::orcid(&id).as_ref() != Some(&id) || !seen.insert(id.clone()) {
                return Err(INVALID);
            }
            author["orcid"] = json!(id);
            creator["person_or_org"]["identifiers"] = json!([{"scheme":"orcid","identifier":id}]);
        }
        if let Some(affiliation) = p.affiliation {
            author["affiliation"] = json!(affiliation);
            creator["affiliations"] = json!([{"name":affiliation}]);
        }
        authors.push(author);
        creators.push(creator);
        credits.push(p.contribution);
    }
    let team = "The Omega Institute";
    let affiliation = "A project of ChronoAI Pte. Ltd., Singapore";
    authors.push(json!({"name":team,"affiliation":affiliation}));
    creators.push(json!({"person_or_org":{"type":"organizational","name":team},"affiliations":[{"name":affiliation}]}));
    credits.push(note.project_contribution);
    work["title"] = json!(note.title);
    work["abstract_text"] = json!(note.r#abstract);
    work["authors"] = json!(authors);
    work["creators"] = json!(creators);
    work["authorship"] = json!({"track":"joint","authors_approved":true,"contributions":credits,
    "corresponding_author":0,"ai_use":note.ai_use});
    work["license"] = json!("CC-BY-4.0");
    work["doi"] = Value::Null;
    work["authorize_publication"] = json!(true);
    work["authorize_zenodo"] = json!(true);
    Ok(true)
}

// verus-boundary 77e3dccbda01f138cbbbfc7e7975ee6f986895cd2d4bf6b71659c8d59ce0a7e5 Save the registered main push before acknowledging GitHub. Redelivery keeps the exact existing release.
pub(crate) async fn received(
    app: &App,
    problem: &str,
    repo: u64,
    commit: &str,
    run: u64,
    attempt: i64,
) -> Result<()> {
    let origin = site(app)?;
    let key = format!("{repo}:{commit}");
    let releases = app.store.durable_collection(RELEASES);
    let result = releases.update_one(
        doc!{"_id":&key,"origin":origin,"problem":problem,"run":run.to_string()},
        doc!{"$setOnInsert":{"queued":true,"state":"waiting","commit":commit,"repo":repo.to_string(),
            "createdAt":DateTime::now(),"attempt":attempt}},
    ).upsert(true).await?;
    if result.upserted_id.is_none() {
        // #2107: the old client did not save its HTTP 403. The deployment
        // log binds the sole unbound exchange to this failed delivery. Match
        // both database timestamps before requeueing replaces the second.
        if policy::zenodo_refused_delivery(
            origin == "https://lean4human.org",
            key == "1490760938:b8bac7e21dec068696f31f7951c97708cf346664",
            run,
            attempt,
        ) {
            if let Some(digest) = grant::refused_initial(app).await? {
                let bound = releases.update_one(doc!{
                    "_id":&key,"origin":origin,"run":run.to_string(),"attempt":attempt,
                    "state":"failed","queued":false,"batch":{"$exists":false},
                    "refusedInitial":{"$exists":false},"grantObservation":{"$regex":"^[a-f0-9]{64}$"},
                    "grantSeenAt":{"$gte":DateTime::from_millis(1798327415000),"$lt":DateTime::from_millis(1798327422000)},
                    "requeuedAt":{"$gte":DateTime::from_millis(1798327432000),"$lt":DateTime::from_millis(1798327439000)},
                },doc!{"$set":{"refusedInitial":digest}}).await?;
                if bound.matched_count == 1 {
                    tracing::info!(event = "zenodo_refusal_bound", release = key.as_str());
                }
            }
        }
        // Revalidate links after a rerun, preserving a completed publication.
        releases
            .update_one(
                doc! {"_id":&key,"$or":[
                    {"attempt":{"$lt":attempt}},
                    {"attempt":attempt,"queued":false,"state":{"$in":["waiting","failed"]}}
                ]},
                doc! {"$set":{"queued":true,"attempt":attempt},"$currentDate":{"requeuedAt":true}},
            )
            .await?;
        if let Some(row) = releases
            .find_one(doc! {"_id":&key,"state":"submitted"})
            .await?
        {
            if let Ok(batch) = row.get_str("batch") {
                app.store
                    .durable_collection(BATCHES)
                    .update_one(
                        doc! {"_id":batch,"origin":origin,"done":{"$ne":true},"platform":true},
                        doc! {"$set":{"queued":true}},
                    )
                    .await?;
            }
        }
    }
    app.zenodo_wakeup.notify_one();
    Ok(())
}

// verus-boundary 4d10855e45b8d1102e8a4d6d2a86a5e28d2a67ca2ef2c921fb6e67749782a8b4 Wake only a previously received release for this exact merge if proof projection arrived after the PDF.
pub(crate) async fn proof_ready(app: &App, problem: &str, merge: &str) -> Result<()> {
    let Ok(origin) = site(app) else { return Ok(()) };
    let result = app
        .store
        .durable_collection(RELEASES)
        .update_one(
            doc! {"origin":origin,"problem":problem,"commit":merge,"state":"waiting"},
            doc! {"$set":{"queued":true,"proofSeen":true}},
        )
        .await?;
    if result.matched_count != 0 {
        app.zenodo_wakeup.notify_one();
    }
    Ok(())
}

// verus-boundary 328a71855cf8fe5475b408fab51dc64e2fa683fac00c4d4ce79adf7140b18eb4 Bind the old initial claim to a validated release attempt and require a later failed redelivery beyond the old HTTP deadline, using the database clock.
pub(super) async fn observed_claim(
    app: &App,
    row: &Document,
    key: &str,
    generation: &str,
    timeout: std::time::Duration,
) -> Option<bool> {
    let origin = site(app).ok()?;
    let id = row.get_str("_id").ok()?;
    let run = row.get_str("run").ok()?;
    let attempt = row.get_i64("attempt").ok()?;
    let witness = rdm::digest(&json!([origin, id, run, attempt, key, generation]));
    let releases = app.store.durable_collection(RELEASES);
    let mut filter = doc! {"_id":id,"origin":origin,"run":run,"attempt":attempt,"queued":true,"batch":{"$exists":false}};
    if row.get_str("grantObservation").ok() != Some(&witness) {
        filter.insert("grantObservation", doc! {"$ne":&witness});
        let seen = releases
            .update_one(
                filter,
                doc! {
                    "$set":{"grantObservation":witness},"$currentDate":{"grantSeenAt":true}
                },
            )
            .await
            .ok()?;
        if seen.matched_count == 1 {
            tracing::info!(event = "zenodo_legacy_grant_observed", release = id);
        }
        return Some(false);
    }
    if row.get_str("state").ok()? != "failed" || !row.contains_key("requeuedAt") {
        return Some(false);
    }
    let millis = i64::try_from(timeout.as_millis()).ok()?;
    filter.extend(
        doc! {"grantObservation":witness,"state":"failed","grantSeenAt":{"$type":"date"},
        "requeuedAt":row.get_datetime("requeuedAt").ok()?,
        "$expr":{"$gt":[{"$subtract":["$requeuedAt","$grantSeenAt"]},millis]}},
    );
    Some(
        releases
            .find_one(filter)
            .projection(doc! {"_id":1})
            .await
            .ok()?
            .is_some(),
    )
}

// verus-boundary 5db6f91bba8879bacbd44e7889b6f5c978152c2be2948ab3f4ec1b1010aca448 Recover or pin the verified predecessor in the same topic and registry before accepting a new version.
async fn intake(app: &App, row: &Document) -> Result<Option<String>> {
    let field = |k: &str| row.get_str(k).map_err(|_| INVALID);
    let problem = field("problem")?;
    let repo = field("repo")?.parse().map_err(|_| INVALID)?;
    let commit = field("commit")?;
    let run = field("run")?.parse().map_err(|_| INVALID)?;
    let attempt = row.get_i64("attempt").map_err(|_| INVALID)?;
    let (_, version) =
        solution_paper::refresh_links(app, problem, Some((repo, commit, run, attempt))).await?;
    if row.contains_key("batch") {
        return Ok(Some(field("batch")?.to_owned()));
    }
    if app.zenodo.is_none() || field("state")? == "files_only" {
        return Ok(None);
    }
    let (mut work, tex) = solution_paper::github_paper(app, version).await?;
    if !byline(&mut work, &tex)? {
        return Ok(None);
    }
    let owner = source_key(&work);
    let series = ledger::lineage(app, &work).await?;
    work["current_version"] = series["version"].clone();
    if !series["previous"].is_null() {
        work["previous_record"] = series["previous"].clone();
        work["parent_record"] = series["parent"].clone();
    }
    let evidence = rdm::digest(&json!([field("origin")?, &work]));
    let receipt = Receipt::agent(site(app)?, owner.clone(), Approval { work, evidence })?;
    let id = super::save_edition(app, receipt, Some(row)).await?;
    accept(app, owner, vec![id]).await.map(Some)
}

// verus-boundary 5fda2f6ec4e1c200fa36b851615b34cfb586c504b5f606e55cfa7ba0a235cd5f Attach the accepted batch and submission state together for this attempt, preserving a racing success or a new proof wakeup.
pub(super) async fn finish(
    app: &App,
    row: &Document,
    result: Result<Option<String>>,
) -> Result<()> {
    let id = row.get_str("_id").map_err(|_| INVALID)?;
    let mut filter =
        doc! {"_id":id,"origin":site(app)?,"attempt":row.get_i64("attempt").map_err(|_|INVALID)?};
    let mut changes = doc! {"queued":false};
    let state = if let Ok(Some(batch)) = result.as_ref() {
        filter.insert(
            "$or",
            vec![doc! {"batch":{"$exists":false}}, doc! {"batch":batch}],
        );
        changes.insert("batch", batch);
        "submitted"
    } else {
        filter.insert("queued", true);
        if let Ok(batch) = row.get_str("batch") {
            filter.insert("batch", batch);
            "submitted"
        } else {
            filter.insert("batch", doc! {"$exists":false});
            match result {
                Ok(_) => "files_only",
                Err(e) if e.0 == StatusCode::NOT_FOUND => {
                    if !row.contains_key("proofSeen") {
                        filter.insert("proofSeen", doc! {"$exists":false});
                    }
                    "waiting"
                }
                Err(e) => {
                    tracing::warn!(
                        event = "zenodo_release_intake_failed",
                        release = id,
                        code = e.1
                    );
                    "failed"
                }
            }
        }
    };
    changes.insert("state", state);
    let mut update = doc! {"$set":changes};
    if state == "submitted" {
        update.insert(
            "$unset",
            doc! {"grantObservation":"","grantSeenAt":"","refusedInitial":""},
        );
    }
    let saved = app
        .store
        .durable_collection(RELEASES)
        .update_one(filter, update)
        .await?;
    if saved.matched_count == 1 {
        tracing::info!(event = "zenodo_release_intake", release = id, state);
    }
    Ok(())
}

// verus-boundary 9bdf622b2cc88f929de1ca79134f12f35d5b936ed8df74710ed8c9c47517a250 Drain signed release notices, keeping the inbox durable until batch acceptance. Concurrent workers converge on the same receipt.
pub(crate) async fn drain(app: &App) -> Result<()> {
    let collection = app.store.durable_collection(RELEASES);
    let mut rows = collection
        .find(doc! {"origin":site(app)?,"queued":true})
        .sort(doc! {"createdAt":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        finish(app, &row, intake(app, &row).await).await?;
    }
    Ok(())
}
