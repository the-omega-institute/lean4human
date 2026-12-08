//! Fixed paper candidates and independent, on-behalf-of ballots in Gerrit.
use super::*;
use crate::gerrit::{Gerrit, CONFLICT};
use reqwest::Method as Verb;
const UNAVAILABLE: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "paper_review_service_unavailable",
);
const BACKEND: &str = "gerrit";
const LABEL: &str = "Paper-Review";
const REQUIREMENT: &str = "Paper-Approval";

pub(super) fn managed(row: &Document) -> bool {
    row.get_str("reviewBackend").ok() == Some(BACKEND)
}
fn field<'a>(row: &'a Document, name: &str) -> Result<&'a str> {
    row.get_str(name).map_err(|_| DATA)
}
fn service(a: &App) -> Result<&Gerrit> {
    a.gerrit.as_ref().ok_or(UNAVAILABLE)
}
fn branch(row: &Document) -> Result<String> {
    let slot = field(row, "decisionSlot")?;
    if !sha256(slot) {
        return Err(DATA);
    }
    Ok(format!("paper-{slot}"))
}
// A correction inherits only its declared predecessor's authors. Parallel authors
// remain eligible unless they contributed to this exact lineage.
pub(super) async fn authors(rounds: &Collection<Document>, row: &Document) -> Result<Vec<String>> {
    let mut authors = HashSet::from([field(row, "owner")?.to_owned()]);
    let mut seen = HashSet::new();
    let mut predecessor = row.get_str("supersedes").ok().map(str::to_owned);
    if let Ok(saved) = row.get_array("reviewAuthors") {
        for author in saved {
            authors.insert(author.as_str().ok_or(DATA)?.to_owned());
        }
        return Ok(authors.into_iter().collect());
    }
    while let Some(ref prior) = predecessor {
        if !seen.insert(prior.clone()) {
            return Err(DATA);
        }
        let previous = rounds
            .find_one(doc! {"_id":parse_id(prior)?})
            .projection(doc! {"owner":1,"supersedes":1,"reviewAuthors":1})
            .await?
            .ok_or(DATA)?;
        authors.insert(field(&previous, "owner")?.to_owned());
        if let Ok(saved) = previous.get_array("reviewAuthors") {
            for author in saved {
                authors.insert(author.as_str().ok_or(DATA)?.to_owned());
            }
            break;
        }
        predecessor = previous.get_str("supersedes").ok().map(str::to_owned);
    }
    Ok(authors.into_iter().collect())
}
async fn find_existing(a: &App, target: &str, change_id: &str) -> Result<Option<u64>> {
    let g = service(a)?;
    let query = format!("change:{change_id}");
    let found = g
        .request(&a.http, Verb::GET, &["changes"], &[("q", &query)], None)
        .await?;
    found
        .as_array()
        .ok_or(DATA)?
        .iter()
        .filter(|change| {
            change["project"] == g.project
                && change["branch"] == target
                && change["change_id"] == change_id
        })
        .map(|change| change["_number"].as_u64().ok_or(DATA))
        .collect::<Result<Vec<_>>>()
        .map(|numbers| numbers.into_iter().min())
}
async fn detail(a: &App, key: &str) -> Result<Value> {
    service(a)?
        .request(
            &a.http,
            Verb::GET,
            &["changes", key, "detail"],
            &[
                ("o", "CURRENT_REVISION"),
                ("o", "CURRENT_COMMIT"),
                ("o", "DETAILED_LABELS"),
                ("o", "SUBMIT_REQUIREMENTS"),
            ],
            None,
        )
        .await
}

fn inventory_file(row: &Document) -> Result<String> {
    let mut inventory = Document::new();
    for name in [
        "title",
        "paperIdentity",
        "sourceSha256",
        "sourceUrl",
        "points",
        "supersedes",
    ] {
        if let Some(value) = row.get(name) {
            inventory.insert(name, value.clone());
        }
    }
    serde_json::to_string(&inventory).map_err(|_| DATA)
}

