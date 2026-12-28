//! Single authorized edition, with exclusive checkpoints supplied by the host.
use crate::problems::solution_paper::Original;
use serde_json::{json, Value};
use std::io::Read;

#[derive(Debug)]
pub enum Error {
    Invalid(&'static str),
    Conflict(&'static str),
    Dependency(&'static str),
    Retryable(&'static str),
    Read(&'static str, u16),
    Uncertain(&'static str),
    Rejected(u16),
}
impl std::fmt::Display for Error {
    // verus-boundary ae74401f8b3288ff62292aca89c040d3fd188b75a5f38c8e926498881b1c3fb0 Format only a static diagnostic or an HTTP status, never the bearer or a remote response.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => write!(f, "invalid edition: {reason}"),
            Self::Conflict(reason) => write!(f, "conflict: {reason}"),
            Self::Dependency(reason) => write!(f, "unavailable: {reason}"),
            Self::Retryable(reason) => write!(f, "read failed: {reason}"),
            Self::Read(stage, status) => write!(f, "read failed: {stage} (HTTP {status})"),
            Self::Uncertain(reason) => write!(f, "uncertain operation: {reason}"),
            Self::Rejected(status) => write!(f, "Zenodo rejected request (HTTP {status})"),
        }
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
/// Create must be exclusive. Save must durably replace the job before returning.
/// The caller serializes the entire deposit for one work, including retries.
pub trait Checkpoints {
    fn get(&mut self, key: &str) -> Result<Option<Value>>;
    fn create(&mut self, job: &Value) -> Result<()>;
    fn save(&mut self, job: &Value) -> Result<()>;
}
// verus-boundary ac8e667b1fc479f04bcd7e60a9f9cc51479cad95ea23560d9be7d0a793d0a1ce Compute the ring SHA-256 digest and encode its bytes as lowercase hexadecimal.
fn sha(bytes: &[u8]) -> String {
    encode(ring::digest::digest(&ring::digest::SHA256, bytes))
}
// verus-boundary 8aa13eb44ceba2647ca5b0f8315a5b2de865189857f8dd53ed9dccf04f8e2e05 Format a ring digest for the wire protocol and durable journal.
fn encode(hash: ring::digest::Digest) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for b in hash.as_ref() {
        write!(s, "{b:02x}").expect("String writes cannot fail");
    }
    s
}
// verus-boundary 97be499d84586a8e8eb511f1a8e92ed5e55218a18f64d3992eef446e787fd391 Serialize recursively sorted serde_json objects before hashing the canonical bytes.
pub(super) fn digest(v: &Value) -> String {
    let mut copy = v.clone();
    copy.sort_all_objects();
    sha(copy.to_string().as_bytes())
}
// verus-boundary a050b730ca9ab9e0712ea460fb1472bf1fb05d9fe6eafc2672f80eab25e5c4de Map protocol validation results to the caller's static Invalid diagnostic.
fn ensure(ok: bool, why: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(why))
    }
}
// verus-boundary f1f5ede374958ca7306e5def3e123115a4468361ee86d439d450f3c8e9e04058 Decode canonical decimal identifiers using a lossless positive u64 round trip.
fn decimal(id: &str) -> Option<u64> {
    id.parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == id)
}
// verus-boundary 2339a8aca3e4b202b823835b3d39543b24997126ce536c4e37690b2b9f8ece1a Decode numeric or canonical string RDM user IDs and apply owner to the authenticated record.
fn verify_record(
    work: &Value,
    record: &Value,
    expected: &Value,
    id: u64,
    uploader: u64,
    published: bool,
) -> Result<()> {
    let owner = record.pointer("/parent/access/owned_by/user");
    let user = owner
        .and_then(|v| v.as_u64().or_else(|| decimal(text(v))))
        .unwrap_or(0);
    ensure(
        policy::zenodo_owner(uploader, user, owner.is_some(), published),
        "RDM owner differs from uploader",
    )?;
    metadata::verify(record, expected, work, id, published)
}
// verus-boundary 4bb9e878f116ac7a05ffe1756805824cd58c6f099e01422b9a56d945a58cd5b1 Extract string fields from serde_json values, representing absent text by an empty string.
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
// verus-boundary cf52ab54ea0822c01c75fc5007c2fad105e84270d011ef9a8b76ea2c2590f906 Check the wire encoding of lowercase SHA-256 and approval revision strings.
fn hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
// verus-boundary acf455b5df20369492936eaab43367ca535529b1daff45edfbb29316d2ec3215 Decode the frozen edition JSON, apply descriptor to each file and encode the operation identity.
fn identity(w: &Value) -> Result<Value> {
    let version = w["current_version"].as_u64().unwrap_or(0);
    ensure(
        text(&w["work"])
            .strip_prefix("lean4human-")
            .is_some_and(|h| hex(h, 64))
            && match version {
                1 => w.get("previous_record").is_none() && w.get("parent_record").is_none(),
                2.. => {
                    decimal(text(&w["previous_record"])).is_some()
                        && decimal(text(&w["parent_record"])).is_some()
                        && w["previous_record"] != w["parent_record"]
                }
                _ => false,
            },
        "invalid version lineage",
    )?;
    let mut id = json!({"work":w["work"],"version":version});
    for k in ["pdf", "source"] {
        let f = &w[k];
        ensure(
            policy::zenodo_descriptor(
                f["bytes"].as_u64().unwrap_or(0),
                hex(text(&f["sha256"]), 64),
            ),
            "invalid descriptor",
        )?;
        id[k] = json!({"sha256":f["sha256"],"bytes":f["bytes"]});
    }
    Ok(id)
}
// verus-boundary 01ade7bb4dbffa032aedc5bc87038bcfd93d388cbb984381816d395a8df66a49 Prefix the canonical digest for the checkpoint key and RDM subject.
fn key_for(edition: &Value) -> String {
    format!("archive-{}", digest(edition))
}
// verus-boundary ec87b24c26d5a6fa933d788e18ddcb70a460017bb0a9aa4d963e90c1c154347a Project the host work JSON onto the stable first-edition checkpoint key.
pub fn operation_key(work: &Value) -> Result<String> {
    Ok(key_for(&identity(work)?))
}
#[cfg(test)]
#[path = "../../tests/zenodo_rdm.rs"]
pub(crate) mod tests;

type Reader = Box<dyn Read + Send>;
enum Payload<'a> {
    Json(&'a [u8]),
    File(Box<http::Checked>),
}
trait Transport {
    fn source(&mut self, file: &Original) -> Result<Reader>;
    fn send(&mut self, method: &str, path: &str, body: Payload<'_>, limit: usize)
        -> Result<Reader>;
}
mod http;
pub(super) use http::download;
pub(crate) mod metadata;
use crate::auth_policy as policy;
const CAP: usize = 2 * 1024 * 1024;
const PDF_NAME: &str = "paper.pdf";
const SOURCE_NAME: &str = "source.zip";
const STEPS: [&str; 5] = ["create", "init", "put_pdf", "commit_pdf", "publish"];
const REVISION: [&str; 6] = [
    "new_version",
    "update",
    "init",
    "put_pdf",
    "commit_pdf",
    "publish",
];
const LEGACY_STEPS: [&str; 7] = [
    "create",
    "init",
    "put_pdf",
    "commit_pdf",
    "put_source",
    "commit_source",
    "publish",
];
const LEGACY_REVISION: [&str; 8] = [
    "new_version",
    "update",
    "init",
    "put_pdf",
    "commit_pdf",
    "put_source",
    "commit_source",
    "publish",
];
const LEGACY_KIND: &str = "lean4human.rdm-joint.v1";
const KIND: &str = "lean4human.rdm-joint.v2";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Files {
    Pdf,
    Legacy,
}

impl Files {
    // verus-boundary 946d1715612fc8a687040a4e6a7e947834f758e1d6c35484760ba99b997d21c1 Decode the persisted format before inspecting the remote file list.
    pub(super) fn for_job(job: &Value) -> Result<Self> {
        match job["kind"].as_str() {
            Some(KIND) => Ok(Self::Pdf),
            Some(LEGACY_KIND) => Ok(Self::Legacy),
            _ => Err(Error::Conflict("unknown deposit journal format")),
        }
    }

    // verus-boundary 41053da7cf2417347e7dfbdcb0e8306ab3a8fa0da955833930dced71769f3fb4 Map the persisted protocol format to its file descriptors and fixed registry names.
    pub(super) fn entries(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Pdf => &[("pdf", PDF_NAME)],
            Self::Legacy => &[("pdf", PDF_NAME), ("source", SOURCE_NAME)],
        }
    }
}

// verus-boundary 7b4704d9209fc46cbc65d8ed7156932fb95aaa8716774d3fa15b3aabfe9dfb06 Validate the inherited draft before replacing its metadata with this revision.
fn inherited(r: &Value, w: &Value, id: u64, owner: u64) -> bool {
    let account = &r["parent"]["access"]["owned_by"]["user"];
    number(r).ok() == Some(id)
        && r["id"] != w["previous_record"]
        && r["id"] != w["parent_record"]
        && r["parent"]["id"] == w["parent_record"]
        && r["versions"]["index"] == w["current_version"]
        && r["is_published"] == false
        && account.as_u64().or_else(|| decimal(text(account))) == Some(owner)
}

// verus-boundary 0794921863fe8eaafb659f873b55375c140a259520834f2e33ca51a7eac66dbb Parse a Zenodo DOI from the configured service and bind it to a canonical numeric record.
pub(super) fn record(doi: &str) -> Option<(&str, u64)> {
    let (prefix, id) = doi.split_once("/zenodo.")?;
    let digits = prefix.strip_prefix("10.")?;
    if !(4..=9).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((prefix, decimal(id)?))
}

pub(super) struct Access<'a> {
    pub origin: &'a str,
    pub token: &'a str,
}
/// The caller owns version-specific consent, OAuth account binding, exclusion,
/// subsequent public record and artifact verification.
/// A published DOI is obtained only from the original, published RDM record.
// verus-boundary 41229e4ec94e79a1c7d21db65184f8a2438b29b62810bfd1bdc02c2116fbe420 Construct the blocking fixed-origin client for one OAuth grant and pass the host checkpoint adapter to run.
pub fn deposit(
    access: Access<'_>,
    uploader: &str,
    work: &Value,
    pdf: &Original,
    ledger: &mut dyn Checkpoints,
    recheck: &dyn Fn(bool) -> Result<()>,
) -> Result<String> {
    run(
        uploader,
        work,
        pdf,
        ledger,
        recheck,
        &mut http::Client::new(access.token, access.origin)?,
    )
}

// verus-boundary 25500decfbb7cba0485c12f537dbb1d25be9f2d740a48941753e2a62d748f7f6 Parse the RDM record identifier string for constructing fixed-origin paths.
fn number(v: &Value) -> Result<u64> {
    decimal(text(&v["id"])).ok_or(Error::Invalid("expected a numeric Zenodo record id"))
}

// verus-boundary a7055864f96595cddda8cfdd7e15cf970fdfad92273b018c7820f9d0a12622a5 Read a bounded RDM JSON response and discard private transport diagnostics.
fn read(http: &mut dyn Transport, path: &str) -> Result<Value> {
    let bytes = request(http, "GET", path, Payload::Json(&[]))?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Retryable("invalid Zenodo read response"))
}

