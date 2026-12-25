//! Anonymous readback only. Search cannot replace the durable per-work claim.
//! A failed post-publication check must never cause another deposit.
use super::rdm;
use reqwest::{header, Client, Method, Request, Response, Url};
use serde::Deserialize;
use serde_json::Value;
use std::{future::Future, time::Duration};

const RECORDS: &str = "https://zenodo.org/api/records";
const DATACITE: &str = "https://api.datacite.org/dois";
const RDM: &str = "application/vnd.inveniordm.v1+json";
const CAP: usize = 2 * 1024 * 1024;
const FILES: [(&str, &str); 2] = [("pdf", "paper.pdf"), ("source", "source.zip")];

// verus-boundary 321c1abde53c26b968e4757d8ffa8170807b7e7cd095602aa3ca51e1790bfef0 Build a credential-free HTTPS client with a per-read deadline and no proxy, redirects or retries.
fn client() -> Option<Client> {
    Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(60))
        .user_agent("Lean4Human-Zenodo/1.0")
        .build()
        .ok()
}

// verus-boundary aa5c86123918aa68e63a9fe850ee8891cbd6d484534cf21afda93e4ef206afbd Create a GET for an internally constructed registry URL and its fixed representation.
fn get(url: Url, accept: &'static str) -> Request {
    let mut req = Request::new(Method::GET, url);
    req.headers_mut()
        .insert(header::ACCEPT, header::HeaderValue::from_static(accept));
    req
}

// verus-boundary b35bfb01d20b0e3b7fec0cea5562a9c688f25fb80d55322afc446005ddf54ac6 Pass bounded HTTP chunks to the JSON buffer or digest and return the number of bytes actually read.
async fn consume(mut r: Response, cap: usize, mut receive: impl FnMut(&[u8])) -> Option<usize> {
    if r.status() != reqwest::StatusCode::OK
        || r.headers().contains_key(header::CONTENT_RANGE)
        || r.content_length().is_some_and(|n| n > cap as u64)
    {
        return None;
    }
    let mut count = 0;
    while let Some(chunk) = r.chunk().await.ok()? {
        if chunk.len() > cap - count {
            return None;
        }
        count += chunk.len();
        receive(&chunk);
    }
    Some(count)
}

// verus-boundary d0fb32a73b6f6bac14dc3af0c6c3bef61a8356d4153a286677e9bc5ec91bea23 Read one capped JSON representation from a fixed registry endpoint without following response links.
async fn read<F: Future<Output = Option<Response>>, T: serde::de::DeserializeOwned>(
    send: &impl Fn(Request) -> F,
    url: Url,
    accept: &'static str,
) -> Option<T> {
    let response = send(get(url, accept)).await?;
    let mut bytes = Vec::new();
    consume(response, CAP, |chunk| bytes.extend_from_slice(chunk)).await?;
    serde_json::from_slice(&bytes).ok()
}

// verus-boundary bba853215eb74ca015b301fabaadaf0fadcce26a24ef4ffd7434c8f838ed2ef9 Rebuild the approved upload metadata from the original frozen work and its two file descriptors.
fn draft(work: &Value) -> Option<Value> {
    rdm::metadata::draft(work, &rdm::operation_key(work).ok()?).ok()
}

// verus-boundary a5d72194037e64d44e9d6875103bf765a40f7f2e2538b22742ba8759172cc8d4 Decode the member DOI to a canonical positive record number before constructing either URL.
fn number(doi: &str) -> Option<u64> {
    let digits = doi.strip_prefix("10.5281/zenodo.")?;
    let id = digits.parse::<u64>().ok()?;
    (id > 0 && digits == id.to_string()).then_some(id)
}

// verus-boundary f66f4b5a56026999a4e48a683c40468c1ba7d629a4236f51a5d4c642aa932bd1 Bind the public RDM publication, version PID, distinct parent and exact file inventory to the approved draft.
fn same_record(r: &Value, expected: &Value, work: &Value, id: u64, doi: &str) -> bool {
    let Some(parent) = r["parent"]["id"].as_str() else {
        return false;
    };
    let Some(files) = r["files"]["entries"].as_object() else {
        return false;
    };
    rdm::metadata::verify(r, expected, id, true).is_ok()
        && r["status"] == "published"
        && r["is_draft"] == false
        && r["pids"]["doi"]["provider"] == "datacite"
        && r["pids"]["doi"]["identifier"] == doi
        && parent
            .parse::<u64>()
            .is_ok_and(|n| n > 0 && n != id && n.to_string() == parent)
        && r["parent"]["pids"]
            .get("doi")
            .is_none_or(|pid| pid["identifier"] == format!("10.5281/zenodo.{parent}"))
        && files.len() == FILES.len()
        && FILES.iter().all(|&(kind, name)| {
            files.get(name).is_some_and(|item| {
                item["key"] == name
                    && item.get("status").is_none_or(|s| s == "completed")
                    && item["size"].as_f64() == work[kind]["bytes"].as_f64()
            })
        })
}