// Each candidate starts at its edition's shared, immutable base. A separate branch per
// slot lets FAST_FORWARD_ONLY merge one competing child without coupling unrelated papers.
pub(super) async fn reviewed_submission(a: &App, row: &Document) -> Result<Value> {
    if !managed(row) {
        return view(row);
    }
    let g = service(a)?;
    let change_id = format!("I{}", &mathesis_verifier::digest(&id(row)?)[..40]);
    let target = branch(row)?;
    let base = field(row, "decisionBase")?;
    let oid = row.get_object_id("_id").map_err(|_| DATA)?;
    if row.contains_key("gerritRevision") || field(row, "status")? != "pending" {
        return view(row);
    }
    let c = collection(a).await?;
    let now = mongodb::bson::DateTime::now();
    let until = mongodb::bson::DateTime::from_millis(now.timestamp_millis() + 60_000);
    let started = c
        .update_one(
            doc! {"_id":oid,"status":"pending","gerritRevision":{"$exists":false},
            "$or":[{"gerritCreatingUntil":{"$exists":false}},{"gerritCreatingUntil":{"$lte":now}}]},
            doc! {"$set":{"gerritCreatingUntil":until}},
        )
        .await?;
    if started.matched_count == 0 {
        let current = c.find_one(doc! {"_id":oid}).await?.ok_or(STALE)?;
        return view(&current);
    }
    // Gerrit can assign multiple numeric changes to a repeated Change-Id.
    // A lost creation response is recovered by search, then only the bound number is used.
    let number = match find_existing(a, &target, &change_id).await? {
        Some(number) => number,
        None => {
            match g
                .project_request(
                    &a.http,
                    Verb::PUT,
                    &["branches", &target],
                    Some(&json!({"revision":base})),
                )
                .await
            {
                Ok(_) => {}
                Err(e) if e.0 == StatusCode::CONFLICT => {}
                Err(e) => return Err(e),
            }
            let head = g
                .project_request(&a.http, Verb::GET, &["branches", &target], None)
                .await?;
            if head["revision"] != base {
                terminal(a, row, "superseded", "paper_competing_revision_merged").await?;
                let saved = c.find_one(doc! {"_id":oid}).await?.ok_or(STALE)?;
                return view(&saved);
            }
            let contents = inventory_file(row)?;
            let patch=format!("diff --git a/inventory.json b/inventory.json\nnew file mode 100644\n--- /dev/null\n+++ b/inventory.json\n@@ -0,0 +1 @@\n+{contents}\n");
            let message = format!("Paper inventory {}\n\nChange-Id: {change_id}", id(row)?);
            let input = json!({"project":g.project,"branch":target,"subject":message,"base_commit":base,"notify":"NONE","patch":{"patch":patch}});
            g.request(&a.http, Verb::POST, &["changes"], &[], Some(&input))
                .await?["_number"]
                .as_u64()
                .ok_or(DATA)?
        }
    };
    let key = number.to_string();
    let data = detail(a, &key).await?;
    let revision = Gerrit::revision(&data["current_revision"])?;
    let expected_parent = &data["revisions"][revision]["commit"]["parents"];
    if data["_number"].as_u64() != Some(number)
        || data["change_id"] != change_id
        || data["project"] != g.project
        || data["branch"] != target
        || expected_parent
            .as_array()
            .is_none_or(|parents| parents.len() != 1 || parents[0]["commit"] != base)
    {
        return Err(CONFLICT);
    }
    // An external editor can publish a later patch set; bind only the actual frozen bytes.
    use base64::{engine::general_purpose::STANDARD, Engine};
    let path = [
        "changes",
        key.as_str(),
        "revisions",
        revision,
        "files",
        "inventory.json",
        "content",
    ];
    let content = g.file(&a.http, &path).await?;
    let saved_content = STANDARD.decode(content.trim()).map_err(|_| DATA)?;
    if saved_content != format!("{}\n", inventory_file(row)?).as_bytes() {
        return Err(CONFLICT);
    }
    c.update_one(doc!{"_id":oid,"status":"pending","gerritRevision":{"$exists":false},"gerritCreatingUntil":until},
        doc!{"$set":{"gerritChange":&key,"gerritRevision":revision},"$unset":{"gerritCreatingUntil":""}}).await?;
    let saved = c.find_one(doc! {"_id":oid}).await?.ok_or(STALE)?;
    view(&saved)
}

async fn account(a: &App, principal: &str) -> Result<i64> {
    let g = service(a)?;
    let name = format!("paper-{}", mathesis_verifier::digest(principal));
    let path = ["accounts", &name];
    let record = match g.request(&a.http, Verb::GET, &path, &[], None).await {
        Ok(value) => value,
        Err(e) if e.0 == StatusCode::NOT_FOUND => {
            match g
                .request(&a.http, Verb::PUT, &path, &[], Some(&json!({"name":&name})))
                .await
            {
                Ok(value) => value,
                Err(e) if e.0 == StatusCode::CONFLICT => {
                    g.request(&a.http, Verb::GET, &path, &[], None).await?
                }
                Err(e) => return Err(e),
            }
        }
        Err(e) => return Err(e),
    };
    if record["username"] != name {
        return Err(DATA);
    }
    record["_account_id"].as_i64().ok_or(DATA)
}