// verus-boundary c562a6e571dde83d36b42ade91b312e7fe368d18901a4031b19b7a290739ba97 Use Read::take to cap a JSON response and map transport errors.
fn request(
    http: &mut dyn Transport,
    method: &str,
    path: &str,
    body: Payload<'_>,
) -> Result<Vec<u8>> {
    let response = http.send(method, path, body, CAP)?;
    let mut out = Vec::new();
    response
        .take(CAP as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| Error::Retryable("interrupted RDM response"))?;
    ensure(out.len() <= CAP, "oversized RDM response")?;
    Ok(out)
}

// verus-boundary ad654c6b2f2f5849acb2d49a8bf471413ce58d6f0261322692b1562287d5aca8 Stream a draft response through Checked into a sink and map I/O failures.
fn verify_file(http: &mut dyn Transport, path: &str, file: &Original) -> Result<()> {
    let response = http.send("GET", path, Payload::Json(&[]), file.size)?;
    let mut body = http::Checked::new(response, file);
    std::io::copy(&mut body, &mut std::io::sink())
        .map_err(|_| Error::Invalid("draft content differs"))?;
    Ok(())
}

// verus-boundary 7a354184a1948ea7e37a33bb710340d7949ebae69a79d625b0baca58f3b984d4 Compare RDM file entries, wire statuses and completed sizes to the bound descriptors.
fn pdf_matches(list: &Value, status: &str, pdf: &Original) -> bool {
    let Some(entries) = list["entries"].as_array() else {
        return false;
    };
    list["enabled"] == true
        && policy::zenodo_file_count(entries.len(), false)
        && entries[0]["key"] == PDF_NAME
        && entries[0]["status"] == status
        && (status == "pending" || entries[0]["size"].as_f64() == Some(pdf.size as f64))
}

