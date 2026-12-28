//! Anonymous readback of the specific publication returned by Zenodo.
//! A failed post-publication check must never cause another deposit.
use super::rdm;
use reqwest::{header, Client, Method, Request, Response, Url};
use serde_json::Value;
use std::{future::Future, time::Duration};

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

// verus-boundary 2049359f8df6c70d36596b99314f889119f9d9b85d4ae52eb92abd68e456c375 Bind the public RDM publication, version PID, distinct parent and exact file inventory to the approved draft.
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
        && r["pids"]["doi"]["identifier"] == doi
        && parent
            .parse::<u64>()
            .is_ok_and(|n| n > 0 && n != id && n.to_string() == parent)
        && work.get("parent_record").is_none_or(|p| p == parent)
        && files.len() == FILES.len()
        && FILES.iter().all(|&(kind, name)| {
            files.get(name).is_some_and(|item| {
                item["key"] == name
                    && item.get("status").is_none_or(|s| s == "completed")
                    && item["size"].as_f64() == work[kind]["bytes"].as_f64()
            })
        })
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

// verus-boundary 4e5a074d62b4ad62774c9f1ac993fb20bb267ddc77bd8fb1b15b71184748962f Check the Zenodo version record and both files at the configured origin.
async fn verified_parent<F: Future<Output = Option<Response>>>(
    origin: &str,
    work: &Value,
    doi: &str,
    send: impl Fn(Request) -> F,
) -> Option<String> {
    let base = format!("{origin}/api/records");
    let (prefix, id) = rdm::record(doi)?;
    if !matches!(
        (origin, prefix),
        ("https://zenodo.org", "10.5281") | ("https://sandbox.zenodo.org", "10.5072")
    ) {
        return None;
    }
    let expected = draft(work)?;
    let record: Value = read(&send, Url::parse(&format!("{base}/{id}")).ok()?, RDM).await?;
    if !same_record(&record, &expected, work, id, doi) {
        return None;
    }
    let parent = record["parent"]["id"].as_str()?;
    if record["parent"]["pids"]["doi"]["identifier"] != format!("{prefix}/zenodo.{parent}") {
        return None;
    }
    for (kind, name) in FILES {
        let mut response = send(get(
            Url::parse(&format!("{base}/{id}/files/{name}/content")).ok()?,
            "*/*",
        ))
        .await?;
        if response.status() == reqwest::StatusCode::FOUND {
            response = send(get(rdm::download(response.headers())?, "*/*")).await?;
        }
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
    verified_parent("https://zenodo.org", work, doi, send)
        .await
        .is_some()
}

// verus-boundary 12e8085801bc804f019007f0fc68beeac325b003f081c3369a2bc3e50a553b7f Use the original publishing service to verify the version and concept identifier.
pub(super) async fn verified(origin: &str, work: &Value, doi: &str) -> Option<String> {
    let client = client()?;
    verified_parent(origin, work, doi, |req| {
        let client = &client;
        async move {
            let stage = if req.url().origin().ascii_serialization() != origin {
                "verify_gateway"
            } else if req.url().path().ends_with("/content") {
                "verify_file"
            } else {
                "verify_record"
            };
            let now = std::time::Instant::now();
            let result = client.execute(req).await;
            super::observe_http(stage, now, result.as_ref().map(Response::status));
            result.ok()
        }
    })
    .await
}
#[cfg(test)]
#[path = "../../tests/zenodo_publication.rs"]
mod tests;
