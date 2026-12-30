//! The GitHub workflow is the intake. No browser principal or account binding is involved.
use super::*;
use summer::tracing::Instrument as _;

pub(super) const RELEASES: &str = "zenodoReleases";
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
    #[serde(default, deserialize_with = "given_name")]
    given: Option<String>,
    family: String,
    orcid: Option<String>,
    affiliation: Option<String>,
    contribution: String,
}

// Missing is intentional. A present null is a malformed declaration.
// verus-boundary 41d43a38f3f02b556006d09da0a79a42f9b70601d7f97e6eeacf8efc71a0c240 Invoke Serde's string deserializer only for a present given name.
fn given_name<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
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

// verus-boundary e6bf990127a6b59d8545b3d1aa237df5709b09ba4f484bf1b5763275ff6c102f Parse the single explicit joint publication instruction in the verified Git blob without interpreting TeX or trusting it for routing.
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
        let mut person = json!({"type":"personal","family_name":p.family});
        if let Some(given) = p.given {
            person["given_name"] = Value::String(given);
        }
        let (display, _) = rdm::metadata::personal_names(&person).map_err(|_| INVALID)?;
        let mut author = json!({"name":display});
        let mut creator = json!({"person_or_org":person});
        if let Some(id) = p.orcid {
            if !rdm::metadata::unique_orcid(&mut seen, &id) {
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
    work["authorship"] = json!({"track":"joint","contributions":credits,
    "corresponding_author":0,"ai_use":note.ai_use});
    work["license"] = json!("CC-BY-4.0");
    work["doi"] = Value::Null;
    Ok(true)
}

// verus-boundary 301caf9ea436879e0b19d636d72f53234b019a1a50b5e4e8d511b0a21e13093b Save the registered main push before acknowledging GitHub. Redelivery keeps the exact existing release.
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
                doc! {"$set":{"queued":true,"attempt":attempt},"$currentDate":{"requeuedAt":true},
                "$unset":{"retryAt":"","retryManifest":"","retryService":"","retryCount":""}},
            )
            .await?;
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

// verus-boundary 7669a704ecf7a23b9b8ca5ecb08d6408d55e19c61575e51ec6b22c5b4d7b46c2 Use the signed release and manifest for intake. Only actual GitHub deliveries can supply evidence to the legacy grant migration.
async fn intake(app: &App, row: &mut Document) -> Result<Option<String>> {
    let field = |k: &str| row.get_str(k).map_err(|_| INVALID);
    let problem = field("problem")?;
    let repo = field("repo")?.parse().map_err(|_| INVALID)?;
    let commit = field("commit")?;
    let run = field("run")?.parse().map_err(|_| INVALID)?;
    let attempt = row.get_i64("attempt").map_err(|_| INVALID)?;
    let expected = row.get_str("retryManifest").ok();
    let (paper, version) =
        solution_paper::refresh_links(app, problem, Some((repo, commit, run, attempt)), expected)
            .await?;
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
    let origin = field("origin")?.to_owned();
    row.insert("retryManifest", paper.manifest_sha256);
    let owner = source_key(&work);
    let series = ledger::lineage(app, &work).await?;
    work["current_version"] = series["version"].clone();
    if !series["previous"].is_null() {
        work["previous_record"] = series["previous"].clone();
        work["parent_record"] = series["parent"].clone();
    }
    let evidence = rdm::digest(&json!([origin, &work]));
    let receipt = Receipt::agent(
        site(app)?,
        owner.clone(),
        Approval {
            work,
            evidence,
            consent_revision: None,
            single_edition: None,
        },
    )?;
    // Timers are never evidence of a signed redelivery for legacy grant takeover.
    let signed = (row.get_bool("queued").ok() == Some(true)).then_some(&*row);
    let id = super::save_edition(app, receipt, signed).await?;
    accept(app, owner, vec![id]).await.map(Some)
}