pub(super) async fn record(
    a: &App,
    row: &Document,
    key: &str,
    submitted: &Document,
    yes: bool,
) -> Result<Json<Value>> {
    let oid = row.get_object_id("_id").map_err(|_| DATA)?;
    let revision = field(row, "gerritRevision")?;
    let ticket = field(submitted, "assignmentId")?;
    let account = account(a, key).await?;
    let now = mongodb::bson::DateTime::now();
    let vote = doc! {"id":ticket,"account":key,"approved":yes,"recordedAt":now,"report":submitted,
    "gerritAccount":account,"gerritRevision":revision,"gerritSent":false};
    let rounds = collection(a).await?;
    // Persist the exact, authenticated ballot before contacting Gerrit. A lost reply can be
    // reconciled by its account/label on this same revision.
    let admitted=rounds.update_one(doc!{"_id":oid,"status":"pending","gerritSealed":{"$ne":true},
        "votes.account":{"$ne":key},"gerritRevision":revision,"tickets":{"$elemMatch":{"id":ticket,"account":key,"expiresAt":{"$gt":now}}}},
        doc!{"$push":{"votes":vote},"$pull":{"tickets":{"id":ticket,"account":key}},"$inc":{"reviewRevision":1_i64}}).await?;
    if admitted.matched_count == 0 {
        let fresh = rounds.find_one(doc! {"_id":oid}).await?.ok_or(STALE)?;
        if community::replay(&fresh, key, submitted)?.is_none() {
            return Err(STALE);
        }
    }
    reconcile(a, oid).await?;
    Ok(Json(json!({"recorded":true})))
}

fn ballot_label(state: &Value, account: i64) -> Option<i64> {
    state["labels"][LABEL]["all"]
        .as_array()?
        .iter()
        .find(|entry| entry["_account_id"].as_i64() == Some(account))?["value"]
        .as_i64()
}
fn satisfied(state: &Value) -> bool {
    state["submit_requirements"]
        .as_array()
        .is_some_and(|requirements| {
            requirements
                .iter()
                .any(|r| r["name"] == REQUIREMENT && r["status"] == "SATISFIED")
                && requirements
                    .iter()
                    .all(|r| matches!(r["status"].as_str(), Some("SATISFIED" | "NOT_APPLICABLE")))
        })
}
async fn terminal(a: &App, row: &Document, status: &str, why: &str) -> Result<()> {
    collection(a).await?.update_one(doc!{"_id":row.get_object_id("_id").map_err(|_|DATA)?,"status":"pending"},
        doc!{"$set":{"status":status,"active":false,"tickets":[],"reason":why},"$unset":{"gerritSealed":""},"$inc":{"reviewRevision":1_i64}}).await?;
    Ok(())
}

