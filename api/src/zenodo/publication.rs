//! Anonymous readback of the specific publication returned by Zenodo.
//! A failed post-publication check must never cause another deposit.
use super::rdm;
use reqwest::{header, Client, Method, Request, Response, Url};
use serde_json::Value;
use std::{future::Future, time::Duration};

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

// verus-boundary 2d16879d4e8932dbad52cbfa08a2a0d8574903c0ec133e63c87a984c65e84157 Decode the member DOI to a canonical positive record number before constructing either URL.
fn number(doi: &str, prefix: &str) -> Option<u64> {
    let digits = doi.strip_prefix(prefix)?;
    let id = digits.parse::<u64>().ok()?;
    (id > 0 && digits == id.to_string()).then_some(id)
}

// verus-boundary 3658acc3b238f4842fad6dfa363d927d559ba35af3270bdd3f60617f44ddb129 Bind the public RDM publication, version PID, distinct parent and exact file inventory to the approved draft.
fn same_record(r: &Value, expected: &Value, work: &Value, id: u64, doi: &str) -> bool {
    let Some(parent) = r["parent"]["id"].as_str() else {
        return false;
    };
    let Some(files) = r["files"]["entries"].as_object() else {
        return false;
    };
    rdm::metadata::verify(r, expected, work, id, true).is_ok()
        && r["status"] == "published"
        && r["is_draft"] == false
        && r["pids"]["doi"]["provider"] == "datacite"
        && r["pids"]["doi"]["identifier"] == doi
        && parent
            .parse::<u64>()
            .is_ok_and(|n| n > 0 && n != id && n.to_string() == parent)
        && work.get("parent_record").is_none_or(|p| p == parent)
        && r["parent"]["pids"]
            .get("doi")
            .is_none_or(|pid| pid["identifier"] == format!("{}{parent}", super::registry(work).1))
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

// verus-boundary 1c7fdb08421bbb66c516e03ab4c96794127524c2e202308ccda6d29117194603 Verify a fixed deployment's public version and both files. Only production registers a findable DOI at DataCite.
async fn verified_parent<F: Future<Output = Option<Response>>>(
    work: &Value,
    doi: &str,
    send: impl Fn(Request) -> F,
) -> Option<String> {
    let (base, prefix) = super::registry(work);
    let id = number(doi, prefix)?;
    let expected = draft(work)?;
    let record: Value = read(&send, Url::parse(&format!("{base}/{id}")).ok()?, RDM).await?;
    if !same_record(&record, &expected, work, id, doi) {
        return None;
    }
    let parent = record["parent"]["id"].as_str()?;
    if prefix == "10.5281/zenodo." {
        let d: Value = read(
            &send,
            Url::parse(&format!("{DATACITE}/{doi}")).ok()?,
            "application/json",
        )
        .await?;
        if !same_registration(&d, &expected, doi, parent) {
            return None;
        }
    } else if record["parent"]["pids"]["doi"]["identifier"] != format!("{prefix}{parent}") {
        return None;
    }
    for (kind, name) in FILES {
        let response = send(get(
            Url::parse(&format!("{base}/{id}/files/{name}/content")).ok()?,
            "*/*",
        ))
        .await?;
        if !same_file(response, &work[kind]).await {
            return None;
        }
    }
    Some(parent.to_owned())
}

#[cfg(test)]
async fn verify_with<F: Future<Output = Option<Response>>>(
    work: &Value,
    doi: &str,
    send: impl Fn(Request) -> F,
) -> bool {
    verified_parent(work, doi, send).await.is_some()
}

// verus-boundary 148d770bcf9e7ca37cbc1632c8730a311e4fde4b17101044b859ca0539b68d1e Keep the production and sandbox registries separate and return only the verified concept identifier.
pub(super) async fn verified(work: &Value, doi: &str) -> Option<String> {
    let client = client()?;
    verified_parent(work, doi, |req| {
        let client = &client;
        async move { client.execute(req).await.ok() }
    })
    .await
}
#[cfg(test)]
#[path = "../../tests/zenodo_publication.rs"]
mod tests;
