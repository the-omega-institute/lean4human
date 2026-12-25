#[test]
fn public_contract_exposes_versioned_assets_only_on_demand() {
    use utoipa::OpenApi;
    let spec = serde_json::to_value(crate::problems::ProblemCatalog::openapi()).unwrap();
    let base = "/api/v1/problems/{problemId}/solution-paper";
    for (suffix, media) in [
        ("", "application/json"),
        ("/{commit}/paper.pdf", "application/pdf"),
        ("/{commit}/source.zip", "application/zip"),
    ] {
        let path = format!("{base}{suffix}");
        let get = &spec["paths"][&path]["get"];
        for status in ["200", "404", "503"] {
            assert!(get["responses"][status].is_object(), "{path} {status}");
        }
        assert!(
            get["responses"]["200"]["content"][media].is_object(),
            "{get}"
        );
    }
}

use super::*;
use crate::{
    auth::tests::MockServer,
    provisioning::tests::{github_at, NAME},
};
use axum::{extract::Request, response::IntoResponse, Router};
use serde_json::{json, Value};
use std::{
    io::{Cursor, Write},
    sync::{Arc, Mutex},
    time::Instant,
};

const FIRST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MERGE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const LATER: &str = "cccccccccccccccccccccccccccccccccccccccc";
const TEX: &[u8] = b"\\documentclass{article}\n\\begin{document}Proof.\\end{document}\n";
const REPO: &str = "lean4human/test";
const TARGET: &str = "c40c9b0d14e28bd1e6bbf8c5876b3b0c8f408bed7b4be0438f966a1a72c89c4e";

