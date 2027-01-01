#[test]
fn public_contract_exposes_metadata_but_never_proxies_release_files() {
    use utoipa::OpenApi;
    let spec = serde_json::to_value(crate::problems::ProblemCatalog::openapi()).unwrap();
    let base = "/api/v1/problems/{problemId}/solution-paper";
    let get = &spec["paths"][base]["get"];
    for status in ["200", "404", "503"] {
        assert!(get["responses"][status].is_object(), "{base} {status}");
    }
    assert!(get["responses"]["200"]["content"]["application/json"].is_object());
    assert!(get["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["name"] == "view" && p["in"] == "query"));
    let response = &get["responses"]["200"]["content"]["application/json"]["schema"];
    assert_eq!(
        response["$ref"],
        "#/components/schemas/SolutionPaperMetadata"
    );
    let schemas = &spec["components"]["schemas"];
    assert!(schemas["SolutionPaperMetadata"]["properties"]["bibliography"].is_object());
    for field in ["name", "kind", "affiliation", "orcid"] {
        assert!(schemas["SolutionPaperAuthor"]["properties"][field].is_object());
    }
    for name in ["paper.pdf", "source.zip"] {
        let path = format!("{base}/{{commit}}/{name}");
        assert!(spec["paths"].get(&path).is_none(), "{path}");
    }
    let refresh =
        &spec["paths"]["/api/v1/admin/problems/{problemId}/solution-paper/refresh"]["post"];
    assert_eq!(refresh["operationId"], "refreshSolutionPaper");
    assert!(refresh["security"][0]["NyxIDDelegation"].is_array());
}

use super::*;

pub(super) fn store_mock(
    cache: &Cache,
    item: &Original,
    mut file: std::fs::File,
    checksum: &str,
) -> Result<()> {
    file.rewind().unwrap();
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes.len(), item.size);
    assert_eq!(STANDARD.encode(Md5::digest(&bytes)), checksum);
    assert_eq!(hash(&bytes), item.sha256);
    cache
        .objects
        .lock()
        .unwrap()
        .insert(item.url.clone(), bytes.into());
    if cache
        .lose_receipt
        .swap(false, std::sync::atomic::Ordering::SeqCst)
    {
        return Err(UNAVAILABLE);
    }
    Ok(())
}
use crate::{
    auth::tests::MockServer,
    provisioning::tests::{github_at, NAME},
};
use axum::{
    extract::Request,
    response::{IntoResponse, Response},
    Router,
};
use serde_json::{json, Value};
use std::{
    io::{Cursor, Write},
    sync::{Arc, Mutex},
    time::Instant,
};

const FIRST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[tokio::test]
async fn stages_bounded_inputs_and_rejects_incomplete_transfers() {
    let block = Bytes::from_static(&[0x2a; 8192]);
    for size in [block.len(), PDF_LIMIT] {
        let chunks = size / block.len();
        let mut sha = ring::digest::Context::new(&ring::digest::SHA256);
        let mut md5 = Md5::new();
        for _ in 0..chunks {
            sha.update(&block);
            md5.update(&block);
        }
        let item = Original {
            url: "https://cdn.invalid/file".into(),
            sha256: sha
                .finish()
                .as_ref()
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect(),
            size,
        };
        let chunk = block.clone();
        let stream = futures_util::stream::iter(
            (0..chunks).map(move |_| Ok::<_, std::io::Error>(chunk.clone())),
        );
        let response = axum::http::Response::new(reqwest::Body::wrap_stream(stream));
        let start = Instant::now();
        let staged = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            Staged::receive(item, response.into(), false),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(staged.file.metadata().unwrap().len(), size as u64);
        assert_eq!(staged.md5, STANDARD.encode(md5.finalize()));
        println!(
            "Staged {size} bytes in {chunks} chunks in {:?}",
            start.elapsed()
        );
    }
    let item = Original {
        url: "https://cdn.invalid/file".into(),
        sha256: hash(b"abc"),
        size: 3,
    };
    for (status, range, bytes) in [
        (206, false, "abc"),
        (200, true, "abc"),
        (200, false, "ab"),
        (200, false, "abcd"),
        (200, false, "abd"),
    ] {
        let mut response = axum::http::Response::builder().status(status);
        if range {
            response = response.header(header::CONTENT_RANGE, "bytes 0-2/4");
        }
        let stream = futures_util::stream::iter([Ok::<_, std::io::Error>(bytes)]);
        let response = response.body(reqwest::Body::wrap_stream(stream)).unwrap();
        assert_eq!(
            Staged::receive(item.clone(), response.into(), false)
                .await
                .err()
                .unwrap()
                .0,
            404
        );
    }
    let stream =
        futures_util::stream::iter([Ok("a"), Err(std::io::Error::other("lost connection"))]);
    let response = axum::http::Response::new(reqwest::Body::wrap_stream(stream));
    assert_eq!(
        Staged::receive(item, response.into(), false)
            .await
            .err()
            .unwrap()
            .0,
        503
    );
}

const MERGE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const LATER: &str = "cccccccccccccccccccccccccccccccccccccccc";
const TEX: &[u8] = br#"\documentclass{article}
\begin{document}Proof.\end{document}
% Lean4Human-Zenodo-v1 {"title":"Offline proof","abstract":"Synthetic exercise","authors":[{"given":"Alice","family":"Example","affiliation":"Example University","contribution":"Proof"},{"family":"sam-test","orcid":"0000-0002-1825-0097","contribution":"Writing"}],"project_contribution":"Research","ai_use":"Agent used to draft and test"}
"#;
const REPO: &str = "lean4human/L4H-20261201-235959-CDEF-AddZero";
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
    blocked_reads: Vec<Arc<tokio::sync::Barrier>>,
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
    grant_comment: bool,
    withdrawal_by: Option<u64>,
    requests: usize,
    file_requests: usize,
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
            blocked_reads: Vec::new(),
            merge: json!({"sha":MERGE,"parents":[{"sha":FIRST},{"sha":LATER}],
                "files":[{"filename":"paper/note.tex","status":"added"}]}),
            changed_page: None,
            merge_base: MERGE,
            run: json!({"id":1,"run_number":1,"run_attempt":1,"repository":repo,"head_repository":repo,"head_sha":MERGE,"head_branch":"main",
                "event":"push","path":".github/workflows/layer-lean4human-solution-paper.yml",
                "status":"completed","conclusion":"success"}),
            repo,
            tag: json!({"ref":format!("refs/tags/{tag}"),"object":{"type":"commit","sha":MERGE}}),
            release: json!({"id":12,"tag_name":tag,"target_commitish":MERGE,"author":bot,
                "published_at":"2026-12-25T12:15:00Z","draft":false,"prerelease":false,"assets":[]}),
            manifest: json!({"schema":"lean4human.solution-paper.v1","repository":REPO,"commit":MERGE,
                "target_digest":TARGET,"tex_sha256":hash(TEX),"pdf_sha256":hash(&pdf),"source_sha256":hash(&source)}),
            pdf,
            source,
            main: MERGE,
            outage: false,
            missing_tag: false,
            grant_comment: true,
            withdrawal_by: None,
            requests: 0,
            file_requests: 0,
            bytes: 0,
        };
        fixture.assets();
        fixture
    }

    fn manifest_bytes(&self) -> Vec<u8> {
        // Reproduce the release's ordered v1 JSON plus the trailing newline.
        // Preserve malformed inputs, in particular arrays, without deserializing them.
        let fields = [
            "schema",
            "repository",
            "commit",
            "target_digest",
            "tex_sha256",
            "pdf_sha256",
            "source_sha256",
        ];
        if self.manifest.as_object().is_some_and(|o| {
            o.len() == fields.len() && fields.iter().all(|key| o.contains_key(*key))
        }) {
            let content = fields
                .map(|key| format!(r#""{key}":{}"#, self.manifest[key]))
                .join(",");
            format!("{{{content}}}\n").into_bytes()
        } else {
            serde_json::to_vec(&self.manifest).unwrap()
        }
    }

    fn assets(&mut self) {
        let manifest = self.manifest_bytes();
        self.release["body"] = json!(hash(&manifest));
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
            "/issues/24/comments?per_page=100&page=1" => {
                let mut comments = Vec::new();
                if self.grant_comment {
                    comments.push(json!({"user":{"id":456},"body":format!("/lean4human authorize-doi {LATER} {}","a".repeat(64))}));
                }
                if let Some(author) = self.withdrawal_by {
                    comments.push(json!({"user":{"id":author},"body":"/lean4human withdraw-doi"}));
                }
                serde_json::to_vec(&comments).unwrap()
            }
            "" => self.repo.to_string().into_bytes(),
            p if p==format!("/commits/{MERGE}/pulls") => json!([{"number":24,"user":{"id":456},"head":{"sha":LATER},"base":{"ref":"main","repo":{"id":42}},"merge_commit_sha":MERGE,"merged_at":"2026-12-25T12:00:00Z"}]).to_string().into_bytes(),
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
            p if p==format!("/git/commits/{MERGE}") => json!({"sha":self.merge["sha"],"parents":self.merge["parents"]}).to_string().into_bytes(),
            p if p==format!("/git/trees/{MERGE}?recursive=1") || p==format!("/git/trees/{}?recursive=1",self.main) =>
                json!({"truncated":false,"tree":[{"path":NOTE,"type":"blob","mode":"100644","sha":if p.contains(NEW){NEW}else{LATER}}]}).to_string().into_bytes(),
            p if p==format!("/compare/{MERGE}...{}?per_page=1&page=2",self.main) =>
                json!({"base_commit":{"sha":MERGE},"merge_base_commit":{"sha":self.merge_base}}).to_string().into_bytes(),
            p if p==format!("/git/ref/tags/solution-paper-{MERGE}") => {
                if self.missing_tag { return StatusCode::NOT_FOUND.into_response(); }
                self.tag.to_string().into_bytes()
            }
            p if p==format!("/releases/tags/solution-paper-{MERGE}") => self.release.to_string().into_bytes(),
            p if p==format!("/contents/paper/note.tex?ref={MERGE}") || p==format!("/contents/paper/note.tex?ref={}",self.main) => {
                self.file_requests += 1;
                assert_eq!(accept, "application/vnd.github.raw+json");
                if p.ends_with(NEW) { b"new".to_vec() } else { TEX.to_vec() }
            }
            p if p.starts_with("/releases/assets/") => {
                self.file_requests += 1;
                assert_eq!(accept,"application/octet-stream");
                match p {
                    "/releases/assets/1" => self.manifest_bytes(),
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
                let barrier = data.lock().unwrap().blocked_reads.pop();
                if let Some(barrier) = barrier {
                    barrier.wait().await;
                }
                data.lock().unwrap().respond(path,parts.headers["accept"].to_str().unwrap())
            }
        }
    });
    (MockServer::start(provider).await, data)
}