// verus-boundary 7e3675a790c04751198194a5e6e4a3e07ecc7733c040c0a9b24d52b6ec0f1342 Apply zenodo_intake_delay and save the batch or manifest-bound retry in the same conditional MongoDB update.
pub(super) async fn finish(
    app: &App,
    row: &Document,
    result: Result<Option<String>>,
) -> Result<()> {
    let id = row.get_str("_id").map_err(|_| INVALID)?;
    let mut filter =
        doc! {"_id":id,"origin":site(app)?,"attempt":row.get_i64("attempt").map_err(|_|INVALID)?};
    let mut changes = doc! {"queued":false};
    let automatic = row.get_bool("queued").ok() == Some(false);
    let retries = row
        .get_i64("retryCount")
        .unwrap_or(0)
        .saturating_add(i64::from(automatic));
    let mut clear = doc! {"retryAt":"","failureCode":""};
    let mut delay = 0;
    let mut reason = None;
    if automatic {
        changes.insert("retryCount", retries);
    }
    let state = if let Ok(Some(batch)) = result.as_ref() {
        filter.insert(
            "$or",
            vec![doc! {"batch":{"$exists":false}}, doc! {"batch":batch}],
        );
        changes.insert("batch", batch);
        "submitted"
    } else {
        filter.insert("queued", !automatic);
        if automatic {
            filter.insert("retryAt", row.get_datetime("retryAt").map_err(|_| INVALID)?);
            filter.insert("state", "failed");
        }
        if let Ok(batch) = row.get_str("batch") {
            filter.insert("batch", batch);
            "submitted"
        } else {
            filter.insert("batch", doc! {"$exists":false});
            match result {
                Ok(_) => "files_only",
                Err(e) if !automatic && e.0 == StatusCode::NOT_FOUND => {
                    if !row.contains_key("proofSeen") {
                        filter.insert("proofSeen", doc! {"$exists":false});
                    }
                    "waiting"
                }
                Err(e) => {
                    reason = Some(e.1);
                    clear.remove("failureCode");
                    changes.insert("failureCode", e.1);
                    changes.insert("retryCount", retries);
                    let pin = row.get_str("retryManifest").ok().zip(app.zenodo.as_ref());
                    delay = policy::zenodo_intake_delay(
                        e.1 == UNAVAILABLE.1
                            || e.1 == "zenodo_previous_unresolved"
                            || (automatic
                                && matches!(
                                    e.1,
                                    "solution_paper_unavailable" | "database_unavailable"
                                )),
                        pin.is_some(),
                        retries,
                    );
                    if let Some((manifest, oauth)) = pin.filter(|_| delay > 0) {
                        clear.remove("retryAt");
                        changes.insert(
                            "retryAt",
                            DateTime::from_millis(
                                DateTime::now().timestamp_millis() + delay * 1000,
                            ),
                        );
                        changes.insert("retryManifest", manifest);
                        changes.insert("retryService", &oauth.origin);
                    }
                    "failed"
                }
            }
        }
    };
    changes.insert("state", state);
    if state == "submitted" {
        clear.extend(doc! {"grantObservation":"","grantSeenAt":"","refusedInitial":""});
    }
    if delay == 0 {
        clear.extend(doc! {"retryManifest":"","retryService":""});
    }
    let mut update = doc! {"$set":changes};
    if !clear.is_empty() {
        update.insert("$unset", clear);
    }
    let saved = app
        .store
        .durable_collection(RELEASES)
        .update_one(filter, update)
        .await?;
    if saved.matched_count == 1 {
        if let Some(code) = reason {
            tracing::warn!(
                event = "zenodo_release_intake_failed",
                release = id,
                code,
                retries,
                retry_in_seconds = delay
            );
        }
        tracing::info!(
            event = "zenodo_release_intake",
            release = id,
            state,
            automatic,
            retries,
            batch = result.as_ref().ok().and_then(|b| b.as_deref())
        );
    } else if automatic {
        tracing::info!(
            event = "zenodo_retry_skipped",
            release = id,
            reason = "superseded"
        );
    }
    Ok(())
}

// verus-boundary b08186fd1557a1a3dee3eca167696dab8e6bd927cab8e6d89a3c65e50fa9859e Drain signed release notices, keeping the inbox durable until batch acceptance. Concurrent workers converge on the same receipt.
pub(crate) async fn drain(app: &App) -> Result<()> {
    let collection = app.store.durable_collection(RELEASES);
    let mut rows = collection
        .find(doc! {"origin":site(app)?,"queued":true})
        .sort(doc! {"createdAt":1})
        .await?;
    while let Some(mut row) = rows.try_next().await? {
        let span = tracing::info_span!("zenodo_intake", release = row.get_str("_id").ok());
        let result = intake(app, &mut row).instrument(span).await;
        finish(app, &row, result).await?;
    }
    Ok(())
}