pub(super) async fn reconcile(a: &App, oid: ObjectId) -> Result<()> {
    let c = collection(a).await?;
    let Some(mut row) = c
        .find_one(doc! {"_id":oid,"status":"pending","reviewBackend":BACKEND})
        .await?
    else {
        return Ok(());
    };
    if !row.contains_key("gerritRevision") {
        reviewed_submission(a, &row).await?;
        let Some(fresh) = c.find_one(doc! {"_id":oid,"status":"pending"}).await? else {
            return Ok(());
        };
        if !fresh.contains_key("gerritRevision") {
            return Ok(());
        }
        row = fresh;
    }
    let g = service(a)?;
    let change = field(&row, "gerritChange")?;
    let revision = field(&row, "gerritRevision")?;
    let mut state = detail(a, change).await?;
    if state["current_revision"] != revision || state["status"] == "ABANDONED" {
        return terminal(a, &row, "changes-requested", "paper_revision_replaced").await;
    }
    let tip = g
        .project_request(&a.http, Verb::GET, &["branches", &branch(&row)?], None)
        .await?;
    if tip["revision"] != field(&row, "decisionBase")? && tip["revision"] != revision {
        return terminal(a, &row, "superseded", "paper_competing_revision_merged").await;
    }
    let votes = row.get_array("votes").map_err(|_| DATA)?;
    for vote in votes {
        let v = vote.as_document().ok_or(DATA)?;
        if v.get_bool("gerritSent").ok() == Some(true) {
            continue;
        }
        let who = v.get_i64("gerritAccount").map_err(|_| DATA)?;
        let score = if v.get_bool("approved").map_err(|_| DATA)? {
            1
        } else {
            -1
        };
        if ballot_label(&state, who) != Some(score) {
            if state["status"] != "NEW" {
                return Err(CONFLICT);
            }
            let body =
                json!({"on_behalf_of":who.to_string(),"labels":{LABEL:score},"notify":"NONE"});
            g.request(
                &a.http,
                Verb::POST,
                &["changes", change, "revisions", revision, "review"],
                &[],
                Some(&body),
            )
            .await?;
        }
        state = detail(a, change).await?;
        if state["current_revision"] != revision || ballot_label(&state, who) != Some(score) {
            return Err(CONFLICT);
        }
        c.update_one(
            doc! {"_id":oid,"votes":{"$elemMatch":{"id":field(v,"id")?,"gerritRevision":revision}}},
            doc! {"$set":{"votes.$.gerritSent":true}},
        )
        .await?;
    }
    // An explicitly unresolved item cannot earn any valid support on these frozen bytes.
    if !votes.is_empty() && super::has_uncertain(&row)? {
        return terminal(a, &row, "changes-requested", "paper_unresolved_disposition").await;
    }
    if state["status"] != "MERGED" && !satisfied(&state) {
        if row.get_bool("gerritSealed").ok() == Some(true) {
            c.update_one(
                doc! {"_id":oid,"status":"pending","reviewRevision":row.get_i64("reviewRevision").map_err(|_|DATA)?,"gerritSealed":true},
                doc! {"$unset":{"gerritSealed":""},"$inc":{"reviewRevision":1_i64}},
            ).await?;
        }
        return Ok(());
    }
    // Require at least one genuine clause-level review for Mathesis and bind every decisive
    // Gerrit approval to a checked report. Gerrit's submit requirements determine the quorum.
    let support: Vec<_> = votes
        .iter()
        .filter_map(|v| v.as_document())
        .filter(|v| v.get_bool("approved").ok() == Some(true))
        .collect();
    let voters = state["labels"][LABEL]["all"].as_array().ok_or(DATA)?;
    let decisive: HashSet<_> = voters
        .iter()
        .filter(|v| v["value"] == 1)
        .filter_map(|v| v["_account_id"].as_i64())
        .collect();
    let ours: HashSet<_> = support
        .iter()
        .filter_map(|v| v.get_i64("gerritAccount").ok())
        .collect();
    if ours.is_empty() || ours != decisive || !satisfied(&state) {
        return Ok(());
    }
    let snapshot = row.get_i64("reviewRevision").unwrap_or(0);
    if c.update_one(
        doc! {"_id":oid,"status":"pending","reviewRevision":snapshot,"gerritRevision":revision,
        "votes":{"$not":{"$elemMatch":{"gerritSent":false}}}},
        doc! {"$set":{"gerritSealed":true}},
    )
    .await?
    .matched_count
        == 0
    {
        return Ok(());
    }
    if state["status"] != "MERGED" {
        let submit_type = g
            .request(
                &a.http,
                Verb::GET,
                &["changes", change, "revisions", revision, "submit_type"],
                &[],
                None,
            )
            .await?;
        if submit_type != "FAST_FORWARD_ONLY" {
            return Err(UNAVAILABLE);
        }
        match g
            .request(
                &a.http,
                Verb::POST,
                &["changes", change, "revisions", revision, "submit"],
                &[],
                Some(&json!({"notify":"NONE"})),
            )
            .await
        {
            Ok(_) => {}
            Err(e) if e.0 == StatusCode::CONFLICT => {}
            Err(e) => return Err(e),
        }
        state = detail(a, change).await?;
    }
    let tip = g
        .project_request(&a.http, Verb::GET, &["branches", &branch(&row)?], None)
        .await?;
    if state["status"] != "MERGED"
        || state["current_revision"] != revision
        || tip["revision"] != revision
    {
        if tip["revision"] != field(&row, "decisionBase")? {
            return terminal(a, &row, "superseded", "paper_competing_revision_merged").await;
        }
        return Err(CONFLICT);
    }
    let mut credits = vec![field(&row, "owner")?];
    for v in support {
        credits.push(field(v, "account")?);
    }
    c.update_one(doc!{"_id":oid,"status":"pending","gerritRevision":revision,"gerritSealed":true},
        doc!{"$set":{"status":"verified","active":true,"gerritMergedRevision":revision,"credits":credits,"tickets":[]},"$inc":{"reviewRevision":1_i64}}).await?;
    Ok(())
}

pub(super) async fn recover(a: &App) -> Result<()> {
    if a.gerrit.is_none() {
        return Ok(());
    }
    let mut rows = collection(a)
        .await?
        .find(doc! {"reviewBackend":BACKEND,"status":"pending"})
        .projection(doc! {"_id":1})
        .await?;
    while let Some(row) = rows.try_next().await? {
        if let Err(error) = reconcile(a, row.get_object_id("_id").map_err(|_| DATA)?).await {
            summer::tracing::warn!(event = "paper_gerrit_recovery", code = error.1);
        }
    }
    Ok(())
}