#[tokio::test]
async fn paper_links_never_read_files_or_fall_back_to_an_old_release() {
    let (server, data) = server().await;
    let github = github_at(server.url.clone());
    let access = github.proof_access("20", 42).await.unwrap();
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
        http: &reqwest::Client::new(),
        topic: &topic,
    };
    let broken: &[fn(&mut Fixture)] = &[
        |f| f.run = Value::Null,
        |f| f.repo["full_name"] = json!("lean4human/Other"),
        |f| f.run["conclusion"] = json!("failure"),
        |f| f.missing_tag = true,
        |f| f.tag["object"]["sha"] = json!(FIRST),
        |f| f.release["body"] = json!("wrong"),
        |f| f.release["assets"][1]["name"] = json!("other.pdf"),
        |f| f.release["assets"][2]["digest"] = json!("missing"),
        |f| f.main = NEW,
        |f| {
            f.main = LATER;
            f.merge_base = FIRST;
        },
    ];
    for (i, change) in broken.iter().enumerate() {
        let mut fixture = Fixture::new();
        change(&mut fixture);
        *data.lock().unwrap() = fixture;
        assert_eq!(
            reader.links(None).await.err().map(|e| e.0),
            Some(StatusCode::NOT_FOUND),
            "case {i}"
        );
        assert_eq!(data.lock().unwrap().file_requests, 0);
    }
    *data.lock().unwrap() = Fixture::new();
    data.lock().unwrap().outage = true;
    assert_eq!(reader.links(None).await.err().unwrap().0, 503);
    data.lock().unwrap().outage = false;
    data.lock().unwrap().main = LATER;
    assert_eq!(reader.links(None).await.unwrap().commit, MERGE);
    assert_eq!(data.lock().unwrap().file_requests, 0);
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
    // Losing the PDF acknowledgement must stop new bucket mutations. On
    // recovery only the missing ZIP should be downloaded and written.
    let partial = Cache::default();
    partial
        .lose_receipt
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(reader.load(&partial, None).await.err().unwrap().0, 503);
    assert!(partial.last.lock().unwrap().is_none());
    assert_eq!(partial.objects.lock().unwrap().len(), 1);
    data.lock().unwrap().requests = 0;
    let restored = reader.load(&partial, None).await.unwrap();
    assert_eq!(data.lock().unwrap().requests, 9);
    assert_eq!(
        partial.objects.lock().unwrap()[&restored.pdf.url].as_ref(),
        data.lock().unwrap().pdf
    );
    assert_eq!(partial.objects.lock().unwrap().len(), 2);
    data.lock().unwrap().requests = 0;
    for requested in [None, Some(MERGE)] {
        let start = Instant::now();
        let result = reader.load(&cache, requested).await.unwrap();
        let mut f = data.lock().unwrap();
        let objects = cache.objects.lock().unwrap();
        assert_eq!(objects[&result.pdf.url].as_ref(), f.pdf.as_slice());
        assert_eq!(objects[&result.source.url].as_ref(), f.source.as_slice());
        assert_eq!(objects.len(), 2);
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
    // Simulate a restart. Only the manifest and identity checks use GitHub.
    *cache.last.lock().unwrap() = None;
    let fresh = reader.load(&cache, None).await.unwrap();
    assert_eq!(data.lock().unwrap().requests, 8);
    *cache.last.lock().unwrap() = None;
    let original = cache
        .objects
        .lock()
        .unwrap()
        .insert(fresh.pdf.url.clone(), Bytes::from(vec![0; fresh.pdf.size]))
        .unwrap();
    assert_eq!(reader.load(&cache, None).await.err().unwrap().0, 404);
    assert!(cache.last.lock().unwrap().is_none());
    assert_eq!(data.lock().unwrap().requests, 16);
    assert_eq!(
        cache
            .objects
            .lock()
            .unwrap()
            .insert(fresh.pdf.url, original)
            .unwrap()[0],
        0
    );
    reader.load(&cache, None).await.unwrap();
    data.lock().unwrap().requests = 0;
    data.lock().unwrap().bytes = 0;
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
                    assert_eq!(paper.pdf.sha256, paper.metadata.pdf_sha256);
                    assert_eq!(paper.source.sha256, paper.metadata.source_sha256);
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
            // A nonzero /Count alone does not establish an actual page.
            let mut doc = lopdf::Document::load_mem(&f.pdf).unwrap();
            let pages = doc
                .catalog()
                .unwrap()
                .get(b"Pages")
                .unwrap()
                .as_reference()
                .unwrap();
            doc.get_object_mut(pages)
                .unwrap()
                .as_dict_mut()
                .unwrap()
                .set("Kids", lopdf::Object::Array(vec![]));
            f.pdf.clear();
            doc.save_to(&mut f.pdf).unwrap();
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
        let cache = Cache::default();
        assert_eq!(
            reader.load(&cache, None).await.err().map(|e| e.0),
            Some(StatusCode::NOT_FOUND),
            "mutation {i}"
        );
        assert!(cache.objects.lock().unwrap().is_empty(), "mutation {i}");
    }
}

