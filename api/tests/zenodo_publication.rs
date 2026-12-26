use super::*;
use axum::http;
use serde_json::json;
use std::cell::RefCell;
use std::time::Instant;

const DOI: &str = "10.5281/zenodo.42";
const RECORD: &str = "https://zenodo.org/api/records/42";
const REGISTRY: &str = "https://api.datacite.org/dois/10.5281/zenodo.42";

fn work() -> Value {
    let team = "The Omega Institute";
    let affiliation = "A project of ChronoAI Pte. Ltd., Singapore";
    json!({
        "work":"lean4human-4bf5122f344554c53bde2ebb8cd2b7e3d1600ad631c385a5d7cce23c7785459a",
        "current_version":1,"doi":null,"title":"Offline mock only",
        "abstract_text":"Test <sample>","published_on":"2099-02-03T00:00:00Z","license":"CC-BY-4.0",
        "pdf":{"bytes":3,"sha256":"c35b21d6ca39aa7cc3b79a705d989f1a6e88b99ab43988d74048799e3db926a3"},
        "source":{"bytes":3,"sha256":"4a70fe9aa6436e02c2dea340fbd1e352e4ef2d8ce6ca52ad25d4b95471fc8bf2"},
        "authors":[{"name":"Alex Example"},{"name":team,"affiliation":affiliation}],
        "authorship":{"track":"joint","authors_approved":true,"company_approval":"a".repeat(40)},
        "creators":[{"person_or_org":{"type":"personal","family_name":"Example","given_name":"Alex"}},
            {"person_or_org":{"type":"organizational","name":team},"affiliations":[{"name":affiliation}]}]
    })
}

fn published(work: &Value) -> (Value, Value) {
    let key = rdm::operation_key(work).unwrap();
    let mut r = rdm::metadata::draft(work, &key).unwrap();
    r["id"] = json!("42");
    r["status"] = json!("published");
    r["is_published"] = json!(true);
    r["is_draft"] = json!(false);
    r["versions"] = json!({"index":1});
    r["pids"] = json!({"doi":{"provider":"datacite","identifier":DOI}});
    r["parent"] = json!({"id":"41","pids":{"doi":{"identifier":"10.5281/zenodo.41"}}});
    r["metadata"]["creators"][0]["person_or_org"]["name"] = json!("Example, Alex");
    r["files"]["entries"] = json!({
        "paper.pdf":{"key":"paper.pdf","size":3,"links":{"content":"https://example.invalid/bad"}},
        "source.zip":{"key":"source.zip","size":3.0}
    });
    let d = json!({"data":{"id":DOI,"type":"dois","attributes":{
        "doi":DOI,"version":"1","state":"findable","titles":[{"title":work["title"]}],
        "relatedIdentifiers":[{"relationType":"IsVersionOf","relatedIdentifier":"10.5281/zenodo.41","relatedIdentifierType":"DOI"}],
        "creators":[{"name":"Example, Alex","nameType":"Personal","givenName":"Alex","familyName":"Example"},
            {"name":"The Omega Institute","nameType":"Organizational"}]
    }}});
    (r, d)
}

fn response(status: u16, bytes: Vec<u8>) -> Response {
    http::Response::builder()
        .status(status)
        .body(bytes)
        .unwrap()
        .into()
}

fn request_is_public(req: &Request, accept: &str) {
    assert_eq!(req.method(), reqwest::Method::GET);
    assert!(req.body().is_none());
    assert_eq!(req.headers()[header::ACCEPT], accept);
    assert!(!req.headers().contains_key(header::AUTHORIZATION));
    assert!(!req.headers().contains_key(header::COOKIE));
    assert!(req.url().username().is_empty() && req.url().password().is_none());
}

async fn replay(
    w: &Value,
    doi: &str,
    r: &Value,
    d: &Value,
    pdf: &[u8],
    zip: &[u8],
) -> (bool, usize) {
    let n = RefCell::new(0);
    let ok = verify_with(w, doi, async |req| {
        let i = *n.borrow();
        *n.borrow_mut() += 1;
        let (url, accept, bytes) = match i {
            0 => (RECORD.to_owned(), RDM, r.to_string().into_bytes()),
            1 => (
                REGISTRY.to_owned(),
                "application/json",
                d.to_string().into_bytes(),
            ),
            2 => (
                format!("{RECORD}/files/paper.pdf/content"),
                "*/*",
                pdf.to_vec(),
            ),
            3 => (
                format!("{RECORD}/files/source.zip/content"),
                "*/*",
                zip.to_vec(),
            ),
            _ => panic!("unexpected extra read"),
        };
        request_is_public(&req, accept);
        assert_eq!(req.url().as_str(), url);
        Some(response(200, bytes))
    })
    .await;
    let count = *n.borrow();
    (ok, count)
}