fn zip_source(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, bytes) in files {
        writer
            .start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

struct Fixture {
    run: Value,
    merge: Value,
    changed_page: Option<usize>,
    merge_base: &'static str,
    repo: Value,
    tag: Value,
    release: Value,
    manifest: Value,
    pdf: Vec<u8>,
    source: Vec<u8>,
    main: &'static str,
    outage: bool,
    missing_tag: bool,
    requests: usize,
    bytes: usize,
}

impl Fixture {
    fn new() -> Self {
        let pdf = crate::papers::files::tests::one_page();
        let source = zip_source(&[("note.tex", TEX)]);
        let bot = json!({"type":"Bot","login":"github-actions[bot]","id":41898282});
        let tag = format!("solution-paper-{MERGE}");
        let repo = json!({"id":42,"full_name":REPO,"private":false,"default_branch":"main"});
        let mut fixture = Self {
            merge: json!({"sha":MERGE,"parents":[{"sha":FIRST},{"sha":LATER}],
                "files":[{"filename":"paper/note.tex","status":"added"}]}),
            changed_page: None,
            merge_base: MERGE,
            run: json!({"id":1,"repository":repo,"head_repository":repo,"head_sha":MERGE,"head_branch":"main",
                "event":"push","path":".github/workflows/layer-lean4human-solution-paper.yml",
                "status":"completed","conclusion":"success"}),
            repo,
            tag: json!({"ref":format!("refs/tags/{tag}"),"object":{"type":"commit","sha":MERGE}}),
            release: json!({"id":12,"tag_name":tag,"target_commitish":MERGE,"author":bot,
                "draft":false,"prerelease":false,"assets":[]}),
            manifest: json!({"schema":"lean4human.solution-paper.v1","repository":REPO,"commit":MERGE,
                "target_digest":TARGET,"tex_sha256":hash(TEX),"pdf_sha256":hash(&pdf),"source_sha256":hash(&source)}),
            pdf,
            source,
            main: MERGE,
            outage: false,
            missing_tag: false,
            requests: 0,
            bytes: 0,
        };
        fixture.assets();
        fixture
    }

    fn assets(&mut self) {
        let manifest = serde_json::to_vec(&self.manifest).unwrap();
        self.release["assets"] = [("manifest.json", &manifest),("paper.pdf",&self.pdf),("source.zip",&self.source)]
            .into_iter().enumerate().map(|(i,(name,data))| json!({
                "id": i+1,"state":"uploaded","name":name,"size":data.len(),"uploader":self.release["author"],
                "digest":format!("sha256:{}", hash(data))
            })).collect();
    }

    fn respond(&mut self, path: &str, accept: &str) -> Response {
        self.requests += 1;
        if self.outage {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        let body = match path {
            "/actions/workflows/layer-lean4human-solution-paper.yml/runs?branch=main&event=push&per_page=1" => {
                let runs = if self.run.is_null() { vec![] } else { vec![self.run.clone()] };
                json!({"workflow_runs":runs}).to_string().into_bytes()
            }
            "" => self.repo.to_string().into_bytes(),
            "/branches/main" => json!({"name":"main","protected":true,"commit":{"sha":self.main}}).to_string().into_bytes(),
            p if p.starts_with(&format!("/commits/{MERGE}?per_page=100&page=")) => {
                let page = p.rsplit_once('=').unwrap().1.parse::<usize>().unwrap();
                assert!((1..=6).contains(&page));
                let mut merge = self.merge.clone();
                merge["files"] = json!(self.merge["files"].as_array().unwrap().iter()
                    .skip((page-1)*100).take(100).collect::<Vec<_>>());
                if self.changed_page == Some(page) {
                    merge["parents"][1]["sha"] = json!(FIRST);
                }
                merge.to_string().into_bytes()
            }
            p if p==format!("/compare/{MERGE}...{}?per_page=1",self.main) =>
                json!({"base_commit":{"sha":MERGE},"merge_base_commit":{"sha":self.merge_base}}).to_string().into_bytes(),
            p if p==format!("/git/ref/tags/solution-paper-{MERGE}") => {
                if self.missing_tag { return StatusCode::NOT_FOUND.into_response(); }
                self.tag.to_string().into_bytes()
            }
            p if p==format!("/releases/tags/solution-paper-{MERGE}") => self.release.to_string().into_bytes(),
            p if p==format!("/contents/paper/note.tex?ref={MERGE}") || p==format!("/contents/paper/note.tex?ref={}",self.main) => {
                assert_eq!(accept, "application/vnd.github.raw+json");
                if p.ends_with(NEW) { b"new".to_vec() } else { TEX.to_vec() }
            }
            p if p.starts_with("/releases/assets/") => {
                assert_eq!(accept,"application/octet-stream");
                match p {
                    "/releases/assets/1" => serde_json::to_vec(&self.manifest).unwrap(),
                    "/releases/assets/2" => self.pdf.clone(),
                    "/releases/assets/3" => self.source.clone(),
                    _ => panic!("{p}"),
                }
            }
            _ => panic!("unexpected GitHub request: {path}"),
        };
        self.bytes += body.len();
        body.into_response()
    }
}

async fn server() -> (MockServer, Arc<Mutex<Fixture>>) {
    let data = Arc::new(Mutex::new(Fixture::new()));
    let provider = Router::new().fallback({
        let data = data.clone();
        move |request: Request| {
            let data = data.clone();
            async move {
                let (parts, body) = request.into_parts();
                if parts.uri.path()=="/app/installations/20/access_tokens" {
                    let request:Value=serde_json::from_slice(&axum::body::to_bytes(body,4096).await.unwrap()).unwrap();
                    assert_eq!(request["repository_ids"],json!([42]));
                    assert_eq!(request["permissions"],json!({"contents":"read","actions":"read","checks":"read","pull_requests":"read"}));
                    return (StatusCode::CREATED,Json(json!({"token":"fixture"}))).into_response();
                }
                assert_eq!(parts.method, Method::GET);
                assert_eq!(parts.headers["authorization"],"Bearer fixture");
                let path = parts.uri.path_and_query().unwrap().as_str().strip_prefix("/repositories/42").unwrap();
                data.lock().unwrap().respond(path,parts.headers["accept"].to_str().unwrap())
            }
        }
    });
    (MockServer::start(provider).await, data)
}

#[tokio::test]
async fn release_requires_the_current_main_run_and_verified_bytes() {
    let (server, data) = server().await;
    let github = github_at(server.url.clone());
    let access = github.proof_access("20", 42).await.unwrap();
    let http = reqwest::Client::new();
    let topic = Topic {
        problem: NAME.into(),
        installation: "20".into(),
        id: 42,
        repository: REPO.into(),
        target: TARGET.into(),
        first: FIRST.into(),
        proof: LATER.into(),
    };
    let reader = Reader {
        access: &access,
        http: &http,
        topic: &topic,
    };
    let cache = Cache::default();
    let good = data.lock().unwrap().run.take();
    let start = Instant::now();
    assert_eq!(reader.load(&cache, None).await.err().unwrap().0, 404);
    {
        let mut f = data.lock().unwrap();
        assert_eq!(f.requests, 1);
        println!(
            "no paper: {} GitHub GETs, {} response bytes, {:?}",
            f.requests,
            f.bytes,
            start.elapsed()
        );
        f.requests = 0;
        f.bytes = 0;
        f.run = good;
        f.outage = true;
    }
    assert_eq!(reader.load(&cache, None).await.err().unwrap().0, 503);
    data.lock().unwrap().outage = false;
    data.lock().unwrap().requests = 0;
    for requested in [None, Some(MERGE)] {
        let start = Instant::now();
        let result = reader.load(&cache, requested).await.unwrap();
        let mut f = data.lock().unwrap();
        assert_eq!(result.pdf.as_ref(), f.pdf.as_slice());
        assert_eq!(result.source.as_ref(), f.source.as_slice());
        assert_eq!(f.requests, if requested.is_some() { 5 } else { 10 });
        println!(
            "paper {requested:?}: {} GitHub GETs, {} response bytes, {:?}",
            f.requests,
            f.bytes,
            start.elapsed()
        );
        f.requests = 0;
        f.bytes = 0;
    }
    // Warm version lookups still check the current publication. Requests for
    // the old commit must never get the bytes cached by a concurrent reader.
    let start = Instant::now();
    let readers = (0..8).map(|client| {
        let (reader, cache) = (&reader, &cache);
        async move {
            let mut elapsed = Vec::new();
            for i in 0..4 {
                let current = (client + i) % 2 == 0;
                let commit = if current { MERGE } else { FIRST };
                let before = Instant::now();
                let result = reader.load(cache, Some(commit)).await;
                elapsed.push(before.elapsed());
                if current {
                    let paper = result.unwrap();
                    assert_eq!(paper.metadata.commit, MERGE);
                    assert_eq!(hash(&paper.pdf), paper.metadata.pdf_sha256);
                    assert_eq!(hash(&paper.source), paper.metadata.source_sha256);
                } else {
                    assert_eq!(result.err().unwrap().0, 404);
                }
            }
            elapsed
        }
    });
    let samples = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        futures_util::future::join_all(readers),
    )
    .await
    .expect("concurrent paper lookups exceeded the local request budget");
    let mut times: Vec<_> = samples.into_iter().flatten().collect();
    times.sort_unstable();
    assert_eq!(times.len(), 32);
    {
        let f = data.lock().unwrap();
        assert_eq!(f.requests, 16 * (5 + 1));
        println!(
            "8 clients, 16 hits and 16 stale commits, {} GETs, {} bytes, p95 {:?}, total {:?}",
            f.requests,
            f.bytes,
            times[30],
            start.elapsed()
        );
    }
    data.lock().unwrap().main = LATER;
    reader.load(&cache, None).await.unwrap();
    data.lock().unwrap().main = NEW;
    assert_eq!(reader.load(&cache, None).await.err().unwrap().0, 404);
    data.lock().unwrap().main = LATER;
    data.lock().unwrap().missing_tag = true;
    assert_eq!(reader.load(&cache, None).await.err().unwrap().0, 404);
    data.lock().unwrap().missing_tag = false;
    data.lock().unwrap().merge["files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"filename":"Lean/Proof.lean","status":"modified"}));
    assert_eq!(
        reader.load(&Cache::default(), None).await.err().unwrap().0,
        404
    );
    data.lock().unwrap().merge["files"]
        .as_array_mut()
        .unwrap()
        .pop();
    data.lock().unwrap().run["conclusion"] = json!("failure");
    assert_eq!(reader.load(&cache, None).await.err().unwrap().0, 404);
}

#[tokio::test]
async fn manuscript_after_the_first_300_files_must_belong_to_the_same_merge() {
    let (server, data) = server().await;
    let github = github_at(server.url.clone());
    let access = github.proof_access("20", 42).await.unwrap();
    let http = reqwest::Client::new();
    let mut topic = Topic {
        problem: NAME.into(),
        installation: "20".into(),
        id: 42,
        repository: REPO.into(),
        target: TARGET.into(),
        first: MERGE.into(),
        proof: LATER.into(),
    };
    {
        let mut f = data.lock().unwrap();
        let mut files: Vec<_> = (0..512)
            .map(|i| {
                json!({
                    "filename":format!("lean/proofs/proposition/Modules/M{i}.lean"),"status":"added"
                })
            })
            .collect();
        files.push(json!({"filename":"lean/proofs/proposition/Solution.lean","status":"added"}));
        files.push(f.merge["files"][0].clone());
        f.merge["files"] = json!(files);
    }
    let reader = Reader {
        access: &access,
        http: &http,
        topic: &topic,
    };
    let start = Instant::now();
    let paper = reader.load(&Cache::default(), None).await.unwrap();
    assert_eq!(paper.metadata.commit, MERGE);
    {
        let mut f = data.lock().unwrap();
        println!(
            "514 files: {} GETs, {} bytes, {:?}",
            f.requests,
            f.bytes,
            start.elapsed()
        );
        assert_eq!(f.requests, 15);
        f.changed_page = Some(4);
    }
    assert_eq!(
        reader.load(&Cache::default(), None).await.err().unwrap().0,
        404
    );
    data.lock().unwrap().changed_page = None;
    topic.first = FIRST.into();
    let reader = Reader {
        access: &access,
        http: &http,
        topic: &topic,
    };
    assert_eq!(
        reader.load(&Cache::default(), None).await.err().unwrap().0,
        404
    );
}

#[tokio::test]
async fn rejects_cross_repository_versions_bad_assets_and_mixed_sources() {
    let (server, data) = server().await;
    let github = github_at(server.url.clone());
    let access = github.proof_access("20", 42).await.unwrap();
    let http = reqwest::Client::new();
    let topic = Topic {
        problem: NAME.into(),
        installation: "20".into(),
        id: 42,
        repository: REPO.into(),
        target: TARGET.into(),
        first: MERGE.into(),
        proof: LATER.into(),
    };
    let reader = Reader {
        access: &access,
        http: &http,
        topic: &topic,
    };
    let mutations: &[fn(&mut Fixture)] = &[
        |f| f.repo["id"] = json!(43),
        |f| {
            f.main = LATER;
            f.merge_base = FIRST;
        },
        |f| f.merge["parents"][1]["sha"] = json!(FIRST),
        |f| f.merge["files"][0]["status"] = json!("removed"),
        |f| f.merge["parents"] = json!([{"sha":FIRST}]),
        |f| f.run["event"] = json!("pull_request"),
        |f| f.run["head_repository"]["id"] = json!(43),
        |f| f.tag["object"]["sha"] = json!(FIRST),
        |f| f.release["prerelease"] = json!(true),
        |f| f.release["author"]["id"] = json!(1),
        |f| f.release["assets"][1]["uploader"]["id"] = json!(1),
        |f| f.release["assets"][1]["size"] = json!(16 * 1024 * 1024 + 1),
        |f| f.release["assets"][0]["size"] = json!(1025),
        |f| f.release["assets"][2]["size"] = json!(257 * 1024 + 1),
        |f| f.pdf.push(0),
        |f| f.source[0] ^= 1,
        |f| f.release["assets"][1]["digest"] = json!("sha256:bad"),
        |f| f.release["assets"][2]["name"] = json!("paper.pdf"),
        |f| {
            let m = &f.manifest;
            f.manifest = json!([
                m["schema"],
                m["repository"],
                m["commit"],
                m["target_digest"],
                m["tex_sha256"],
                m["pdf_sha256"],
                m["source_sha256"]
            ]);
            f.assets();
        },
        |f| {
            f.manifest["target_digest"] = json!("1".repeat(64));
            f.assets();
        },
        |f| {
            f.manifest["commit"] = json!(FIRST);
            f.assets();
        },
        |f| {
            f.manifest["repository"] = json!("lean4human-staging/test");
            f.assets();
        },
        |f| {
            f.manifest["pdf_sha256"] = json!("a".repeat(64));
            f.assets();
        },
        |f| {
            f.manifest["source_sha256"] = json!("a".repeat(64));
            f.assets();
        },
        |f| {
            f.manifest["tex_sha256"] = json!("a".repeat(64));
            f.assets();
        },
        |f| {
            f.pdf = b"%PDF-broken".to_vec();
            f.manifest["pdf_sha256"] = json!(hash(&f.pdf));
            f.assets();
        },
        |f| {
            f.source = zip_source(&[("note.tex", b"other")]);
            f.manifest["source_sha256"] = json!(hash(&f.source));
            f.assets();
        },
        |f| {
            f.source = zip_source(&[("paper/note.tex", TEX)]);
            f.manifest["source_sha256"] = json!(hash(&f.source));
            f.assets();
        },
        |f| {
            f.source = zip_source(&[("note.tex", TEX), ("other", b"data")]);
            f.manifest["source_sha256"] = json!(hash(&f.source));
            f.assets();
        },
    ];
    for (i, mutate) in mutations.iter().enumerate() {
        let mut f = Fixture::new();
        mutate(&mut f);
        *data.lock().unwrap() = f;
        assert_eq!(
            reader
                .load(&Cache::default(), None)
                .await
                .err()
                .map(|e| e.0),
            Some(StatusCode::NOT_FOUND),
            "mutation {i}"
        );
    }
}

const NEW: &str = "dddddddddddddddddddddddddddddddddddddddd";

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn public_downloads_require_the_original_receipt_and_preserve_its_attribution() {
    use crate::auth::tests::{defaults, mongo_fixture, verified_receipt_fixture};
    use crate::provisioning::tests::settings;
    use axum::body::{to_bytes, Body};
    use mongodb::bson::{oid::ObjectId, Document};
    use tower::ServiceExt;

    let (mut env, db) = mongo_fixture().await;
    env.extend(settings());
    let (provider, data) = server().await;
    let mut app = crate::Application::new(defaults(), &env).await.unwrap();
    let mutable = Arc::get_mut(&mut app).unwrap();
    mutable
        .problem_provisioner
        .set_test_origin(provider.url.clone());
    // The DOI service is independent. Refuse the proxy tunnel locally so no
    // real catalog request is sent, and count exactly which handler used it.
    let lookups = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = lookups.clone();
    let proxy = MockServer::start(Router::new().fallback(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        async { StatusCode::FORBIDDEN }
    }))
    .await;
    mutable.http = reqwest::Client::builder()
        .proxy(reqwest::Proxy::https(proxy.url.clone()).unwrap())
        .build()
        .unwrap();
    let problems = db.collection::<Document>("proofProblems");
    let records = db.collection::<Document>("proofRecords");
    let baseline = "e".repeat(40);
    let receipt = ObjectId::new();
    let accepted = doc! {"proofId":receipt,"mergeSha":MERGE};
    problems.insert_one(doc!{
        "problemId": NAME,"stage":"ready","title":"Example","statement":"A","source":"B","leanStatement":"C",
        "repository":{"id":"42","installationId":"20","url":format!("https://github.com/{REPO}")},
        "target":{"id":"P","digest":TARGET,"baselineSha":&baseline,"sourcePath":"Lean/Statement.lean","proofPath":"Lean/Proof.lean"},
        "acceptedSolution": &accepted
    }).await.unwrap();
    let routes = crate::router(app.clone()).await.unwrap();
    let get = |url: String| {
        let routes = routes.clone();
        async move {
            let request = Request::get(url).body(Body::empty()).unwrap();
            let (parts, body) = routes.oneshot(request).await.unwrap().into_parts();
            let bytes = to_bytes(body, 1024 * 1024).await.unwrap();
            (parts, bytes)
        }
    };
    let url = format!("/api/v1/problems/{NAME}/solution-paper");
    assert_eq!(get(url.clone()).await.0.status, 404);
    assert_eq!(data.lock().unwrap().requests, 0);
    records.insert_one(doc!{
        "_id":receipt,"problemId": NAME,"repositoryId":"42","installationId":"20","targetId":"P",
        "targetDigest":TARGET,"baselineSha":&baseline,"verdict":"proved","proofSha":LATER,
        "runId":"123","runAttempt":1,"pullRequestNumber":"24",
        "author":{"githubId":"456","login":"original"},"receiptEvidence":verified_receipt_fixture()
    }).await.unwrap();
    crate::problems::public_evidence::refresh_one(&app.store, NAME)
        .await
        .unwrap();
    let (list, body) = get("/api/v1/problems".into()).await;
    assert_eq!(list.status, 200, "{body:?}");
    assert!(std::str::from_utf8(&body).unwrap().contains(NAME));
    assert_eq!(data.lock().unwrap().requests, 0);
    data.lock().unwrap().merge["files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"filename":"Lean/Proof.lean","status":"modified"}));
    let (parts, body) = get(url.clone()).await;
    assert_eq!(parts.status, 200, "{body:?}");
    assert_eq!(parts.headers["cache-control"], "no-store");
    let metadata: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(metadata["commit"], MERGE);
    assert_eq!(metadata["repository"], REPO);
    assert_eq!(metadata["targetDigest"], TARGET);
    assert_eq!(metadata["texSha256"], hash(TEX));
    assert_eq!(metadata["tag"], format!("solution-paper-{MERGE}"));
    assert!(metadata.get("doi").is_none());
    for (key, digest, name, content_type) in [
        ("pdfUrl", "pdfSha256", "paper.pdf", "application/pdf"),
        ("sourceUrl", "sourceSha256", "source.zip", "application/zip"),
    ] {
        let route = metadata[key].as_str().unwrap();
        assert_eq!(route, format!("{url}/{MERGE}/{name}"));
        let (parts, bytes) = get(route.to_owned()).await;
        assert_eq!(parts.status, 200);
        assert_eq!(parts.headers["content-type"], content_type);
        assert_eq!(metadata[digest], hash(&bytes));
    }
    assert_eq!(lookups.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert_eq!(get(format!("{url}/{FIRST}/source.zip")).await.0.status, 404);
    let row = problems
        .find_one(doc! {"problemId": NAME})
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.get_document("acceptedSolution").unwrap(), &accepted);
    let mut work = json!({"problem":NAME,"first_github_id":"456","repository_id":"42","target_sha256":TARGET,"first_merge":MERGE,"proof_sha":LATER});
    let owner = crate::auth::account_key("https://issuer.test", "ada");
    let other = crate::auth::account_key("https://issuer.test", "eve");
    db.collection::<Document>("githubIdentities")
        .insert_one(doc! {"githubId":"456","issuer":"https://issuer.test","subject":"ada"})
        .await
        .unwrap();
    assert!(current(&app, &work, &owner).await.is_err());
    problems
        .update_one(
            doc! {"problemId":NAME},
            doc! {"$set":{"tags":[{"category":"form","key":"open-question"}]}},
        )
        .await
        .unwrap();
    current(&app, &work, &owner).await.unwrap();
    assert!(current(&app, &work, &other).await.is_err());
    work["first_github_id"] = json!("457");
    assert!(current(&app, &work, &owner).await.is_err());
    work["first_github_id"] = json!("456");
    for role in ["prior-solution", "written-proof"] {
        problems
            .update_one(
                doc! {"problemId":NAME},
                doc! {"$set":{"references":[{"role":role}]}},
            )
            .await
            .unwrap();
        assert!(current(&app, &work, &owner).await.is_err());
    }
    records
        .update_one(
            doc! {"_id":receipt},
            doc! {"$set":{"targetDigest":"0".repeat(64)}},
        )
        .await
        .unwrap();
    assert_eq!(get(url).await.0.status, 404);
    db.drop().await.unwrap();
}

#[test]
fn source_contains_one_unambiguous_regular_utf8_note() {
    let tex = vec![b'x'; TEX_LIMIT];
    check_source(&zip_source(&[("note.tex", &tex)]), &tex).unwrap();
    for invalid in [
        vec![b'x'; TEX_LIMIT + 1],
        vec![0xff],
        vec![0],
        vec![],
        vec![b' '],
    ] {
        assert!(check_source(&zip_source(&[("note.tex", &invalid)]), &invalid).is_err());
    }
    // Duplicate names may collapse in ZIP readers that index entries by path.
    let mut duplicate = zip_source(&[("more.tex", b"other"), ("note.tex", TEX)]);
    while let Some(i) = duplicate.windows(8).position(|name| name == b"more.tex") {
        duplicate[i..i + 8].copy_from_slice(b"note.tex");
    }
    assert!(check_source(&duplicate, TEX).is_err());
}
