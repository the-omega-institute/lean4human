//! Single authorized edition, with exclusive checkpoints supplied by the host.
use serde_json::{json, Value};

#[derive(Debug)]
pub enum Error {
    Invalid(&'static str),
    Conflict(&'static str),
    Dependency(&'static str),
    Retryable(&'static str),
    Uncertain(&'static str),
    Rejected(u16),
}
impl std::fmt::Display for Error {
    // verus-boundary 022ab852c4bbd376bc4b188e8bb31d1f4ba39d53333f71e22aaf03f06dae65aa Format only a static diagnostic or an HTTP status, never the bearer or a remote response.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(reason) => write!(f, "invalid edition: {reason}"),
            Self::Conflict(reason) => write!(f, "conflict: {reason}"),
            Self::Dependency(reason) => write!(f, "unavailable: {reason}"),
            Self::Retryable(reason) => write!(f, "read failed: {reason}"),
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
// verus-boundary 868ce64141e9be47009c1a5af1b28c0bb6a56d2968531b144b06b4f649b59989 Compute the ring SHA-256 digest and encode its bytes as lowercase hexadecimal.
fn sha(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for b in ring::digest::digest(&ring::digest::SHA256, bytes).as_ref() {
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
// verus-boundary 554a6e864b7b9deeae8108d22704c300d63a660840a5f6e116afb2ea22a15848 Decode numeric or canonical string RDM user IDs and apply owner to the authenticated record.
fn verify_record(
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
    metadata::verify(record, expected, id, published)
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
// verus-boundary bfba7a36430d865b57552679c640dc2634a9c0b288ca5bb3aa4c83f433a860fe Decode the frozen edition JSON, apply descriptor to each file and encode the operation identity.
fn identity(w: &Value) -> Result<Value> {
    ensure(
        text(&w["work"])
            .strip_prefix("lean4human-")
            .is_some_and(|h| hex(h, 64))
            && w["current_version"] == 1,
        "expected one first edition",
    )?;
    let mut id = json!({"work":w["work"],"version":1});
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

trait Transport {
    fn request(&mut self, method: &str, path: &str, body: &[u8], limit: usize) -> Result<Vec<u8>>;
}
mod http;
pub(crate) mod metadata;
use crate::auth_policy as policy;
const CAP: usize = 2 * 1024 * 1024;
const STEPS: [&str; 7] = [
    "create",
    "init",
    "put_pdf",
    "commit_pdf",
    "put_source",
    "commit_source",
    "publish",
];
const KIND: &str = "lean4human.rdm-joint.v1";

/// The caller owns version-specific consent, OAuth account binding, exclusion,
/// duplicate discovery and subsequent public DataCite and artifact verification.
/// A published DOI is obtained only from the original, published RDM record.
// verus-boundary 700a66c6082e69c04680d20cb90396bf0b5d1ca2ec71dbd3ae92482423fcd4a5 Construct the blocking fixed-origin client for one OAuth grant and pass the host checkpoint adapter to run.
pub fn deposit(
    token: &str,
    uploader: &str,
    work: &Value,
    pdf: &[u8],
    source: &[u8],
    ledger: &mut dyn Checkpoints,
    recheck: &dyn Fn(bool) -> Result<()>,
) -> Result<String> {
    run(
        uploader,
        work,
        pdf,
        source,
        ledger,
        recheck,
        &mut http::Client::new(token)?,
    )
}

// verus-boundary 25500decfbb7cba0485c12f537dbb1d25be9f2d740a48941753e2a62d748f7f6 Parse the RDM record identifier string for constructing fixed-origin paths.
fn number(v: &Value) -> Result<u64> {
    decimal(text(&v["id"])).ok_or(Error::Invalid("expected a numeric Zenodo record id"))
}

// verus-boundary 898c10b5b223eecc3a9566393d997d4c422ab9bb3178ec77246b8fe2e9112d6e Read a bounded RDM JSON response and discard private transport diagnostics.
fn read(http: &mut dyn Transport, path: &str) -> Result<Value> {
    let bytes = http.request("GET", path, &[], CAP)?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Retryable("invalid Zenodo read response"))
}

// verus-boundary 182378a460413baf4062ddc1613776c6fd69682f019e26661a53eae31a6ea94e Compare the two RDM file entries, wire statuses and completed sizes to the submitted byte slices.
fn files_match(list: &Value, status: &str, files: &[(&str, &[u8]); 2]) -> bool {
    let Some(entries) = list["entries"].as_array() else {
        return false;
    };
    list["enabled"] == true
        && entries.len() == 2
        && files.iter().all(|(name, bytes)| {
            entries.iter().any(|item| {
                item["key"] == *name
                    && item["status"] == status
                    && (status == "pending" || item["size"].as_f64() == Some(bytes.len() as f64))
            })
        })
}

// verus-boundary 954d26828604d96e6ae903d0eacdc7764971840ca82cf47b2528a7b959f1f08b GET only the original record, verify its RDM publication fields and extract the DataCite version identifier.
fn published(id: u64, expected: &Value, uploader: u64, http: &mut dyn Transport) -> Result<String> {
    let r = read(http, &format!("/{id}"))?;
    verify_record(&r, expected, id, uploader, true)?;
    let pid = &r["pids"]["doi"];
    let doi = text(&pid["identifier"]);
    ensure(
        r["status"] == "published"
            && r["is_draft"] == false
            && pid["provider"] == "datacite"
            && doi == format!("10.5281/zenodo.{id}"),
        "no matching published version DOI",
    )?;
    Ok(doi.to_owned())
}

// verus-boundary 1b2f978afcebd2f503f28125f75d44170bae5b572fc5a2d43d663254695f168c Decode durable checkpoints, apply may_write, recheck authorization and save intent before each RDM mutation.
fn run(
    uploader: &str,
    work: &Value,
    pdf: &[u8],
    source: &[u8],
    ledger: &mut dyn Checkpoints,
    recheck: &dyn Fn(bool) -> Result<()>,
    http: &mut dyn Transport,
) -> Result<String> {
    let platform_id = decimal(uploader).ok_or(Error::Invalid("invalid platform uploader"))?;
    let edition = identity(work)?;
    let key = key_for(&edition);
    for (k, bytes) in [("pdf", pdf), ("source", source)] {
        ensure(
            edition[k]["bytes"] == bytes.len() && edition[k]["sha256"] == sha(bytes),
            "original file differs",
        )?;
    }
    let expected = metadata::draft(work, &key)?;
    let binding = digest(&json!({"work":work,"draft":expected,"uploader":uploader}));
    let mut job = match ledger.get(&key)? {
        Some(job) => {
            if job["key"] != key
                || job["kind"] != KIND
                || job["identity"] != edition
                || job["binding"] != binding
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
    let cursor = job["cursor"]
        .as_u64()
        .filter(|n| *n <= 7)
        .ok_or(Error::Conflict("invalid operation state"))? as usize;
    let steps = job["steps"]
        .as_object()
        .ok_or(Error::Conflict("missing operation history"))?;
    let pending = matches!(text(&job["phase"]), "uncertain" | "retry_required");
    ensure(
        steps.len() == cursor + usize::from(pending)
            && STEPS[..cursor]
                .iter()
                .all(|name| job["steps"][*name]["status"] == "confirmed")
            && (!pending || (cursor < 7 && job["steps"][STEPS[cursor]]["status"] == job["phase"])),
        "inconsistent operation history",
    )?;
    let unresolved = job["phase"] == "uncertain";
    if unresolved && cursor != 6 {
        return Err(Error::Uncertain("original draft operation is unresolved"));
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
    if cursor == 7 {
        ensure(
            job["phase"] == "published" && job["doi"] == format!("10.5281/zenodo.{id}"),
            "published receipt differs",
        )?;
        return Ok(text(&job["doi"]).to_owned());
    }
    ensure(
        pending || job["phase"] == "prepared",
        "unrecognized operation state",
    )?;
    let files = [("paper.pdf", pdf), ("source.zip", source)];
    let init = json!([{"key":"paper.pdf"},{"key":"source.zip"}]).to_string();
    let metadata = expected.to_string();
    for (i, step) in STEPS.iter().enumerate().skip(cursor) {
        let step = *step;
        let draft = format!("/{id}/draft");
        if i == cursor && i > 0 && i != 6 {
            verify_record(&read(http, &draft)?, &expected, id, platform_id, false)?;
        }
        if i == 6 {
            if unresolved {
                break;
            }
            let list = read(http, &format!("{draft}/files"))?;
            ensure(
                files_match(&list, "completed", &files),
                "draft must contain exactly both completed files",
            )?;
            for (name, bytes) in files {
                let data = http.request(
                    "GET",
                    &format!("{draft}/files/{name}/content"),
                    &[],
                    bytes.len(),
                )?;
                ensure(data == bytes, "draft content differs")?;
            }
            verify_record(&read(http, &draft)?, &expected, id, platform_id, false)?;
        }
        let (method, path, body): (&str, String, &[u8]) = match i {
            0 => ("POST", String::new(), metadata.as_bytes()),
            1 => ("POST", format!("{draft}/files"), init.as_bytes()),
            2 | 4 => {
                let (name, bytes) = files[(i - 2) / 2];
                ("PUT", format!("{draft}/files/{name}/content"), bytes)
            }
            3 | 5 => (
                "POST",
                format!("{draft}/files/{}/commit", files[(i - 3) / 2].0),
                &[],
            ),
            _ => ("POST", format!("{draft}/actions/publish"), &[]),
        };
        let request = digest(&json!([method, path, sha(body)]));
        let prior = job["steps"].get(step);
        ensure(
            policy::zenodo_may_write(
                i,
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
                prior.is_some_and(|p| p["request_sha256"] == request),
            ),
            "cannot replay an unresolved or changed request",
        )?;
        recheck(i == 6)?;
        job["phase"] = json!("uncertain");
        job["steps"][step] = json!({"status":"uncertain","request_sha256":request});
        ledger.save(&job)?;
        let response = match http.request(method, &path, body, CAP) {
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
        if i == 6 {
            ledger
                .save(&job)
                .map_err(|_| Error::Uncertain("publication receipt persistence failed"))?;
            if number(&r).ok() != Some(id) {
                return Err(Error::Uncertain("publish receipt differs"));
            }
            break;
        }
        let valid = match i {
            0 => {
                id = number(&r).map_err(|_| Error::Uncertain("draft id unknown"))?;
                job["deposit_id"] = json!(id);
                verify_record(&r, &expected, id, platform_id, false).is_ok()
            }
            1 => files_match(&r, "pending", &files),
            _ => {
                let (name, bytes) = files[(i - 2) / 2];
                r["key"] == name
                    && if i % 2 == 0 {
                        r["status"] == "pending"
                    } else {
                        r["status"] == "completed" && r["size"].as_f64() == Some(bytes.len() as f64)
                    }
            }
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
    let doi = published(id, &expected, platform_id, http).map_err(|error| match error {
        Error::Rejected(401 | 403) => error,
        _ => Error::Uncertain("published version not yet verified"),
    })?;
    job["steps"]["publish"]["status"] = json!("confirmed");
    job["phase"] = json!("published");
    job["cursor"] = json!(7);
    job["doi"] = json!(doi);
    ledger
        .save(&job)
        .map_err(|_| Error::Uncertain("publication receipt persistence failed"))?;
    Ok(doi)
}