// verus-boundary 62859b7cec9781500ace58723f2ada68a73c8036993902da25091c1e4885cc25 Compare a DataCite creator with the same ordered RDM person or organization, including any personal name parts.
fn same_creator(c: &Value, approved: &Value) -> bool {
    let p = &approved["person_or_org"];
    if let Some(ids) = c.get("nameIdentifiers") {
        let Some(ids) = ids.as_array() else {
            return false;
        };
        for identifier in ids {
            if identifier["nameIdentifierScheme"] == "ORCID" {
                let Some(value) = identifier["nameIdentifier"].as_str() else {
                    return false;
                };
                if p["identifiers"][0]["identifier"]
                    != value.strip_prefix("https://orcid.org/").unwrap_or(value)
                {
                    return false;
                }
            }
        }
    }
    if p["type"] == "organizational" {
        return c["nameType"] == "Organizational"
            && c["name"] == p["name"]
            && c["familyName"].is_null()
            && c["givenName"].is_null();
    }
    let (Some(family), Some(given)) = (p["family_name"].as_str(), p["given_name"].as_str()) else {
        return false;
    };
    c["nameType"] == "Personal"
        && (c["name"] == format!("{family}, {given}") || c["name"] == format!("{given} {family}"))
        && c.get("givenName").is_none_or(|v| v == given)
        && c.get("familyName").is_none_or(|v| v == family)
}

// verus-boundary 8102cee012419334f67ee86e6fecedbbc566270c478e725f5729a44a5c83a78f Decode the findable DataCite DOI, edition, title, parent relation and ordered creators for the same published record.
fn same_registration(d: &Value, expected: &Value, doi: &str, parent: &str) -> bool {
    let a = &d["data"]["attributes"];
    let m = &expected["metadata"];
    let (Some(actual), Some(approved)) = (a["creators"].as_array(), m["creators"].as_array())
    else {
        return false;
    };
    d["data"]["id"] == doi
        && d["data"]["type"] == "dois"
        && a["doi"] == doi
        && a["state"] == "findable"
        && a["version"] == m["version"]
        && a["titles"][0]["title"] == m["title"]
        && a["relatedIdentifiers"].as_array().is_some_and(|relations| {
            let mut parents = relations
                .iter()
                .filter(|rel| rel["relationType"] == "IsVersionOf");
            !relations
                .iter()
                .any(|rel| rel["relationType"] == "HasVersion")
                && parents.next().is_some_and(|rel| {
                    rel["relatedIdentifierType"] == "DOI"
                        && rel["relatedIdentifier"] == format!("10.5281/zenodo.{parent}")
                })
                && parents.next().is_none()
        })
        && actual.len() == approved.len()
        && actual.iter().zip(approved).all(|(c, p)| same_creator(c, p))
}

// verus-boundary 7f85ce232f2b9d28d5729505a209307fbc59d17c3f67c7b4274e7952131de44c Stream the fixed file into SHA-256 and compare its length and lowercase digest with the frozen descriptor.
async fn same_file(r: Response, descriptor: &Value) -> bool {
    use std::fmt::Write;
    let Some(size) = descriptor["bytes"].as_u64() else {
        return false;
    };
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    if consume(r, size as usize, |part| context.update(part)).await != Some(size as usize) {
        return false;
    }
    let mut hash = String::with_capacity(64);
    for b in context.finish().as_ref() {
        write!(hash, "{b:02x}").expect("write to string");
    }
    descriptor["sha256"] == hash
}