#[tokio::test]
async fn known_edition_and_independent_work_recover_by_reading_only() {
    let a = work();
    let mut b = a.clone();
    b["work"] = json!(format!("lean4human-{}", "b".repeat(64)));
    b["title"] = json!("Second synthetic work");
    let (ra, da) = published(&a);
    let (rb, db) = published(&b);
    assert_eq!(
        ra["metadata"]["subjects"][1]["subject"],
        "archive-e8efdd3509d9a68c046aefa5f5a6b16c56f4450ba653e6c75f1da3b4c1c94935"
    );
    let start = Instant::now();
    let mut later = db.clone();
    later["data"]["attributes"]["state"] = json!("registered");
    let (first, pending) = tokio::join!(
        replay(&a, DOI, &ra, &da, b"pdf", b"zip"),
        replay(&b, DOI, &rb, &later, b"pdf", b"zip")
    );
    assert_eq!((first, pending), ((true, 4), (false, 2)));
    let batch = start.elapsed();
    let recovery = Instant::now();
    assert_eq!(replay(&b, DOI, &rb, &db, b"pdf", b"zip").await, (true, 4));
    eprintln!(
        "offline two isolated fixtures: 6 GET {batch:?}, recovery 4 GET {:?}",
        recovery.elapsed()
    );
    assert_eq!(replay(&a, DOI, &rb, &db, b"pdf", b"zip").await, (false, 1));
}

#[tokio::test]
async fn bad_edition_or_doi_never_leaves_the_process() {
    let w = work();
    for doi in [
        "",
        "10.5281/zenodo.0",
        "10.5281/zenodo.042",
        "10.5281/zenodo.+42",
        "10.5281/zenodo.42/../1",
        "10.5281/zenodo.42?x",
        "10.5281/zenodo.42#x",
        "10.5281/zenodo.18446744073709551616",
        "https://doi.org/10.5281/zenodo.42",
    ] {
        assert!(!verify_with(&w, doi, async |_| panic!("unexpected request")).await);
    }
    for (path, val) in [
        ("/current_version", json!(2)),
        ("/work", json!("bad")),
        ("/pdf/bytes", json!(0)),
        ("/source/bytes", json!(31457281)),
        ("/authorship/authors_approved", json!(false)),
        ("/title", json!(" ")),
    ] {
        let mut bad = w.clone();
        *bad.pointer_mut(path).unwrap() = val;
        assert!(!verify_with(&bad, DOI, async |_| panic!("unexpected request")).await);
    }
}

#[tokio::test]
async fn record_conflicts_stop_before_registry_or_files() {
    let w = work();
    let (r, d) = published(&w);
    for (path, v) in [
        ("/id", json!("41")),
        ("/parent/id", json!("42")),
        ("/parent/pids/doi/identifier", json!(DOI)),
        ("/pids/doi/provider", json!("other")),
        ("/pids/doi/identifier", json!("10.5281/zenodo.41")),
        ("/pids", json!({})),
        ("/is_draft", json!(true)),
        ("/is_published", json!(false)),
        ("/status", json!("draft")),
        ("/versions/index", json!(2)),
        ("/metadata/version", json!("2")),
        ("/metadata/title", json!("other")),
        ("/metadata/subjects/1/subject", json!("other")),
        ("/metadata/rights/0/id", json!("other")),
        ("/access/files", json!("restricted")),
        ("/files/entries/source.zip/size", json!(4)),
        ("/files/entries/paper.pdf/key", json!("unknown")),
        ("/files/entries", json!({})),
        (
            "/metadata/creators/0/person_or_org/name",
            json!("Another, Alex"),
        ),
        ("/metadata/creators/1/person_or_org/type", json!("personal")),
        (
            "/metadata/creators/1/affiliations/0/name",
            json!("elsewhere"),
        ),
    ] {
        let mut bad = r.clone();
        *bad.pointer_mut(path).unwrap() = v;
        assert_eq!(
            replay(&w, DOI, &bad, &d, b"pdf", b"zip").await,
            (false, 1),
            "{path}"
        );
    }
    let mut extra = r.clone();
    extra["files"]["entries"]["more"] = json!({"key":"more","size":3});
    assert_eq!(
        replay(&w, DOI, &extra, &d, b"pdf", b"zip").await,
        (false, 1)
    );
}