const NEW: &str = "dddddddddddddddddddddddddddddddddddddddd";

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn public_links_require_the_original_receipt_without_reading_files() {
    delivery(None, true).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn signed_release_updates_links_without_zenodo_or_file_reads() {
    delivery(Some(false), false).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn github_release_without_registered_account_in_both_orders() {
    delivery(Some(false), true).await;
    delivery(Some(true), true).await;
}

async fn delivery(early: Option<bool>, publish: bool) {
    deliver_fixture(early, publish, Delivery::Standard).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn signed_release_redelivery_recovers_unbound_initial_grant() {
    deliver_fixture(Some(false), true, Delivery::Legacy).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn signed_release_recovers_after_grant_outage_without_redelivery() {
    deliver_fixture(Some(false), true, Delivery::Recovery).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn signed_agent_reviews_release_and_replays_decision_until_revocation() {
    deliver_fixture(Some(true), true, Delivery::AgentReview).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn same_material_has_one_decision_across_account_and_github_in_both_orders() {
    for mode in [Delivery::AccountFirst, Delivery::GithubFirst] {
        deliver_fixture(Some(false), true, mode).await;
    }
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn github_submitter_withdrawal_is_visible_on_first_recheck_and_survives_redelivery() {
    deliver_fixture(Some(false), true, Delivery::Withdraw).await;
}

#[tokio::test]
#[ignore = "requires TEST_MONGODB_URI"]
async fn archive_worker_observes_github_withdrawal_before_writing_and_honors_it_on_restart() {
    deliver_fixture(Some(false), true, Delivery::WorkerWithdrawal).await;
}

// The real worker runs indefinitely. Stop only once its sole batch has finished,
// including the last durable state update. A timeout never counts as completion.
async fn one_worker_batch(app: &App) {
    use summer::tracing::{instrument::WithSubscriber, span::Id};
    use tokio::sync::Notify;
    use tracing_subscriber::{
        layer::{Context, SubscriberExt},
        Layer, Registry,
    };

    struct Complete(Arc<Notify>);
    impl Layer<Registry> for Complete {
        fn on_close(&self, id: Id, context: Context<'_, Registry>) {
            if context
                .span(&id)
                .is_some_and(|span| span.name() == "zenodo_publish")
            {
                self.0.notify_one();
            }
        }
    }
    let completed = Arc::new(Notify::new());
    let subscriber = Registry::default().with(Complete(completed.clone()));
    tokio::select! {
        _ = crate::zenodo::run_pending(app).with_subscriber(subscriber) => panic!("worker exited"),
        result = tokio::time::timeout(std::time::Duration::from_secs(10),completed.notified()) => {
            result.expect("worker must finish the selected submission");
        }
    }
}

#[derive(PartialEq)]
enum Delivery {
    Standard,
    Legacy,
    Recovery,
    AgentReview,
    AccountFirst,
    GithubFirst,
    Withdraw,
    WorkerWithdrawal,
}

const AGENT_ADMIN: &str = "c22978dc-3e07-4261-9f09-37de3752d92a";

async fn deliver_fixture(early: Option<bool>, publish: bool, mode: Delivery) {
    use crate::auth::tests::{defaults, mongo_fixture, verified_receipt_fixture};
    use crate::provisioning::tests::settings;
    use axum::body::{to_bytes, Body};
    use mongodb::bson::{oid::ObjectId, Document};
    use tower::ServiceExt;

    let legacy = mode == Delivery::Legacy;
    let recovery = mode == Delivery::Recovery;
    let (mut env, db) = mongo_fixture().await;
    env.extend(settings());
    use axum::routing::{get, post};
    let auth = MockServer::start(Router::new()
        .route("/keys",get(crate::auth::tests::jwks))
        .route("/oauth/userinfo",get(||async{Json(json!({"sub":"receipt-reviewer"}))}))
        .route("/api/v1/orgs/portal/authorization",get(||async{Json(json!({"id":"portal","your_role":"admin"}))}))
        .route("/api/v1/users/me",get(||async{Json(json!({"id":AGENT_ADMIN,"user_type":"person","is_active":true}))}))
        .route(&format!("/api/v1/orgs/portal/members/{AGENT_ADMIN}/authorization"),get(||async{
            Json(json!({"user_id":AGENT_ADMIN,"role":"admin","revoked_at":null}))
        }))
        .route("/api/v1/users/me/authorization",get(|h: HeaderMap| async move {
            Json(json!({"id":h["authorization"].to_str().unwrap().strip_prefix("Bearer ").unwrap(),"is_active":true}))
        }))
        .route("/oauth/token",post(||async {
            Json(json!({"access_token":"mock-token","user":{"id":77},"token_type":"Bearer",
                "scope":"deposit:write deposit:actions","expires_in":300}))
        }))).await;
    for (key, value) in [
        ("PUBLIC_BASE_URL", "https://lean4human.org"),
        ("NYXID_JWT_ISSUER", "https://issuer.test"),
        ("NYXID_JWKS_URL", "https://issuer.test/keys"),
        ("NYXID_JWT_AUDIENCE", "portal"),
        ("NYXID_SERVICE_ID", "service"),
        ("ZENODO_BASE_URL", "https://zenodo.org"),
        ("ZENODO_CLIENT_ID", "mock-client"),
        ("ZENODO_CLIENT_SECRET", "mock-secret"),
        ("GITHUB_REPOSITORY_WEBHOOK_SECRET", "github-test-secret"),
    ] {
        env.insert(key.into(), value.into());
    }
    let (provider, data) = server().await;
    let mut app = crate::Application::new(defaults(), &env).await.unwrap();
    let mutable = Arc::get_mut(&mut app).unwrap();
    mutable.public_problems.paper_cache.mock.set(()).unwrap();
    mutable
        .identity
        .test_key_url(auth.url.join("keys").unwrap());
    mutable.org_base = auth.url.clone();
    mutable.organization_id = Some("portal".into());
    mutable.zenodo.as_mut().unwrap().mock_endpoint(&auth.url);
    if !publish {
        mutable.zenodo = None;
    }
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
    assert_eq!(get(format!("{url}?linksOnly=true")).await.0.status, 404);
    assert_eq!(data.lock().unwrap().requests, 0);
    data.lock().unwrap().merge["files"]
        .as_array_mut()
        .unwrap()
        .push(json!({"filename":"Lean/Proof.lean","status":"modified"}));
    if early.is_none() {
        let (paper, _) = refresh_links(&app, NAME, None, None).await.unwrap();
        assert_eq!(paper.commit, MERGE);
        // An accepted receipt is sufficient even before a proofDecision is present.
        let (status, listed) = get("/api/v1/problems?solutionPaper=available".into()).await;
        assert_eq!(status.status, 200);
        let listed: Value = serde_json::from_slice(&listed).unwrap();
        assert_eq!(listed["problems"][0]["problemId"], NAME);
        assert_eq!(listed["problems"][0]["solutionPaper"], json!({}));
        assert_eq!(data.lock().unwrap().file_requests, 0);
        assert_eq!(
            db.collection::<Document>("zenodoReleases")
                .count_documents(doc! {})
                .await
                .unwrap(),
            0
        );
        {
            let mut f = data.lock().unwrap();
            f.requests = 0;
            f.bytes = 0;
            f.outage = true;
        }
        let started = Instant::now();
        let (parts, body) = get(format!("{url}?linksOnly=true")).await;
        assert_eq!(parts.status, 200, "{body:?}");
        assert_eq!(parts.headers["cache-control"], "no-store");
        let metadata: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(metadata["commit"], MERGE);
        assert_eq!(metadata["repository"], REPO);
        assert_eq!(metadata["targetDigest"], TARGET);
        {
            let f = data.lock().unwrap();
            println!(
                "public links: {} GitHub GETs, {} file requests, {} bytes, {:?}",
                f.requests,
                f.file_requests,
                f.bytes,
                started.elapsed()
            );
            assert_eq!(f.file_requests, 0);
            assert_eq!(f.requests, 0);
            assert_eq!(metadata["manifestSha256"], f.release["body"]);
            assert_eq!(metadata["pdfSha256"], hash(&f.pdf));
            assert_eq!(metadata["sourceSha256"], hash(&f.source));
        }
        assert_eq!(metadata["tag"], format!("solution-paper-{MERGE}"));
        assert!(metadata.get("doi").is_none());
        for (key, name) in [("pdfUrl", "paper.pdf"), ("sourceUrl", "source.zip")] {
            assert_eq!(
                metadata[key],
                format!(
                    "https://github.com/{REPO}/releases/download/solution-paper-{MERGE}/{name}"
                )
            );
            assert_eq!(get(format!("{url}/{MERGE}/{name}")).await.0.status, 404);
        }
        assert_eq!(data.lock().unwrap().file_requests, 0);
        let (public_status, public_body) = get(format!("{url}?view=public")).await;
        assert_eq!(public_status.status, 200);
        assert_eq!(public_body, body);
        assert_eq!(
            get(format!("{url}?linksOnly=true&view=public")).await.1,
            body
        );
        assert_eq!(get(format!("{url}?view=unknown")).await.0.status, 400);
        assert_eq!(lookups.load(std::sync::atomic::Ordering::Relaxed), 0);
        let (parts, full) = get(url.clone()).await;
        assert_eq!(parts.status, 200);
        assert_eq!(serde_json::from_slice::<Value>(&full).unwrap(), metadata);
        assert_eq!(data.lock().unwrap().file_requests, 0);
        let archive_lookups = lookups.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(archive_lookups, 1);
        assert_eq!(get(format!("{url}/{FIRST}/source.zip")).await.0.status, 404);
        let start = Instant::now();
        let mut samples = futures_util::future::join_all((0..8).map(|_| async {
            let mut samples = vec![];
            for _ in 0..4 {
                let now = Instant::now();
                let (response, bytes) = get(format!("{url}?linksOnly=true")).await;
                assert_eq!(response.status, 200);
                assert_eq!(bytes, body);
                samples.push(now.elapsed());
            }
            samples
        }))
        .await
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        samples.sort_unstable();
        println!(
            "32 stored links, 8 clients, {} GitHub requests, p95 {:?}, total {:?}",
            data.lock().unwrap().requests,
            samples[30],
            start.elapsed()
        );
        assert_eq!(data.lock().unwrap().requests, 0);
        assert_eq!(
            refresh_links(&app, NAME, None, None).await.err().unwrap().0,
            503
        );
        assert_eq!(get(format!("{url}?linksOnly=true")).await.0.status, 200);
        data.lock().unwrap().outage = false;
    }
    let archive_lookups = lookups.load(std::sync::atomic::Ordering::Relaxed);
    let row = problems
        .find_one(doc! {"problemId": NAME})
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.get_document("acceptedSolution").unwrap(), &accepted);
    let mut work = json!({"problem":NAME,"first_github_id":"456","repository_id":"42","target_sha256":TARGET,"first_merge":MERGE,"proof_sha":LATER});
    let owner = crate::auth::account_key("https://issuer.test", "ada");
    let notice = |run: Value| {
        let body = json!({"action":"completed","workflow_run":run,"repository":{"id":42},"installation":{"id":20}}).to_string();
        let signature = ring::hmac::sign(
            app.github_repository_webhook_key.as_ref().unwrap(),
            body.as_bytes(),
        );
        let hex: String = signature
            .as_ref()
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect();
        let request = Request::post("/api/github/webhook")
            .header("x-github-event", "workflow_run")
            .header("x-hub-signature-256", format!("sha256={hex}"))
            .body(Body::from(body))
            .unwrap();
        routes.clone().oneshot(request)
    };
    let mut run = data.lock().unwrap().run.clone();
    run["run_attempt"] = json!(1);
    run["workflow_id"] = json!(82);
    let inbox = db.collection::<Document>("zenodoReleases");
    let mut wrong = run.clone();
    wrong["conclusion"] = json!("failure");
    assert_eq!(notice(wrong).await.unwrap().status(), 204);
    assert_eq!(inbox.count_documents(doc! {}).await.unwrap(), 0);
    let start = Instant::now();
    if mode == Delivery::AccountFirst {
        refresh_links(&app, NAME, None, None).await.unwrap();
        submit_same_material(&app, &data).await;
    } else if mode == Delivery::GithubFirst {
        data.lock().unwrap().grant_comment = false;
    }
    assert_eq!(notice(run.clone()).await.unwrap().status(), 202);
    assert_eq!(notice(run.clone()).await.unwrap().status(), 202);
    assert_eq!(
        inbox.count_documents(doc! {"queued":true}).await.unwrap(),
        1
    );
    println!("two signed delivery receipts {:?}", start.elapsed());
    if let Some(early) = early {
        use crate::zenodo::release;
        if matches!(
            mode,
            Delivery::AccountFirst
                | Delivery::GithubFirst
                | Delivery::Withdraw
                | Delivery::WorkerWithdrawal
        ) {
            release::drain(&app).await.unwrap();
            assert_eq!(
                inbox
                    .count_documents(doc! {"state":"submitted"})
                    .await
                    .unwrap(),
                1
            );
            if mode == Delivery::GithubFirst {
                submit_same_material(&app, &data).await;
            }
            let (admin, url, approved) = approve_single_review(&app, &mode).await;
            let reviews = app.store.durable_collection("publicationReviews");
            let active = reviews.find_one(doc! {}).await.unwrap().unwrap();
            if mode == Delivery::WorkerWithdrawal {
                // The publisher is the first observer after the original
                // submitter adds the withdrawal to the merged PR.
                data.lock().unwrap().withdrawal_by = Some(456);
                let files = data.lock().unwrap().file_requests;
                one_worker_batch(&app).await;
                let stopped = reviews.find_one(doc! {}).await.unwrap().unwrap();
                assert_eq!(stopped.get_str("status").unwrap(), "revoked");
                assert_eq!(stopped.get_i64("revision").unwrap(), 4);
                assert_eq!(
                    stopped.get_array("history").unwrap(),
                    active.get_array("history").unwrap()
                );
                let receipts = app.store.durable_collection("zenodoEditions");
                let edition = doc! {"_id":active.get_str("edition").unwrap()};
                let withdrawn = receipts.find_one(edition.clone()).await.unwrap().unwrap();
                assert!(withdrawn.get_bool("revoked").unwrap());
                assert!(!withdrawn.contains_key("lastReviewAdmission"));
                let jobs = app.store.durable_collection("zenodoDeposits");
                assert_eq!(jobs.count_documents(doc! {}).await.unwrap(), 0);

                // The fresh replica sees only the old authorization comment
                // and a duplicate delivery. The persisted stop must prevail.
                data.lock().unwrap().withdrawal_by = None;
                assert_eq!(notice(run).await.unwrap().status(), 202);
                let mut restart = crate::Application::new(defaults(), &env).await.unwrap();
                let fresh = Arc::get_mut(&mut restart).unwrap();
                fresh.http = app.http.clone();
                fresh.public_problems.paper_cache.mock.set(()).unwrap();
                fresh
                    .problem_provisioner
                    .set_test_origin(provider.url.clone());
                fresh.zenodo.as_mut().unwrap().mock_endpoint(&auth.url);
                one_worker_batch(&restart).await;
                assert_eq!(reviews.find_one(doc! {}).await.unwrap().unwrap(), stopped);
                assert_eq!(
                    receipts.find_one(edition).await.unwrap().unwrap(),
                    withdrawn
                );
                assert_eq!(jobs.count_documents(doc! {}).await.unwrap(), 0);
                assert_eq!(data.lock().unwrap().file_requests, files);
                db.drop().await.unwrap();
                return;
            }
            let previous = if mode == Delivery::Withdraw {
                use crate::test_http::expect;
                data.lock().unwrap().withdrawal_by = Some(999);
                let foreign = expect(&app, Method::GET, &url, &admin, Value::Null, 200).await;
                assert_eq!(foreign["status"], "approved");
                assert_eq!(foreign["rightsReady"], true);
                assert_eq!(reviews.find_one(doc! {}).await.unwrap().unwrap(), active);
                data.lock().unwrap().withdrawal_by = Some(456);
                let stopped = expect(&app, Method::GET, &url, &admin, Value::Null, 200).await;
                assert_eq!(stopped["rightsReady"], false);
                let revoked = reviews.find_one(doc! {}).await.unwrap().unwrap();
                assert_eq!(revoked.get_str("status").unwrap(), "revoked");
                assert_eq!(revoked.get_i64("revision").unwrap(), 4);
                assert_eq!(
                    revoked.get_array("history").unwrap(),
                    active.get_array("history").unwrap()
                );
                assert_eq!(
                    app.store
                        .durable_collection("zenodoEditions")
                        .count_documents(
                            doc! {"_id":active.get_str("edition").unwrap(),"revoked":true}
                        )
                        .await
                        .unwrap(),
                    1
                );
                data.lock().unwrap().withdrawal_by = None;
                Some(stopped)
            } else {
                assert_conflicting_submission_preserves_review(&app, &data, &active).await;
                None
            };
            // A late retry of the original signed delivery and a repeated approve
            // command cannot publish another edition or restore revoked rights.
            assert_eq!(notice(run).await.unwrap().status(), 202);
            release::drain(&app).await.unwrap();
            let replay =
                crate::test_http::expect(&app, Method::POST, &url, &admin, approved, 200).await;
            assert_eq!(reviews.count_documents(doc! {}).await.unwrap(), 1);
            assert_eq!(
                replay["history"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|h| h["action"] == "approve")
                    .count(),
                1
            );
            assert_eq!(
                app.store
                    .durable_collection("zenodoDeposits")
                    .count_documents(doc! {})
                    .await
                    .unwrap(),
                0
            );
            if let Some(stopped) = previous {
                assert_eq!(replay["status"], "revoked");
                assert_eq!(replay["rightsReady"], false);
                assert_eq!(replay["revision"], 4);
                assert_eq!(stopped["status"], replay["status"]);
                assert_eq!(stopped["revision"], replay["revision"]);
            } else {
                assert_eq!(replay["status"], "approved");
                assert_eq!(reviews.find_one(doc! {}).await.unwrap().unwrap(), active);
            }
            db.drop().await.unwrap();
            return;
        }
        if recovery {
            let grants = db.collection::<Document>("zenodoClientGrants");
            let key = crate::auth::sha256("https://zenodo.org/mock-client");
            grants
                .insert_one(doc! {"_id":&key,"generation":crate::auth::secret(),
                "phase":"pending","exchangeStarted":2})
                .await
                .unwrap();
            release::drain(&app).await.unwrap();
            let failed = inbox
                .find_one(doc! {"state":"failed","queued":false,"batch":{"$exists":false}})
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                failed.get_str("failureCode").ok(),
                Some("zenodo_unavailable")
            );
            assert!(failed.get_datetime("retryAt").unwrap() > &mongodb::bson::DateTime::now());
            let before = data.lock().unwrap().requests;
            release::retry_due(&app).await.unwrap();
            assert_eq!(data.lock().unwrap().requests, before);
            let due = mongodb::bson::DateTime::from_millis(1);
            // A queued notice and a due release must each reach GitHub without
            // waiting for the other's HTTP response. Interrupt both at this barrier.
            inbox
                .update_one(doc! {}, doc! {"$set":{"retryAt":due}})
                .await
                .unwrap();
            // A pre-existing index with the same generated name but different
            // options prevents installing the retry optimization. It must not
            // prevent a claim or the later unique, journaled batch acceptance.
            inbox
                .create_index(
                    mongodb::IndexModel::builder()
                        .keys(doc! {"origin":1,"retryService":1,"retryAt":1})
                        .build(),
                )
                .await
                .unwrap();
            release::received(&app, NAME, 42, FIRST, 2, 1)
                .await
                .unwrap();
            let reading = Arc::new(tokio::sync::Barrier::new(3));
            data.lock().unwrap().blocked_reads = vec![reading.clone(); 2];
            let started = Instant::now();
            let (_, startup) = crate::logging::tests::capture(async {
                tokio::select! {
                    _ = crate::zenodo::run_pending(&app) => panic!("worker exited"),
                    result = tokio::time::timeout(std::time::Duration::from_secs(10), reading.wait()) => {
                        result.expect("both the inbox and the retry must reach GitHub");
                    }
                }
            }).await;
            println!("both GitHub reads in flight after {:?}", started.elapsed());
            assert!(startup
                .iter()
                .any(|r| r["fields"]["event"] == "zenodo_retry_ready"));
            assert_eq!(
                inbox
                    .delete_one(doc! {"_id":format!("42:{FIRST}"),"queued":true})
                    .await
                    .unwrap()
                    .deleted_count,
                1
            );
            assert!(startup.iter().any(|r| r["fields"]
                == json!({
                    "event":"zenodo_retry_worker_started", "enabled":true
                })));
            assert!(startup
                .iter()
                .any(|r| r["fields"]["event"] == "zenodo_retry_claimed"
                    && r["fields"]["release"] == failed.get_str("_id").unwrap()));
            assert_eq!(
                inbox
                    .count_documents(doc! {"state":"failed","queued":false,
                    "retryAt":{"$gt":mongodb::bson::DateTime::now()}})
                    .await
                    .unwrap(),
                1
            );
            // The timer cannot turn a pending exchange into another OAuth request.
            inbox
                .update_one(doc! {}, doc! {"$set":{"retryAt":due}})
                .await
                .unwrap();
            release::retry_due(&app).await.unwrap();
            assert_eq!(
                grants
                    .count_documents(doc! {"_id":&key,"phase":"pending"})
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(
                inbox
                    .count_documents(doc! {"retryCount":1i64,"state":"failed"})
                    .await
                    .unwrap(),
                1
            );
            // A mismatched manifest stops before intake or any new grant.
            inbox
                .update_one(
                    doc! {},
                    doc! {"$set":{"retryAt":due,"retryManifest":"0".repeat(64)}},
                )
                .await
                .unwrap();
            release::retry_due(&app).await.unwrap();
            assert_eq!(
                inbox
                    .count_documents(
                        doc! {"failureCode":"solution_paper_changed","retryAt":{"$exists":false}}
                    )
                    .await
                    .unwrap(),
                1
            );
            // Restore the original failure fixture and simulate grant availability.
            inbox.replace_one(doc! {}, failed).await.unwrap();
            grants.delete_one(doc! {"_id":key}).await.unwrap();
            inbox
                .update_one(
                    doc! {},
                    doc! {"$set":{"retryAt":mongodb::bson::DateTime::from_millis(1)}},
                )
                .await
                .unwrap();
            let recovered = Instant::now();
            let (a, b, c) = tokio::join!(
                release::retry_due(&app),
                release::retry_due(&app),
                release::retry_due(&app)
            );
            a.unwrap();
            b.unwrap();
            c.unwrap();
            println!("concurrent timed recovery {:?}", recovered.elapsed());
            assert_eq!(inbox.count_documents(doc! {"state":"submitted","retryAt":{"$exists":false},"failureCode":{"$exists":false},"batch":{"$exists":true}}).await.unwrap(),1);
        }
        if legacy {
            let key = crate::auth::sha256("https://zenodo.org/mock-client");
            let grants = db.collection::<Document>("zenodoClientGrants");
            grants
                .insert_one(doc! {"_id":&key,"generation":crate::auth::secret(),"phase":"pending"})
                .await
                .unwrap();
            release::drain(&app).await.unwrap();
            assert_eq!(
                inbox
                    .count_documents(
                        doc! {"state":"failed","queued":false,"batch":{"$exists":false}}
                    )
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(
                grants
                    .count_documents(doc! {"_id":&key,"phase":"pending"})
                    .await
                    .unwrap(),
                1
            );
            // A second worker or immediate redelivery cannot race a pre-upgrade exchange.
            assert_eq!(notice(run.clone()).await.unwrap().status(), 202);
            release::drain(&app).await.unwrap();
            assert_eq!(
                inbox
                    .count_documents(doc! {"state":"failed","batch":{"$exists":false}})
                    .await
                    .unwrap(),
                1
            );
            let age_observation = || async {
                let updated = inbox
                    .update_one(
                        doc! {"grantSeenAt":{"$type":"date"}},
                        doc! {"$set":{"grantSeenAt":mongodb::bson::DateTime::from_millis(1)}},
                    )
                    .await
                    .unwrap();
                assert_eq!(updated.matched_count, 1);
            };
            // Restart after observation but before acknowledgement, without another webhook.
            age_observation().await;
            inbox.update_one(doc!{},doc!{"$set":{"queued":true,"requeuedAt":mongodb::bson::DateTime::from_millis(0)}}).await.unwrap();
            release::drain(&app).await.unwrap();
            assert_eq!(
                inbox
                    .count_documents(
                        doc! {"state":"failed","queued":false,"batch":{"$exists":false}}
                    )
                    .await
                    .unwrap(),
                1
            );
            // Even a sufficiently old observation does not authorize a different generation.
            grants
                .update_one(
                    doc! {"_id":key},
                    doc! {"$set":{"generation":crate::auth::secret()}},
                )
                .await
                .unwrap();
            assert_eq!(notice(run.clone()).await.unwrap().status(), 202);
            release::drain(&app).await.unwrap();
            assert_eq!(
                inbox
                    .count_documents(doc! {"state":"failed","batch":{"$exists":false}})
                    .await
                    .unwrap(),
                1
            );
            age_observation().await;
            assert_eq!(notice(run.clone()).await.unwrap().status(), 202);
        }
        if early {
            problems
                .update_one(
                    doc! {"problemId":NAME},
                    doc! {"$unset":{"acceptedSolution":""}},
                )
                .await
                .unwrap();
            release::drain(&app).await.unwrap();
            assert_eq!(
                inbox
                    .count_documents(doc! {"state":"waiting","queued":false})
                    .await
                    .unwrap(),
                1
            );
            problems
                .update_one(
                    doc! {"problemId":NAME},
                    doc! {"$set":{"acceptedSolution":&accepted}},
                )
                .await
                .unwrap();
            release::proof_ready(&app, NAME, MERGE).await.unwrap();
        }
        release::drain(&app).await.unwrap();
        assert_eq!(
            inbox
                .count_documents(doc! {"state":if publish {"submitted"} else {"files_only"}})
                .await
                .unwrap(),
            1,
            "{:?}",
            inbox.find_one(doc! {}).await
        );
        let before = data.lock().unwrap().requests;
        data.lock().unwrap().outage = true;
        assert_eq!(notice(run.clone()).await.unwrap().status(), 202);
        release::drain(&app).await.unwrap();
        let (status, bytes) = get(format!("{url}?linksOnly=true")).await;
        assert_eq!(status.status, 200);
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap()["commit"],
            MERGE
        );
        assert_eq!(data.lock().unwrap().requests, before);
        if publish {
            assert_eq!(get(url.clone()).await.0.status, 200);
            assert_eq!(lookups.load(std::sync::atomic::Ordering::Relaxed), 0);
            if !early && !legacy {
                let edition = db
                    .collection::<Document>("zenodoEditions")
                    .find_one(doc! {})
                    .await
                    .unwrap()
                    .unwrap();
                let id = edition.get_str("_id").unwrap();
                let account = edition
                    .get_document("receipt")
                    .unwrap()
                    .get_document("approval")
                    .unwrap()
                    .get_str("account")
                    .unwrap();
                let stored: Value = serde_json::from_slice(&bytes).unwrap();
                let deposits = db.collection::<Document>("zenodoDeposits");
                let doi = "10.5281/zenodo.42";
                let work = format!("lean4human-{}", hash(NAME.as_bytes()));
                deposits.insert_one(doc!{
                    "_id":format!("{work}:{MERGE}"),"origin":"https://lean4human.org",
                    "edition":id,"account":account,"version":1_i64,
                    "service":"https://zenodo.org","problem":NAME,"repoId":"42","repository":REPO,
                    "first":MERGE,"proof":LATER,"commit":MERGE,"target":TARGET,"tex":hash(TEX),
                    "pdf":stored["pdfSha256"].as_str().unwrap(),"source":stored["sourceSha256"].as_str().unwrap(),
                    "verified":doi,"parent":"40","job":json!({"phase":"published","doi":doi,"deposit_id":42}).to_string()
                }).await.unwrap();
                let public = || async {
                    let (status, body) = get(format!("{url}?view=public")).await;
                    assert_eq!(status.status, 200);
                    serde_json::from_slice::<Value>(&body).unwrap()
                };
                let mut want = stored.clone();
                want["doi"] = json!(doi);
                want["conceptDoi"] = json!("10.5281/zenodo.40");
                want["recordOrigin"] = json!("https://zenodo.org");
                let full = get(url.clone()).await;
                assert_eq!(serde_json::from_slice::<Value>(&full.1).unwrap(), want);
                assert_eq!(get(format!("{url}?linksOnly=true")).await.1, bytes);
                let mut cited = want.clone();
                cited["bibliography"] = json!({
                    "title":"Offline proof","version":1,"publishedOn":"2026-12-25T12:15:00Z",
                    "authors":[
                        {"name":"Alice Example","kind":"personal","affiliation":"Example University"},
                        {"name":"sam-test","kind":"personal","orcid":"0000-0002-1825-0097"},
                        {"name":"The Omega Institute","kind":"organization","affiliation":"A project of ChronoAI Pte. Ltd., Singapore"}
                    ]
                });
                assert_eq!(public().await, cited);
                let (status, guarded) = get(format!("{url}?linksOnly=true&view=public")).await;
                assert_eq!(status.status, 200);
                assert_eq!(serde_json::from_slice::<Value>(&guarded).unwrap(), cited);
                deposits
                    .update_one(
                        doc! {},
                        doc! {"$set":{"service":"https://sandbox.zenodo.org"}},
                    )
                    .await
                    .unwrap();
                let mut pending = stored.clone();
                pending["reviewStatus"] = json!("pending");
                assert_eq!(public().await, pending);
                deposits
                    .update_one(
                        doc! {},
                        doc! {"$set":{"service":"https://zenodo.org","version":2_i64}},
                    )
                    .await
                    .unwrap();
                assert_eq!(public().await, want);
                deposits
                    .update_one(doc! {}, doc! {"$set":{"version":1_i64}})
                    .await
                    .unwrap();
                deposits
                    .update_one(doc! {}, doc! {"$set":{"edition":"wrong"}})
                    .await
                    .unwrap();
                assert_eq!(public().await, want);
                deposits
                    .update_one(doc! {}, doc! {"$set":{"edition":id,"proof":FIRST}})
                    .await
                    .unwrap();
                assert_eq!(public().await, pending);
                deposits
                    .update_one(doc! {}, doc! {"$set":{"proof":LATER,"job":"invalid"}})
                    .await
                    .unwrap();
                assert_eq!(public().await, pending);
                assert_eq!(data.lock().unwrap().requests, before);
                assert_eq!(lookups.load(std::sync::atomic::Ordering::Relaxed), 0);
            }
        }
        // A failed rerun hides the link. A later success for the same commit
        // restores it without resubmitting the edition or reading files.
        let files = data.lock().unwrap().file_requests;
        let mut retry = run.clone();
        retry["run_attempt"] = json!(2);
        retry["conclusion"] = json!("failure");
        assert_eq!(notice(retry.clone()).await.unwrap().status(), 204);
        assert_eq!(get(format!("{url}?linksOnly=true")).await.0.status, 404);
        retry["run_attempt"] = json!(3);
        retry["conclusion"] = json!("success");
        {
            let mut f = data.lock().unwrap();
            f.outage = false;
            f.run = retry.clone();
        }
        assert_eq!(notice(retry).await.unwrap().status(), 202);
        release::drain(&app).await.unwrap();
        assert_eq!(get(format!("{url}?linksOnly=true")).await.0.status, 200);
        assert_eq!(data.lock().unwrap().file_requests, files);
        if publish && early && !legacy && !recovery {
            if mode == Delivery::AgentReview {
                crate::auth::tests::mock_admin_provider(&app, "https://issuer.test", &auth);
                exercise_agent_review(&app).await;
            } else {
                exercise_review(&app, Some(&data)).await;
            }
        }
        let mut newer = run.clone();
        newer["run_number"] = json!(2);
        newer["id"] = json!(2);
        newer["head_sha"] = json!(NEW);
        newer["conclusion"] = json!("failure");
        assert_eq!(notice(newer).await.unwrap().status(), 204);
        assert_eq!(notice(run).await.unwrap().status(), 202);
        assert_eq!(get(format!("{url}?linksOnly=true")).await.0.status, 404);
        data.lock().unwrap().outage = false;
        assert_eq!(
            refresh_links(&app, NAME, None, None).await.err().unwrap().0,
            409
        );
        assert_eq!(get(format!("{url}?linksOnly=true")).await.0.status, 404);
        assert_eq!(
            db.collection::<Document>("githubIdentities")
                .count_documents(doc! {})
                .await
                .unwrap(),
            0
        );
        let editions = db.collection::<Document>("zenodoEditions");
        if !publish {
            assert_eq!(files, 0);
            assert_eq!(editions.count_documents(doc! {}).await.unwrap(), 0);
            db.drop().await.unwrap();
            return;
        }
        assert_eq!(editions.count_documents(doc! {}).await.unwrap(), 1);
        assert_eq!(editions.count_documents(doc!{"receipt.approval.work.github_submitter":"456","receipt.approval.work.authors.0.name":"Alice Example","receipt.approval.work.authors.0.orcid":{"$exists":false},"receipt.approval.work.authors.1.orcid":"0000-0002-1825-0097","receipt.approval.work.authors.2.name":"The Omega Institute"}).await.unwrap(),1);
        assert_eq!(
            db.collection::<Document>(crate::zenodo::BATCHES)
                .count_documents(
                    doc! {"queued":early && !legacy && !recovery,"reviewIntake":{"$exists":false}}
                )
                .await
                .unwrap(),
            1
        );
        println!(
            "signed webhook to review, early={early} {:?}",
            start.elapsed()
        );
        db.drop().await.unwrap();
        return;
    }
    let other = crate::auth::account_key("https://issuer.test", "eve");
    db.collection::<Document>("githubIdentities")
        .insert_one(doc! {"githubId":"456","issuer":"https://issuer.test","subject":"ada"})
        .await
        .unwrap();
    current(&app, &work, &owner).await.unwrap();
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
        current(&app, &work, &owner).await.unwrap();
    }
    problems
        .update_one(
            doc! {"problemId":NAME},
            doc! {"$set":{"tags":[{"category":"form","key":"written-result"}]}},
        )
        .await
        .unwrap();
    register_joint(&app, &data, &db).await;
    assert_eq!(
        lookups.load(std::sync::atomic::Ordering::Relaxed),
        archive_lookups
    );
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
    let check_source = |bytes: &[u8], tex: &[u8]| super::check_source(Cursor::new(bytes), tex);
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

fn signed_author(sub: &str) -> HeaderMap {
    use crate::{auth::tests::signed_with_kid, identity::now};
    use mongodb::bson::oid::ObjectId;
    let mut h = HeaderMap::new();
    let claims = json!({"iss":"https://issuer.test","aud":"portal","sub":sub,"sa":false,
        "nyx_service_id":"service","iat":now(),"exp":now()+60,"jti":ObjectId::new().to_hex()});
    h.insert(
        crate::auth::IDENTITY_HEADER,
        signed_with_kid(&claims, "test").parse().unwrap(),
    );
    h.insert(crate::auth::DELEGATION_HEADER, sub.parse().unwrap());
    h
}

fn same_material(data: &Arc<Mutex<Fixture>>) -> Value {
    let f = data.lock().unwrap();
    let affiliation = "A project of ChronoAI Pte. Ltd., Singapore";
    json!({"evidence":"e".repeat(64),"work":{
        "problem":NAME,"repository":REPO,"repository_id":"42","target_sha256":TARGET,"first_merge":MERGE,
        "proof_sha":LATER,"commit":MERGE,"tex_sha256":hash(TEX),"first_github_id":"456",
        "work":format!("lean4human-{}",hash(NAME.as_bytes())),"current_version":1,"doi":null,
        "title":"Offline proof","published_on":"2026-12-25T12:15:00Z","abstract_text":"Synthetic exercise",
        "license":"CC-BY-4.0","authorize_publication":true,"authorize_zenodo":true,
        "pdf":{"sha256":hash(&f.pdf),"bytes":f.pdf.len()},"source":{"sha256":hash(&f.source),"bytes":f.source.len()},
        "authors":[{"name":"Alice Example","affiliation":"Example University"},
            {"name":"sam-test","orcid":"0000-0002-1825-0097"},{"name":"The Omega Institute","affiliation":affiliation}],
        "authorship":{"track":"joint","authors_approved":true,"ai_use":"Agent used to draft and test",
            "corresponding_author":0,"contributions":["Proof","Writing","Research"]},
        "creators":[{"person_or_org":{"type":"personal","family_name":"Example","given_name":"Alice"},
            "affiliations":[{"name":"Example University"}]},
            {"person_or_org":{"type":"personal","family_name":"sam-test",
                "identifiers":[{"scheme":"orcid","identifier":"0000-0002-1825-0097"}]}},
            {"person_or_org":{"type":"organizational","name":"The Omega Institute"},"affiliations":[{"name":affiliation}]}]
    }})
}

async fn submit_same_material(app: &App, data: &Arc<Mutex<Fixture>>) {
    use crate::test_http::expect;
    app.store
        .durable_collection("githubIdentities")
        .insert_one(doc! {"githubId":"456","issuer":"https://issuer.test","subject":"ada"})
        .await
        .unwrap();
    let saved = expect(
        app,
        Method::POST,
        "/api/v1/account/zenodo-editions",
        &signed_author("ada"),
        same_material(data),
        200,
    )
    .await;
    let submission = json!({"editions":[saved["edition"]]});
    let submit = async || {
        expect(
            app,
            Method::POST,
            "/api/v1/account/zenodo-submissions",
            &signed_author("ada"),
            submission.clone(),
            200,
        )
        .await
    };
    let batch = submit().await;
    assert_eq!(batch, submit().await);
    assert_eq!(app.store.durable_collection("publicationReviews")
        .count_documents(doc! {"batch":batch["batch"].as_str().unwrap(),"edition":saved["edition"].as_str().unwrap()}).await.unwrap(),1);
}

async fn assert_conflicting_submission_preserves_review(
    app: &App,
    data: &Arc<Mutex<Fixture>>,
    active: &mongodb::bson::Document,
) {
    use crate::test_http::expect;
    let original = app.store.durable_collection("zenodoEditions");
    let selector = doc! {"_id":active.get_str("edition").unwrap()};
    let before = original.find_one(selector.clone()).await.unwrap().unwrap();
    let mut conflict = same_material(data);
    conflict["work"]["authors"][1]["name"] = json!("changed-name");
    conflict["work"]["creators"][1]["person_or_org"]["family_name"] = json!("changed-name");
    let saved = expect(
        app,
        Method::POST,
        "/api/v1/account/zenodo-editions",
        &signed_author("ada"),
        conflict,
        200,
    )
    .await;
    let problem = expect(
        app,
        Method::POST,
        "/api/v1/account/zenodo-submissions",
        &signed_author("ada"),
        json!({"editions":[saved["edition"]]}),
        409,
    )
    .await;
    assert_eq!(problem["error"], "publication_review_changed");
    assert_eq!(before, original.find_one(selector).await.unwrap().unwrap());
}

async fn approve_single_review(app: &App, mode: &Delivery) -> (HeaderMap, String, Value) {
    use crate::{auth::tests::proof_reviewer, test_http::expect};
    let mut admin = proof_reviewer(app).await;
    admin.insert(
        "x-chrono-expected-subject",
        "receipt-reviewer".parse().unwrap(),
    );
    let inbox = "/api/v1/admin/publication-reviews";
    let list = expect(app, Method::GET, inbox, &admin, Value::Null, 200).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let url = format!("{inbox}/{}", list["items"][0]["id"].as_str().unwrap());
    let detail = expect(app, Method::GET, &url, &admin, Value::Null, 200).await;
    assert_eq!(detail["status"], "pending");
    assert_eq!(detail["work"]["authors"][0]["name"], "Alice Example");
    assert_eq!(detail["work"]["authors"][1]["name"], "sam-test");
    assert_eq!(detail["work"]["authors"][2]["name"], "The Omega Institute");
    assert_eq!(
        detail["work"]["creators"][1]["person_or_org"],
        json!({
            "type":"personal","family_name":"sam-test",
            "identifiers":[{"scheme":"orcid","identifier":"0000-0002-1825-0097"}]
        })
    );
    assert_eq!(
        detail["work"]["authorship"]["contributions"],
        json!(["Proof", "Writing", "Research"])
    );
    let revision = if *mode == Delivery::GithubFirst {
        assert_eq!(detail["history"][0]["action"], "resubmit");
        2
    } else {
        1
    };
    assert_eq!(detail["revision"], revision);
    if matches!(mode, Delivery::Withdraw | Delivery::WorkerWithdrawal) {
        assert_eq!(detail["rightsSource"], "github");
        assert_eq!(detail["evidence"], "a".repeat(64));
    } else {
        assert_eq!(detail["rightsSource"], "edition");
        assert_eq!(detail["evidence"], "e".repeat(64));
        assert_eq!(
            app.store
                .durable_collection("zenodoEditions")
                .count_documents(doc! {})
                .await
                .unwrap(),
            2
        );
    }
    let claim = json!({"action":"claim","revision":revision,"requestId":uuid::Uuid::new_v4()});
    expect(app, Method::POST, &url, &admin, claim, 200).await;
    let command = json!({"action":"approve","revision":revision+1,"requestId":uuid::Uuid::new_v4(),
        "rightsVerified":true,"expectedRightsDigest":detail["evidence"],"evidence":"Synthetic p.1 and CC BY checked."});
    let decided = expect(app, Method::POST, &url, &admin, command.clone(), 200).await;
    assert_eq!(decided["status"], "approved");
    assert_eq!(decided["revision"], revision + 2);
    (admin, url, command)
}

// Exercise the real account API with isolated GitHub, NyxID and OAuth responders.
async fn register_joint(app: &App, data: &Arc<Mutex<Fixture>>, db: &mongodb::Database) {
    use crate::test_http::{expect, raw_call};
    use mongodb::bson::Document;
    let user = signed_author;
    let request = {
        let f = data.lock().unwrap();
        json!({"evidence":"a".repeat(64),"work":{
            "problem":NAME,"repository":REPO,"repository_id":"42","target_sha256":TARGET,"first_merge":MERGE,
            "proof_sha":LATER,"commit":MERGE,"tex_sha256":hash(TEX),"first_github_id":"456",
            "work":format!("lean4human-{}",hash(NAME.as_bytes())),"current_version":1,"doi":null,
            "title":"Synthetic fixture","published_on":"2099-02-03T00:00:00Z","abstract_text":"Test",
            "license":"CC-BY-4.0","authorize_publication":true,"authorize_zenodo":true,
            "pdf":{"sha256":hash(&f.pdf),"bytes":f.pdf.len()},"source":{"sha256":hash(&f.source),"bytes":f.source.len()},
            "authors":[{"name":"Ada Example"},{"name":"The Omega Institute","affiliation":"A project of ChronoAI Pte. Ltd., Singapore"}],
            "authorship":{"track":"joint","authors_approved":true,"ai_use":"Test solver and verification","corresponding_author":0,
                "contributions":["Checked the lemma using agents","Compared the proof and the target"]},
            "creators":[{"person_or_org":{"type":"personal","family_name":"Example","given_name":"Ada"}},
              {"person_or_org":{"type":"organizational","name":"The Omega Institute"},"affiliations":[{"name":"A project of ChronoAI Pte. Ltd., Singapore"}]}]
        }})
    };
    let path = "/api/v1/account/zenodo-editions";
    let mut single = request.clone();
    single["singleEdition"] = json!(true);
    let mut no_credential = user("ada");
    no_credential.remove(crate::auth::DELEGATION_HEADER);
    let start = Instant::now();
    assert_eq!(
        expect(app, Method::POST, path, &no_credential, single.clone(), 403).await,
        json!({"error":"zenodo_participant_required"})
    );
    for (field, value, reason) in [
        (
            "/evidence",
            json!("private text"),
            "zenodo_evidence_required",
        ),
        (
            "/work/authorize_publication",
            json!(false),
            "zenodo_publication_permission_required",
        ),
        (
            "/work/authorize_zenodo",
            json!(false),
            "zenodo_deposit_permission_required",
        ),
        (
            "/work/authorship/contributions",
            json!(["Proof"]),
            "zenodo_byline_required",
        ),
        (
            "/work/authorship/corresponding_author",
            json!(1),
            "zenodo_byline_required",
        ),
        (
            "/work/authors/1/affiliation",
            json!("Other"),
            "zenodo_byline_required",
        ),
    ] {
        let mut denied = single.clone();
        *denied.pointer_mut(field).unwrap() = value;
        let ((status, headers, body), logs) = crate::logging::tests::capture(
            crate::test_http::call(app, Method::POST, path, user("ada"), denied),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{field}");
        assert_eq!(body, json!({"error":reason}), "{field}");
        let id = headers["x-request-id"].to_str().unwrap();
        assert_eq!(headers["x-agent-disclosure-id"], id);
        let events: Vec<_> = logs
            .iter()
            .map(|log| &log["fields"])
            .filter(|fields| fields["event"] == "zenodo_edition_denied")
            .collect();
        assert_eq!(
            json!(events),
            json!([{"event":"zenodo_edition_denied","request_id":id,"reason":reason}])
        );
    }
    let mut stale = request.clone();
    stale["consentRevision"] = json!(42);
    assert_eq!(
        expect(app, Method::POST, path, &user("ada"), stale, 403).await,
        json!({"error":"zenodo_mandate_required"})
    );
    println!("eight denied edition requests {:?}", start.elapsed());
    for collection in [
        "zenodoEditions",
        crate::zenodo::BATCHES,
        "publicationReviews",
    ] {
        assert_eq!(
            db.collection::<Document>(collection)
                .count_documents(doc! {})
                .await
                .unwrap(),
            0,
            "{collection}"
        );
    }
    assert_eq!(
        raw_call(app, Method::POST, path, user("ada"), request.clone())
            .await
            .2["error"],
        "agent_disclosure_required"
    );
    expect(app, Method::POST, path, &user("eve"), request.clone(), 404).await;
    let mut wrong = request.clone();
    wrong["work"]["pdf"]["sha256"] = json!("0".repeat(64));
    expect(app, Method::POST, path, &user("ada"), wrong, 404).await;
    let mut forged = request.clone();
    forged["work"]["authorship"]["company_approval"] = json!("c".repeat(40));
    expect(app, Method::POST, path, &user("ada"), forged, 400).await;
    let editions = db.collection::<Document>("zenodoEditions");
    assert_eq!(editions.count_documents(doc! {}).await.unwrap(), 0);
    assert_eq!(
        db.collection::<Document>("zenodoClientGrants")
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
    let start = Instant::now();
    let first = expect(app, Method::POST, path, &user("ada"), request.clone(), 200).await;
    println!("joint edition from verified files {:?}", start.elapsed());
    assert_eq!(
        first,
        expect(app, Method::POST, path, &user("ada"), single, 200).await
    );
    let id = first["edition"].as_str().unwrap();
    assert_eq!(id.len(), 64);
    assert_eq!(
        first,
        expect(app, Method::POST, path, &user("ada"), request.clone(), 200).await
    );
    assert_eq!(editions.count_documents(doc! {}).await.unwrap(), 1);
    let stored = editions.find_one(doc! {"_id":id}).await.unwrap().unwrap();
    let record = stored.get_document("receipt").unwrap();
    assert!(!record.contains_key("representative"));
    let a = record.get_document("approval").unwrap();
    assert_eq!(
        a.get_str("account").unwrap(),
        crate::auth::account_key("https://issuer.test", "ada")
    );
    assert_eq!(a.get_str("uploader").unwrap(), "77");
    let byline = a
        .get_document("work")
        .unwrap()
        .get_document("authorship")
        .unwrap();
    assert_eq!(
        byline.get_str("joint_policy").unwrap(),
        "chronoai-lean4human-agent-joint-v1"
    );
    assert!(!byline.contains_key("company_approval"));
    // A request is now pending, with no platform write until edition-specific review.
    let publish = "/api/v1/account/zenodo-submissions";
    let batch = json!({"editions":[id]});
    let queued = expect(app, Method::POST, publish, &user("ada"), batch.clone(), 200).await;
    assert!(crate::auth::valid_state(queued["batch"].as_str().unwrap()));
    assert_eq!(
        queued,
        expect(app, Method::POST, publish, &user("ada"), batch.clone(), 200).await
    );
    let queue = db.collection::<Document>(crate::zenodo::BATCHES);
    assert_eq!(queue.count_documents(doc! {}).await.unwrap(), 1);
    assert_eq!(
        queue
            .count_documents(doc! {"queued":false,"editions":[id]})
            .await
            .unwrap(),
        1
    );
    exercise_review(app, None).await;
    let stop = format!("{path}/withdraw");
    expect(app, Method::POST, &stop, &user("eve"), first.clone(), 404).await;
    expect(app, Method::POST, &stop, &user("ada"), first, 200).await;
    expect(app, Method::POST, path, &user("ada"), request, 409).await;
    assert_eq!(
        db.collection::<Document>("zenodoDeposits")
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
}

fn signed_review_request(groups: Option<&[&str]>) -> HeaderMap {
    use crate::{auth::tests::signed_with_kid, identity::now};
    let mut h = HeaderMap::new();
    let issuer = "https://issuer.test";
    let token = |claims| signed_with_kid(&claims, "test").parse().unwrap();
    let mut assertion = json!({
        "iss":issuer,"aud":"portal","sub":AGENT_ADMIN,"exp":now()+60,"iat":now(),
        "jti":uuid::Uuid::new_v4(),"nyx_service_id":"service"
    });
    if let Some(groups) = groups {
        assertion["groups"] = json!(groups);
    }
    h.insert(crate::auth::IDENTITY_HEADER, token(assertion));
    h.insert(crate::auth::DELEGATION_HEADER, token(json!({
        "iss":issuer,"aud":issuer,"sub":AGENT_ADMIN,"exp":now()+60,"iat":now(),
        "token_type":"access","delegated":true,"delegation_origin":"service","scope":"account:read"
    })));
    h
}

async fn exercise_agent_review(app: &App) {
    use crate::{
        auth::tests::proof_reviewer,
        test_http::{expect, raw_call},
    };
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;
    let mut admin = proof_reviewer(app).await;
    admin.insert(
        "x-chrono-expected-subject",
        "receipt-reviewer".parse().unwrap(),
    );
    let queue = "/api/v1/admin/publication-reviews";
    let policy = "/api/v1/admin/permissions";
    let grant = async |roles: Value, condition: Value| {
        let before = expect(app, Method::GET, policy, &admin, Value::Null, 200).await;
        let edit = json!({"organizationId":before["organizationId"],"subject":before["subject"],
            "revision":before["revision"],"action":"paper.publication-review",
            "agentRoles":roles,"proxyCondition":condition});
        expect(app, Method::PUT, policy, &admin, edit, 200).await;
    };
    let agent = || signed_review_request(Some(&["editors", "reviewers"]));
    let unrestricted = signed_review_request(None);
    expect(app, Method::GET, queue, &unrestricted, Value::Null, 200).await;
    let inbox = expect(app, Method::GET, queue, &agent(), Value::Null, 200).await;
    assert_eq!(inbox["subject"], AGENT_ADMIN);
    assert_eq!(inbox["items"].as_array().unwrap().len(), 1);
    let id = inbox["items"][0]["id"].as_str().unwrap();
    let url = format!("{queue}/{id}");
    let mut claim = json!({"action":"claim","revision":1,"requestId":uuid::Uuid::new_v4()});
    let missing = raw_call(app, Method::POST, &url, agent(), claim.clone()).await;
    assert_eq!(missing.0, StatusCode::BAD_REQUEST);
    assert_eq!(missing.2["error"], "agent_disclosure_required");
    let disclosure = json!({"agents":[{"tool":"Codex","model":"gpt-6",
        "role":"Exercise publication review of a synthetic PDF and TeX fixture"}]});
    claim["agentDisclosure"] = disclosure.clone();
    let claimed = expect(app, Method::POST, &url, &agent(), claim, 200).await;
    assert_eq!(claimed["claimedByMe"], true);
    assert_eq!(claimed["revision"], 2);
    let detail = expect(app, Method::GET, &url, &agent(), Value::Null, 200).await;
    assert_eq!(detail["commit"], MERGE);
    assert_eq!(detail["rightsReady"], true);
    let read = async |kind: &str| {
        let mut request = Request::get(format!("{url}/{kind}"))
            .body(Body::empty())
            .unwrap();
        request.headers_mut().extend(agent());
        let (parts, body) = crate::router(app.clone())
            .await
            .unwrap()
            .oneshot(request)
            .await
            .unwrap()
            .into_parts();
        (parts, to_bytes(body, 1024 * 1024).await.unwrap())
    };
    for (kind, mime) in [
        ("pdf", "application/pdf"),
        ("tex", "text/plain; charset=utf-8"),
    ] {
        let (parts, bytes) = read(kind).await;
        assert_eq!(parts.status, 200);
        assert_eq!(parts.headers["content-type"], mime);
        assert_eq!(parts.headers["cache-control"], "no-store");
        assert_eq!(parts.headers["x-content-type-options"], "nosniff");
        if kind == "pdf" {
            assert_eq!(hash(&bytes), detail["work"]["pdf"]["sha256"]);
        } else {
            assert_eq!(bytes.as_ref(), TEX);
            assert_eq!(hash(&bytes), detail["work"]["tex_sha256"]);
        }
    }
    // A disconnected operator may release the task, then return to the same
    // edition. The first lease cannot approve even when the actor is unchanged.
    let handoff = async |action: &str, revision: i64| {
        let request = json!({"action":action,"revision":revision,
            "requestId":uuid::Uuid::new_v4(),"agentDisclosure":disclosure});
        expect(app, Method::POST, &url, &agent(), request, 200).await
    };
    let released = handoff("release", 2).await;
    assert_eq!(released["status"], "pending");
    assert_eq!(released["claimedByMe"], false);
    let pending = expect(app, Method::GET, &url, &admin, Value::Null, 200).await;
    assert_eq!(pending["history"][1], released["receipt"]);
    let renewed = handoff("claim", 3).await;
    assert_eq!(renewed["claimedByMe"], true);
    assert_eq!(renewed["revision"], 4);
    assert_eq!(renewed["evidence"], detail["evidence"]);
    let approve = json!({"action":"approve","revision":4,"requestId":uuid::Uuid::new_v4(),
        "expectedRightsDigest":detail["evidence"],"rightsVerified":true,"agentDisclosure":disclosure,
        "evidence":"Synthetic p.1 and TeX match, creator evidence and CC BY checked."});
    let mut stale = approve.clone();
    stale["revision"] = json!(2);
    stale["requestId"] = json!(uuid::Uuid::new_v4());
    expect(app, Method::POST, &url, &agent(), stale, 409).await;
    // A new restriction takes effect on the existing lease, even on the default role.
    let condition = json!({"groups":["reviewers"]});
    grant(Value::Null, condition.clone()).await;
    for groups in [None, Some(&["editors"][..])] {
        let denied = signed_review_request(groups);
        expect(app, Method::GET, queue, &denied, Value::Null, 403).await;
    }
    let changed_groups = signed_review_request(Some(&["editors"]));
    expect(
        app,
        Method::POST,
        &url,
        &changed_groups,
        approve.clone(),
        403,
    )
    .await;
    let send = async || {
        let (status, headers, result) =
            raw_call(app, Method::POST, &url, agent(), approve.clone()).await;
        assert_eq!(status, StatusCode::OK, "{result}");
        let receipt = headers["x-agent-disclosure-id"].to_str().unwrap();
        let log = expect(
            app,
            Method::GET,
            &format!("/api/v1/account/agent-disclosures/{receipt}"),
            &agent(),
            Value::Null,
            200,
        )
        .await;
        assert_eq!(log["agents"], disclosure["agents"]);
        assert_eq!(log["outcome"], "accepted");
        assert_eq!(log["objectId"], id);
        (result, receipt.to_owned())
    };
    let (approved, first) = send().await;
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["receipt"]["actor"], format!("agent:{AGENT_ADMIN}"));
    assert_eq!(approved["receipt"]["disclosure"], first);
    assert_eq!(approved["receipt"]["requestId"], approve["requestId"]);
    let (replay, second) = send().await;
    assert_ne!(first, second);
    assert_eq!(replay["receipt"], approved["receipt"]);
    let mut changed = approve.clone();
    changed["evidence"] = json!("Changed evidence cannot reuse this request ID.");
    expect(app, Method::POST, &url, &agent(), changed, 409).await;
    grant(json!([]), condition).await;
    for path in [queue, &url] {
        expect(app, Method::GET, path, &agent(), Value::Null, 403).await;
    }
    for kind in ["pdf", "tex"] {
        assert_eq!(read(kind).await.0.status, 403);
    }
    expect(app, Method::POST, &url, &agent(), approve, 403).await;
    let visible = expect(app, Method::GET, &url, &admin, Value::Null, 200).await;
    assert_eq!(visible["status"], "approved");
    assert_eq!(visible["revision"], 5);
    assert_eq!(
        visible["history"],
        json!([
            claimed["receipt"],
            released["receipt"],
            renewed["receipt"],
            approved["receipt"]
        ])
    );
    assert!(visible["doi"].is_null());
    assert_eq!(
        app.store
            .durable_collection("zenodoDeposits")
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
}

async fn exercise_review(app: &App, github: Option<&Arc<Mutex<Fixture>>>) {
    use crate::{auth::tests::proof_reviewer, test_http::expect};
    let mut admin = proof_reviewer(app).await;
    let path = "/api/v1/admin/publication-reviews";
    admin.insert("x-chrono-expected-subject", "different".parse().unwrap());
    expect(app, Method::GET, path, &admin, Value::Null, 409).await;
    admin.insert(
        "x-chrono-expected-subject",
        "receipt-reviewer".parse().unwrap(),
    );
    let list = expect(app, Method::GET, path, &admin, Value::Null, 200).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let id = list["items"][0]["id"].as_str().unwrap();
    let url = format!("{path}/{id}");
    let command = |action: &str, revision: i64| json!({"action":action,"revision":revision,"requestId":uuid::Uuid::new_v4()});
    let mut revision = 1;
    if let Some(data) = github {
        data.lock().unwrap().grant_comment = false;
        let initial = expect(app, Method::GET, &url, &admin, Value::Null, 200).await;
        assert_eq!(initial["status"], "pending");
        assert_eq!(initial["rightsReady"], false);
        assert!(initial["evidence"].is_null());
        expect(app, Method::POST, &url, &admin, command("claim", 1), 200).await;
        let mut premature = command("approve", 2);
        premature["rightsVerified"] = json!(true);
        premature["evidence"] = json!("Synthetic approval without a GitHub grant");
        premature["expectedRightsDigest"] = json!("a".repeat(64));
        expect(app, Method::POST, &url, &admin, premature, 409).await;
        let mut hold = command("hold", 2);
        hold["reason"] = json!("Missing edition-specific GitHub instruction.");
        let held = expect(app, Method::POST, &url, &admin, hold, 200).await;
        assert_eq!(held["status"], "needs_evidence");
        assert_eq!(held["revision"], 3);
        assert_eq!(
            app.store
                .durable_collection(crate::zenodo::BATCHES)
                .count_documents(doc! {"queued":true})
                .await
                .unwrap(),
            0
        );
        data.lock().unwrap().grant_comment = true;
        revision = 3;
    }
    let detail = expect(app, Method::GET, &url, &admin, Value::Null, 200).await;
    assert_eq!(
        detail["status"],
        if github.is_some() {
            "needs_evidence"
        } else {
            "pending"
        }
    );
    assert_eq!(detail["rightsReady"], true);
    assert_eq!(
        detail["rightsSource"],
        if github.is_some() {
            "github"
        } else {
            "edition"
        }
    );
    let claim = command("claim", revision);
    expect(app, Method::POST, &url, &admin, claim.clone(), 200).await;
    let reply = expect(app, Method::POST, &url, &admin, claim, 200).await;
    revision += 1;
    assert_eq!(reply["revision"], revision);
    let mut approve = command("approve", revision);
    expect(app, Method::POST, &url, &admin, approve.clone(), 400).await;
    approve["rightsVerified"] = json!(true);
    approve["evidence"] = json!("Synthetic fixture, p.1. Author evidence and CC BY checked.");
    approve["expectedRightsDigest"] = json!("f".repeat(64));
    expect(app, Method::POST, &url, &admin, approve.clone(), 409).await;
    approve["expectedRightsDigest"] = detail["evidence"].clone();
    let approved = expect(app, Method::POST, &url, &admin, approve, 200).await;
    revision += 1;
    assert_eq!(approved["revision"], revision);
    assert_eq!(
        approved["receipt"]["expectedRightsDigest"],
        detail["evidence"]
    );
    assert_eq!(approved["status"], "approved");
    assert!(approved["doi"].is_null());
    let reviews = app.store.durable_collection("publicationReviews");
    let stored = reviews.find_one(doc! {"_id":id}).await.unwrap().unwrap();
    let run = stored.get_i64("runNumber").unwrap();
    zenodo::review::supersede(
        app,
        stored.get_str("repository").unwrap(),
        &"f".repeat(40),
        run - 1,
    )
    .await
    .unwrap();
    expect(
        app,
        Method::POST,
        &url,
        &admin,
        command("resume", revision),
        409,
    )
    .await;
    reviews
        .update_one(
            doc! {"_id":id,"status":"approved","revision":revision},
            doc! {"$set":{"executionStatus":"blocked"}},
        )
        .await
        .unwrap();
    let retry = command("resume", revision);
    let resumed = expect(app, Method::POST, &url, &admin, retry.clone(), 200).await;
    assert_eq!(resumed["executionStatus"], "reconciling");
    assert_eq!(resumed["status"], "approved");
    assert_eq!(
        expect(app, Method::POST, &url, &admin, retry, 200).await["receipt"],
        resumed["receipt"]
    );
    revision += 1;
    expect(
        app,
        Method::POST,
        &url,
        &admin,
        command("resume", revision),
        409,
    )
    .await;
    let mut cancel = command("cancel", revision);
    cancel["reason"] = json!("Synthetic correction needed");
    assert_eq!(
        expect(app, Method::POST, &url, &admin, cancel, 200).await["status"],
        "revoked"
    );
    assert_eq!(
        app.store
            .durable_collection("zenodoDeposits")
            .count_documents(doc! {})
            .await
            .unwrap(),
        0
    );
}