// verus-boundary 03ec7ec75c5bbd4a0626dea3b2ba2327b26f044e1c17dc4b497288f836a5c253 Read just the version record, its DataCite registration and both fixed file paths, stopping on missing evidence.
async fn verify_with<F: Future<Output = Option<Response>>>(
    work: &Value,
    doi: &str,
    send: impl Fn(Request) -> F,
) -> bool {
    let (Some(id), Some(expected)) = (number(doi), draft(work)) else {
        return false;
    };
    let (Ok(zenodo), Ok(datacite)) = (
        Url::parse(&format!("{RECORDS}/{id}")),
        Url::parse(&format!("{DATACITE}/{doi}")),
    ) else {
        return false;
    };
    let Some(record) = read(&send, zenodo, RDM).await else {
        return false;
    };
    if !same_record(&record, &expected, work, id, doi) {
        return false;
    }
    let Some(d) = read(&send, datacite, "application/json").await else {
        return false;
    };
    if !same_registration(
        &d,
        &expected,
        doi,
        record["parent"]["id"].as_str().unwrap_or_default(),
    ) {
        return false;
    }
    for (kind, name) in FILES {
        let Ok(url) = Url::parse(&format!("{RECORDS}/{id}/files/{name}/content")) else {
            return false;
        };
        let Some(r) = send(get(url, "*/*")).await else {
            return false;
        };
        if !same_file(r, &work[kind]).await {
            return false;
        }
    }
    true
}

// verus-boundary 12ebad8526e22eebb414e437f226bb6b77b0bb0f39350d440ac034861789795c Run anonymous readback for a previously published DOI using the frozen pre-upload work with a null DOI.
pub(super) async fn verified(work: &Value, doi: &str) -> bool {
    let Some(client) = client() else { return false };
    verify_with(work, doi, |req| {
        let client = &client;
        async move { client.execute(req).await.ok() }
    })
    .await
}

#[derive(Deserialize)]
struct Search {
    hits: Hits,
    error: Option<serde::de::IgnoredAny>,
    errors: Option<Vec<serde::de::IgnoredAny>>,
    status: Option<u16>,
    links: Option<Links>,
    #[serde(default)]
    timed_out: bool,
    #[serde(rename = "_shards")]
    shards: Option<Shards>,
}
#[derive(Deserialize)]
struct Links {
    next: Option<serde::de::IgnoredAny>,
}
#[derive(Deserialize)]
struct Shards {
    failed: u64,
}
#[derive(Deserialize)]
struct Hits {
    hits: Vec<serde::de::IgnoredAny>,
    total: Count,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Count {
    Exact(u64),
    Estimate { value: u64, relation: String },
}

// verus-boundary 20bf137d026fe2cc9652d724fc1c76b7ce02597d218e49662a4f1433f12f89bf Map the search status, pagination links, shard failures and exact hit count to the preflight decision.
fn empty_search(s: Search) -> bool {
    !s.timed_out
        && s.error.is_none()
        && s.errors.is_none_or(|errors| errors.is_empty())
        && s.status.is_none_or(|status| status == 200)
        && s.links.is_none_or(|links| links.next.is_none())
        && s.shards.is_none_or(|shards| shards.failed == 0)
        && s.hits.hits.is_empty()
        && match s.hits.total {
            Count::Exact(n) => n == 0,
            Count::Estimate { value, relation } => value == 0 && relation == "eq",
        }
}

// verus-boundary 895fea00d2908c6060498dd3e2a9fe446bdc837d164afd4df20582b0f98c25bf Encode two quoted search phrases as one all-versions Zenodo query and read its bounded result.
async fn unique_with<F: Future<Output = Option<Response>>>(
    work: &Value,
    send: impl Fn(Request) -> F,
) -> bool {
    let (Some(key), Some(title)) = (work["work"].as_str(), work["title"].as_str()) else {
        return false;
    };
    if draft(work).is_none() || title.chars().any(char::is_control) {
        return false;
    }
    let title = title.replace('\\', "\\\\").replace('"', "\\\"");
    let Ok(mut url) = Url::parse(RECORDS) else {
        return false;
    };
    url.query_pairs_mut()
        .append_pair("q", &format!(r#""{key}" OR "{title}""#))
        .append_pair("all_versions", "true")
        .append_pair("size", "1");
    read(&send, url, RDM).await.is_some_and(empty_search)
}

// verus-boundary 591c9c309a97d10d244b133d2ef73b18aead68cf0ef7da6c80c2143addd083c0 Check public duplicate evidence before first submission and stop on any search or client failure.
pub(super) async fn unique(work: &Value) -> bool {
    let Some(client) = client() else { return false };
    unique_with(work, |req| {
        let client = &client;
        async move { client.execute(req).await.ok() }
    })
    .await
}

#[cfg(test)]
#[path = "../../tests/zenodo_publication.rs"]
mod tests;
