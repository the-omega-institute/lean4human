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

// verus-boundary a3dcb5e871ed7943c7e4a3d5dfc32a255c45450fc4a87e93ba1d8b9d95882417 Save the registered main push before acknowledging GitHub. Redelivery keeps the exact existing release.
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
        // Revalidate links after a rerun, preserving a completed publication.
        releases
            .update_one(
                doc! {"_id":&key,"$or":[
                    {"attempt":{"$lt":attempt}},
                    {"attempt":attempt,"queued":false,"state":{"$in":["waiting","failed"]}}
                ]},
                doc! {"$set":{"queued":true,"attempt":attempt}},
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

// verus-boundary 4fd7ac291e0e1051817c3e134ffbc573928375116e1e64da296a50c0e97784a8 Recover or pin the verified predecessor in the same topic and registry before accepting a new version.
async fn intake(app: &App, row: &Document) -> Result<&'static str> {
    let field = |k: &str| row.get_str(k).map_err(|_| INVALID);
    let problem = field("problem")?;
    let repo = field("repo")?.parse().map_err(|_| INVALID)?;
    let commit = field("commit")?;
    let run = field("run")?.parse().map_err(|_| INVALID)?;
    let attempt = row.get_i64("attempt").map_err(|_| INVALID)?;
    let (_, version) =
        solution_paper::refresh_links(app, problem, Some((repo, commit, run, attempt))).await?;
    if row.contains_key("batch") {
        return Ok("submitted");
    }
    if app.zenodo.is_none() || field("state")? == "files_only" {
        return Ok("files_only");
    }
    let (mut work, tex) = solution_paper::github_paper(app, version).await?;
    if !byline(&mut work, &tex)? {
        return Ok("files_only");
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
    let id = super::save_edition(app, receipt).await?;
    let batch = accept(app, owner, vec![id]).await?;
    app.store
        .durable_collection(RELEASES)
        .update_one(doc! {"_id":field("_id")?}, doc! {"$set":{"batch":batch}})
        .await?;
    Ok("submitted")
}

// verus-boundary 755959015fab63af6661f468487def7fddb490efd066d6f2d11486ccd0bd833a Drain signed release notices, keeping the inbox durable until batch acceptance. Concurrent workers converge on the same receipt.
pub(crate) async fn drain(app: &App) -> Result<()> {
    let collection = app.store.durable_collection(RELEASES);
    let mut rows = collection
        .find(doc! {"origin":site(app)?,"queued":true})
        .sort(doc! {"createdAt":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        let id = row.get_str("_id").map_err(|_| INVALID)?;
        let state = match intake(app, &row).await {
            Ok(state) => state,
            Err(e) if e.0 == StatusCode::NOT_FOUND => "waiting",
            Err(e) => {
                tracing::warn!(
                    event = "zenodo_release_intake_failed",
                    release = id,
                    code = e.1
                );
                "failed"
            }
        };
        let mut filter =
            doc! {"_id":id,"queued":true,"attempt":row.get_i64("attempt").map_err(|_|INVALID)?};
        if state == "waiting" && !row.contains_key("proofSeen") {
            // Acceptance may race the read above. Leave its new wakeup intact.
            filter.insert("proofSeen", doc! {"$exists":false});
        }
        tracing::info!(event = "zenodo_release_intake", release = id, state);
        collection
            .update_one(filter, doc! {"$set":{"queued":false,"state":state}})
            .await?;
    }
    Ok(())
}