#[tokio::test]
async fn datacite_requires_findable_version_and_ordered_creators() {
    let w = work();
    let (r, d) = published(&w);
    for (path, v) in [
        ("/data/id", json!("10.5281/zenodo.41")),
        ("/data/attributes/doi", json!("10.5281/zenodo.41")),
        ("/data/attributes/version", json!("2")),
        ("/data/attributes/state", json!("registered")),
        (
            "/data/attributes/relatedIdentifiers/0/relationType",
            json!("HasVersion"),
        ),
        ("/data/attributes/creators/1/nameType", json!("Personal")),
        ("/data/attributes/creators/0/name", json!("Other, Alex")),
        ("/data/attributes/creators/0/familyName", json!("Other")),
        ("/data/attributes/creators", json!([])),
    ] {
        let mut bad = d.clone();
        *bad.pointer_mut(path).unwrap() = v;
        assert_eq!(
            replay(&w, DOI, &r, &bad, b"pdf", b"zip").await,
            (false, 2),
            "{path}"
        );
    }
    let mut swapped = d;
    swapped["data"]["attributes"]["creators"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    assert_eq!(
        replay(&w, DOI, &r, &swapped, b"pdf", b"zip").await,
        (false, 2)
    );
}

#[tokio::test]
async fn hashes_lengths_and_http_failures_stop_without_retry() {
    let w = work();
    let (r, d) = published(&w);
    for bytes in [b"bad".as_slice(), b"pd", b"pdf!"] {
        assert_eq!(replay(&w, DOI, &r, &d, bytes, b"zip").await, (false, 3));
        assert_eq!(replay(&w, DOI, &r, &d, b"pdf", bytes).await, (false, 4));
    }
    for code in [200, 204, 206, 301, 302, 307, 401, 404, 429, 500] {
        let calls = RefCell::new(0);
        assert!(
            !verify_with(&w, DOI, async |_| {
                *calls.borrow_mut() += 1;
                Some(response(
                    code,
                    if code == 200 {
                        vec![b' '; CAP + 1]
                    } else {
                        r.to_string().into_bytes()
                    },
                ))
            })
            .await
        );
        assert_eq!(*calls.borrow(), 1);
    }
    assert!(!verify_with(&w, DOI, async |_| None).await);
}

#[test]
fn public_verification_can_be_sent_to_the_host_runtime() {
    fn assert_send(_: impl Send) {}
    let w = work();
    assert_send(verified(&w, DOI));
}

#[tokio::test]
async fn identity_conflicts_cannot_be_hidden_by_correct_organization_or_parent() {
    let mut w = work();
    w["authors"][0]["orcid"] = json!("0000-0000-0000-0001");
    w["creators"][0]["person_or_org"]["identifiers"] =
        json!([{"scheme":"orcid","identifier":"0000-0000-0000-0001"}]);
    let (mut r, mut d) = published(&w);
    d["data"]["attributes"]["creators"][0]["nameIdentifiers"] = json!([{"nameIdentifierScheme":"ORCID","nameIdentifier":"https://orcid.org/0000-0000-0000-0001"}]);
    assert_eq!(replay(&w, DOI, &r, &d, b"pdf", b"zip").await, (true, 4));
    let mut conflict = d.clone();
    conflict["data"]["attributes"]["relatedIdentifiers"].as_array_mut().unwrap().push(
        json!({"relationType":"IsVersionOf","relatedIdentifierType":"DOI","relatedIdentifier":DOI}));
    assert_eq!(
        replay(&w, DOI, &r, &conflict, b"pdf", b"zip").await,
        (false, 2)
    );
    d["data"]["attributes"]["creators"][0]["nameIdentifiers"][0]["nameIdentifier"] =
        json!("https://orcid.org/0000-0000-0000-0002");
    assert_eq!(replay(&w, DOI, &r, &d, b"pdf", b"zip").await, (false, 2));
    r["metadata"]["creators"][0]["person_or_org"]["identifiers"][0]["identifier"] =
        json!("0000-0000-0000-0002");
    assert_eq!(replay(&w, DOI, &r, &d, b"pdf", b"zip").await, (false, 1));
}

#[tokio::test]
async fn partial_content_is_rejected_even_with_an_ok_status_and_correct_digest() {
    let mut ranged = response(200, b"pdf".to_vec());
    ranged.headers_mut().insert(
        header::CONTENT_RANGE,
        header::HeaderValue::from_static("bytes 0-2/4"),
    );
    assert!(!same_file(ranged, &work()["pdf"]).await);
}

#[tokio::test]
async fn sandbox_requires_both_public_files_and_one_series_without_production_requests() {
    let mut w = work();
    w["repository"] = json!("lean4human-staging/Synthetic");
    let mut records = Vec::new();
    for (index, version) in [(1, "42"), (2, "43")] {
        w["current_version"] = json!(index);
        if index == 2 {
            w["previous_record"] = json!("42");
            w["parent_record"] = json!("41");
        }
        let (mut r, _) = published(&w);
        let doi = format!("10.5072/zenodo.{version}");
        r["id"] = json!(version);
        r["versions"]["index"] = json!(index);
        r["pids"]["doi"]["identifier"] = json!(doi);
        r["parent"]["pids"]["doi"]["identifier"] = json!("10.5072/zenodo.41");
        records.push((w.clone(), r, doi));
    }
    for index in [0, 1, 0] {
        let (w, r, doi) = &records[index];
        let send = async |req: Request| {
            assert_eq!(req.url().host_str(), Some("sandbox.zenodo.org"));
            assert!(!req.headers().contains_key(header::AUTHORIZATION));
            let base = format!("/api/records/{}", r["id"].as_str().unwrap());
            let data = match req.url().path().strip_prefix(&base).unwrap() {
                "" => r.to_string().into_bytes(),
                "/files/paper.pdf/content" => b"pdf".to_vec(),
                "/files/source.zip/content" => b"zip".to_vec(),
                _ => panic!("unexpected URL"),
            };
            Some(response(200, data))
        };
        assert_eq!(verified_parent(w, doi, send).await.as_deref(), Some("41"));
        assert!(!verify_with(w, DOI, send).await);
        let mut changed = w.clone();
        changed["parent_record"] = json!("77");
        assert!(!verify_with(&changed, doi, send).await);
    }
}