// verus-boundary b812467bbe501f2abb89d832f906cc3b31787830bafe47387d80be120fa42189 GET only the original record, verify its RDM publication fields and extract the version DOI.
fn published(
    id: u64,
    expected: &Value,
    work: &Value,
    uploader: u64,
    http: &mut dyn Transport,
) -> Result<String> {
    let r = read(http, &format!("/{id}"))?;
    verify_record(work, &r, expected, id, uploader, true)?;
    let pid = &r["pids"]["doi"];
    let doi = text(&pid["identifier"]);
    ensure(
        r["status"] == "published"
            && r["is_draft"] == false
            && record(doi).is_some_and(|(_, n)| n == id),
        "no matching published version DOI",
    )?;
    Ok(doi.to_owned())
}

// verus-boundary b8dcb1766a38a98c7e530d809280cce8d414777c14ccd232eb4e8cd1b28f7fad Decode durable checkpoints, apply zenodo_may_write, open the stream and recheck authorization before recording each RDM mutation.
fn run(
    uploader: &str,
    work: &Value,
    pdf: &Original,
    ledger: &mut dyn Checkpoints,
    recheck: &dyn Fn(bool) -> Result<()>,
    http: &mut dyn Transport,
) -> Result<String> {
    let platform_id = decimal(uploader).ok_or(Error::Invalid("invalid platform uploader"))?;
    let edition = identity(work)?;
    let key = key_for(&edition);
    ensure(
        edition["pdf"]["bytes"] == pdf.size && edition["pdf"]["sha256"] == pdf.sha256,
        "original PDF differs",
    )?;
    let expected = metadata::draft(work, &key)?;
    let binding = digest(&json!({"work":work,"draft":expected,"uploader":uploader}));
    let mut missing_publisher = None;
    let mut job = match ledger.get(&key)? {
        Some(job) => {
            if job["binding"] != binding {
                // Only a definitively rejected publish may amend the omitted
                // publisher. Reconstruct the exact prior binding, including
                // the approval and uploader, before reading its draft.
                let mut previous = expected.clone();
                previous["metadata"]
                    .as_object_mut()
                    .unwrap()
                    .remove("publisher");
                if job["phase"] == "retry_required"
                    && job["steps"]["publish"]["http_status"] == 400
                    && job["binding"]
                        == digest(&json!({"work":work,"draft":previous,"uploader":uploader}))
                {
                    missing_publisher = Some(previous);
                }
            }
            if job["key"] != key
                || job["identity"] != edition
                || (job["binding"] != binding && missing_publisher.is_none())
            {
                return Err(Error::Conflict(
                    "different edition or approval at original key",
                ));
            }
            job
        }
        None => {
            let job = json!({"key":key,"kind":KIND,"identity":edition,"binding":binding,
                "phase":"prepared","steps":{},"cursor":0});
            ledger.create(&job)?;
            job
        }
    };
    let revision = work["current_version"] != 1;
    let format = Files::for_job(&job)?;
    let pdf_plan: &[&str] = if revision { &REVISION } else { &STEPS };
    let mut plan: &[&str] = match (format, revision) {
        (Files::Legacy, true) => &LEGACY_REVISION,
        (Files::Legacy, false) => &LEGACY_STEPS,
        (Files::Pdf, _) => pdf_plan,
    };
    let cursor = job["cursor"]
        .as_u64()
        .filter(|n| *n <= plan.len() as u64)
        .ok_or(Error::Conflict("invalid operation state"))? as usize;
    let steps = job["steps"]
        .as_object()
        .ok_or(Error::Conflict("missing operation history"))?;
    let pending = matches!(text(&job["phase"]), "uncertain" | "retry_required");
    ensure(
        steps.len() == cursor + usize::from(pending)
            && plan[..cursor]
                .iter()
                .all(|name| job["steps"][*name]["status"] == "confirmed")
            && (!pending
                || (cursor < plan.len() && job["steps"][plan[cursor]]["status"] == job["phase"])),
        "inconsistent operation history",
    )?;
    let unresolved = job["phase"] == "uncertain";
    if format == Files::Legacy {
        let init = if revision { 2 } else { 1 };
        let sent_publish = unresolved && cursor + 1 == plan.len();
        if policy::zenodo_switch_to_pdf(cursor, init, job["phase"] == "prepared") {
            // The confirmed prefix is identical. Commit the transition under the
            // original journal revision before another worker can request init.
            job["kind"] = json!(KIND);
            ledger.save(&job)?;
            plan = pdf_plan;
        } else if !sent_publish && cursor != plan.len() {
            return Err(Error::Uncertain(
                "legacy draft may contain source files; retain original operation",
            ));
        }
    }
    if unresolved && cursor + 1 != plan.len() {
        let step = plan[cursor];
        if step != "put_pdf" || !hex(text(&job["steps"][step]["response_sha256"]), 64) {
            return Err(Error::Uncertain("original draft operation is unresolved"));
        }
    }
    let mut id = if cursor == 0 {
        ensure(job.get("deposit_id").is_none(), "unexpected draft id")?;
        0
    } else {
        job["deposit_id"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or(Error::Conflict("lost original draft id"))?
    };
    if cursor == plan.len() {
        ensure(
            job["phase"] == "published" && record(text(&job["doi"])).is_some_and(|(_, n)| n == id),
            "published receipt differs",
        )?;
        return Ok(text(&job["doi"]).to_owned());
    }
    ensure(
        pending || job["phase"] == "prepared",
        "unrecognized operation state",
    )?;
    let rejected_publish = job["steps"]["publish"]["http_status"] == 400;
    if rejected_publish && !unresolved {
        ensure(
            missing_publisher.is_some()
                && cursor + 1 == plan.len()
                && job["steps"]["publish"]["request_sha256"]
                    == digest(&json!([
                        "POST",
                        format!("/{id}/draft/actions/publish"),
                        sha(&[])
                    ])),
            "unchanged rejected publication",
        )?;
    }
    let init = json!([{"key":PDF_NAME}]).to_string();
    let metadata = expected.to_string();
    for (i, step) in plan.iter().enumerate().skip(cursor) {
        let step = *step;
        let draft = format!("/{id}/draft");
        if i == cursor && i > 0 && step != "publish" {
            let saved = read(http, &draft)?;
            if step == "update" {
                ensure(
                    inherited(&saved, work, id, platform_id),
                    "wrong version draft",
                )?
            } else {
                verify_record(work, &saved, &expected, id, platform_id, false)?;
            }
        }
        if step == "publish" {
            if unresolved && i == cursor {
                break;
            }
            let list = read(http, &format!("{draft}/files"))?;
            ensure(
                pdf_matches(&list, "completed", pdf),
                "draft must contain exactly one completed PDF",
            )?;
            verify_file(http, &format!("{draft}/files/{PDF_NAME}/content"), pdf)?;
            let mut saved = read(http, &draft)?;
            if let Some(old) = &missing_publisher {
                let update = digest(&json!(["PUT", draft, sha(metadata.as_bytes())]));
                if let Some(intent) = job.get("publisher_update") {
                    ensure(intent == &update, "publisher update differs")?;
                    // A lost PUT reply is resolved only by the draft read above.
                    if saved["metadata"]["publisher"] != expected["metadata"]["publisher"] {
                        return Err(Error::Uncertain("publisher update unconfirmed"));
                    }
                } else {
                    verify_record(work, &saved, old, id, platform_id, false)?;
                    ensure(
                        saved["metadata"].get("publisher").is_none(),
                        "unexpected publisher",
                    )?;
                    recheck(true)?;
                    job["publisher_update"] = json!(update);
                    ledger.save(&job)?;
                    let raw = request(http, "PUT", &draft, Payload::Json(metadata.as_bytes()))?;
                    saved = serde_json::from_slice(&raw)
                        .map_err(|_| Error::Uncertain("publisher update unreadable"))?;
                }
                job["binding"] = json!(binding);
            }
            verify_record(work, &saved, &expected, id, platform_id, false)?;
        }
        let mut upload = None;
        let (method, path, body): (&str, String, &[u8]) = match step {
            "new_version" => (
                "POST",
                format!("/{}/versions", text(&work["previous_record"])),
                &[],
            ),
            "update" => ("PUT", draft, metadata.as_bytes()),
            "create" => ("POST", String::new(), metadata.as_bytes()),
            "init" => ("POST", format!("{draft}/files"), init.as_bytes()),
            "put_pdf" => {
                upload = Some(pdf);
                ("PUT", format!("{draft}/files/{PDF_NAME}/content"), &[])
            }
            "commit_pdf" => ("POST", format!("{draft}/files/{PDF_NAME}/commit"), &[]),
            "publish" => ("POST", format!("{draft}/actions/publish"), &[]),
            _ => return Err(Error::Conflict("invalid PDF publication step")),
        };
        let hash = upload.map_or_else(|| sha(body), |f| f.sha256.clone());
        let request_id = digest(&json!([method, path, hash]));
        let prior = job["steps"].get(step);
        // A prior worker received a successful JSON response but could not
        // interpret the upload status. Reconcile that PUT by reading the
        // exact bytes from the owner-checked draft. Never repeat the PUT.
        if unresolved && i == cursor {
            let file = upload.ok_or(Error::Uncertain("missing original file"))?;
            if job["steps"][step]["request_sha256"] != request_id {
                return Err(Error::Uncertain("draft upload not confirmed"));
            }
            verify_file(http, &path, file).map_err(|e| match e {
                Error::Invalid(_) => Error::Uncertain("draft upload not confirmed"),
                other => other,
            })?;
            job["steps"][step]["status"] = json!("confirmed");
            job["phase"] = json!("prepared");
            job["cursor"] = json!(i + 1);
            ledger.save(&job)?;
            continue;
        }
        ensure(
            policy::zenodo_may_write(
                i,
                plan.len(),
                job["phase"] == "uncertain",
                job["phase"] == "prepared",
                job["phase"] == "retry_required"
                    && prior.is_some_and(|p| {
                        p["status"] == "retry_required"
                            && p["http_status"]
                                .as_u64()
                                .and_then(|s| u16::try_from(s).ok())
                                .is_some_and(policy::zenodo_rejected)
                    }),
                prior.is_some(),
                prior.is_some_and(|p| p["request_sha256"] == request_id),
            ),
            "cannot replay an unresolved or changed request",
        )?;
        // Open the anonymous source before marking a Zenodo mutation uncertain.
        // A failed CDN GET leaves this step safe to resume. Once the PUT starts
        // a broken stream is an unacknowledged write and may not be repeated.
        let payload = match upload {
            Some(file) => Payload::File(Box::new(http::Checked::new(http.source(file)?, file))),
            None => Payload::Json(body),
        };
        recheck(step == "publish")?;
        job["phase"] = json!("uncertain");
        job["steps"][step] = json!({"status":"uncertain","request_sha256":request_id});
        ledger.save(&job)?;
        let response = match request(http, method, &path, payload) {
            Ok(raw) => raw,
            Err(Error::Rejected(status)) => {
                job["phase"] = json!("retry_required");
                job["steps"][step]["status"] = json!("retry_required");
                job["steps"][step]["http_status"] = json!(status);
                ledger.save(&job)?;
                return Err(Error::Rejected(status));
            }
            Err(_) => return Err(Error::Uncertain("original request was not acknowledged")),
        };
        let r: Value = serde_json::from_slice(&response)
            .map_err(|_| Error::Uncertain("unreadable mutation receipt"))?;
        job["steps"][step]["response_sha256"] = json!(sha(&response));
        if step == "publish" {
            ledger
                .save(&job)
                .map_err(|_| Error::Uncertain("publication receipt persistence failed"))?;
            if number(&r).ok() != Some(id) {
                return Err(Error::Uncertain("publish receipt differs"));
            }
            break;
        }
        let valid = match step {
            "update" => verify_record(work, &r, &expected, id, platform_id, false).is_ok(),
            "create" | "new_version" => {
                id = number(&r).map_err(|_| Error::Uncertain("draft id unknown"))?;
                job["deposit_id"] = json!(id);
                if revision {
                    inherited(&r, work, id, platform_id)
                } else {
                    verify_record(work, &r, &expected, id, platform_id, false).is_ok()
                }
            }
            "init" => pdf_matches(&r, "pending", pdf),
            _ => policy::zenodo_file_receipt(
                r["key"] == PDF_NAME,
                step == "put_pdf",
                r["status"] == "pending",
                r["status"] == "completed",
                r["size"].as_f64() == Some(pdf.size as f64),
            ),
        };
        if !valid {
            ledger
                .save(&job)
                .map_err(|_| Error::Uncertain("receipt persistence failed"))?;
            return Err(Error::Uncertain(
                "mutation receipt differs from intended operation",
            ));
        }
        job["steps"][step]["status"] = json!("confirmed");
        job["phase"] = json!("prepared");
        job["cursor"] = json!(i + 1);
        ledger
            .save(&job)
            .map_err(|_| Error::Uncertain("receipt persistence failed"))?;
    }
    let doi = published(id, &expected, work, platform_id, http).map_err(|error| match error {
        Error::Rejected(401 | 403) => error,
        _ => Error::Uncertain("published version not yet verified"),
    })?;
    job["steps"]["publish"]["status"] = json!("confirmed");
    job["phase"] = json!("published");
    job["cursor"] = json!(plan.len());
    job["doi"] = json!(doi);
    ledger
        .save(&job)
        .map_err(|_| Error::Uncertain("publication receipt persistence failed"))?;
    Ok(doi)
}