// verus-boundary e454d99841d5043735229f52c705f264fdb6eef8c9ad4a35f4fa5669fcbaf26f Backfill the missing failure classification from #2116 for the exact production release and original manifest.
pub(super) async fn seed_legacy(app: &App) -> Result<()> {
    let origin = site(app)?;
    if origin != "https://lean4human.org"
        || app
            .zenodo
            .as_ref()
            .is_none_or(|oauth| oauth.origin != "https://zenodo.org")
    {
        tracing::info!(
            event = "zenodo_retry_skipped",
            reason = "other_site_or_service"
        );
        return Ok(());
    }
    let id = "1512891115:94eb375db9738d7a065d5d3cb8f16046d56d966c";
    let inbox = app.store.durable_collection(RELEASES);
    let expected = doc! {
        "_id":id, "origin":origin, "state":"failed","queued":false,"batch":{"$exists":false},
        "problem":"L4H-20261226-183311-9220-DegreeThreeCommonSumOfSquaresMultiplier",
        "repo":"1512891115","commit":"94eb375db9738d7a065d5d3cb8f16046d56d966c",
        "run":"52030444925","attempt":1i64,"retryAt":{"$exists":false},"failureCode":{"$exists":false},
        "retryCount":{"$exists":false},"requeuedAt":{"$exists":false},
    };
    let seeded = inbox
        .update_one(
            expected.clone(),
            doc! {"$set":{"failureCode":UNAVAILABLE.1,"retryCount":0i64,
            "retryManifest":"aa5aada719647009292c3964de8863022b79975ae95b8be9c99410694df1cf06",
            "retryService":"https://zenodo.org","retryAt":DateTime::from_millis(0)}},
        )
        .await?;
    if seeded.matched_count == 1 {
        tracing::info!(
            event = "zenodo_retry_scheduled",
            release = id,
            reason = "verified_legacy_outage"
        );
    } else {
        // This read describes the current row after a miss, including a competing
        // replica's success. It must never authorize a write or block other work.
        let row = inbox
            .find_one(doc! {"_id":id,"origin":origin})
            .projection(doc! {"problem":1,"repo":1,"commit":1,"run":1,"attempt":1,
            "batch":1,"state":1,"queued":1,"requeuedAt":1,"failureCode":1,
            "retryAt":1,"retryCount":1})
            .await;
        let changed = |row: &Document, field: &str| row.get(field) != expected.get(field);
        let reason = match &row {
            Err(_) => "read_failed",
            Ok(None) => "missing",
            Ok(Some(r)) if r.contains_key("batch") => "batch_exists",
            Ok(Some(r))
                if ["failureCode", "retryAt", "retryCount"]
                    .iter()
                    .any(|k| r.contains_key(*k)) =>
            {
                "classified"
            }
            Ok(Some(r)) if ["problem", "repo", "commit"].iter().any(|k| changed(r, k)) => {
                "identity_changed"
            }
            Ok(Some(r)) if changed(r, "run") => "run_changed",
            Ok(Some(r)) if changed(r, "attempt") => "attempt_changed",
            Ok(Some(r)) if changed(r, "state") => "not_failed",
            Ok(Some(r)) if changed(r, "queued") => "not_idle",
            Ok(Some(r)) if r.contains_key("requeuedAt") => "redelivered",
            Ok(Some(_)) => "row_changed",
        };
        tracing::info!(event = "zenodo_retry_skipped", release = id, reason);
    }
    Ok(())
}

// verus-boundary e560a722eeeada6d7ec9a40979174cef8e2ec4e05e021e6893d3077a4966b67a Atomically defer the oldest due release for crash recovery. This timestamp fences inbox work only, never grants or publication journal writes.
pub(super) async fn claim_due(app: &App) -> Result<Option<Document>> {
    let Some(oauth) = &app.zenodo else {
        return Ok(None);
    };
    let now = DateTime::now();
    let row = app.store.durable_collection(RELEASES).find_one_and_update(doc!{
        "origin":site(app)?, "retryService":&oauth.origin, "state":"failed", "queued":false,
        "batch":{"$exists":false}, "retryAt":{"$lte":now},
        "$expr":{"$lte":["$retryAt","$$NOW"]},
        "retryCount":{"$gte":0i64,"$lt":12i64,"$type":"long"},
        "retryManifest":{"$regex":"^[a-f0-9]{64}$"},
        "failureCode":{"$in":[UNAVAILABLE.1,"solution_paper_unavailable","database_unavailable","zenodo_previous_unresolved"]},
    }, vec![doc!{"$set":{"retryAt":{"$add":["$$NOW",300_000]}}}])
        .sort(doc!{"retryAt":1})
        .max_time(std::time::Duration::from_secs(3))
        .return_document(mongodb::options::ReturnDocument::After).await?;
    Ok(row)
}

// verus-boundary df9b35a3104ed8817278ae46c10b8aadbdcaf3640f302f8656ab106090646c8e Run one database claim through the original intake path without creating a delivery or changing its authorization evidence.
pub(crate) async fn retry_due(app: &App) -> Result<()> {
    let Some(mut row) = claim_due(app).await? else {
        return Ok(());
    };
    let id = row.get_str("_id").map_err(|_| INVALID)?;
    tracing::info!(
        event = "zenodo_retry_claimed",
        release = id,
        run = row.get_str("run").ok(),
        attempt = row.get_i64("attempt").ok(),
        retry = row.get_i64("retryCount").unwrap_or(0) + 1,
        reason = row.get_str("failureCode").ok()
    );
    let span = tracing::info_span!("zenodo_intake", release = id);
    let result = intake(app, &mut row).instrument(span).await;
    if let Err(e) = finish(app, &row, result).await {
        tracing::warn!(
            event = "zenodo_retry_finish_failed",
            release = row.get_str("_id").ok(),
            code = e.1
        );
        return Err(e);
    }
    Ok(())
}
