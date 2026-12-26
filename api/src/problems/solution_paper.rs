//! A paper version is the protected main push, not the PR head or the most
//! recent Release. A new, incomplete publication must hide the old downloads.
use super::{
    catalog_collation, problem_identifier_filter, published_evidence, repository_url, MAX_TIME,
};
use crate::{
    proofs,
    provisioning::{
        github::{self, FailureCode, RequestBuilder},
        repository_owner, ProofAccess,
    },
    repository_policy as policy, ApiError, App, Result, MISSING,
};
use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{header, HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use futures_util::TryStreamExt;
use mongodb::bson::doc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{Cursor, Read},
    sync::Mutex,
};
use utoipa::ToSchema;

const NOTE: &str = "paper/note.tex";
pub(crate) const RELEASE_PATH: &str = ".github/workflows/layer-lean4human-solution-paper.yml";
const WORKFLOW: &str = "layer-lean4human-solution-paper.yml";
const TEX_LIMIT: usize = 256 * 1024;
const READ: FailureCode = FailureCode::TargetReadUnavailable;
const UNAVAILABLE: ApiError = ApiError(
    StatusCode::SERVICE_UNAVAILABLE,
    "solution_paper_unavailable",
);

#[derive(Clone, PartialEq, Eq)]
struct Topic {
    problem: String,
    installation: String,
    id: u64,
    repository: String,
    target: String,
    first: String,
    proof: String,
}

impl Topic {
    // verus-boundary c5a97996fef6dbd256359ceb566647f6e1ab1a54c7f6e8b2d452b42a1bdd03cd Join the current accepted receipt via MongoDB with_accepted_solution and map the scoped database IDs through paper_registration.
    async fn read(app: &App, problem: &str) -> Result<Self> {
        let mut filter = published_evidence();
        filter.extend(problem_identifier_filter(problem).ok_or(MISSING)?);
        let collection = app.public_problems.evidence_collection(&app.store).await?;
        let row = collection
            .aggregate([
                doc! {"$match":filter},
                proofs::with_accepted_solution(),
                doc! {"$match":{"acceptedSolutionReceipt.0":{"$exists":true}}},
                doc! {"$project":{"repository":1,"target.digest":1,"acceptedSolution.mergeSha":1,
                "proof":{"$arrayElemAt":["$acceptedSolutionReceipt.proofSha",0]}}},
            ])
            .collation(catalog_collation())
            .max_time(MAX_TIME)
            .await?
            .try_next()
            .await?
            .ok_or(MISSING)?;
        let repo = row.get_document("repository").map_err(|_| MISSING)?;
        let base = repository_url(repo.get_str("url").map_err(|_| MISSING)?).ok_or(MISSING)?;
        let slug = base.path().trim_start_matches('/');
        let id = repo.get_str("id").map_err(|_| MISSING)?;
        let installation = repo.get_str("installationId").map_err(|_| MISSING)?;
        if !policy::paper_registration(
            slug.split_once('/')
                .is_some_and(|(owner, _)| owner.eq_ignore_ascii_case(repository_owner())),
            github::valid_id(id),
            github::valid_id(installation),
        ) {
            return Err(MISSING);
        }
        Ok(Self {
            problem: problem.into(),
            installation: installation.into(),
            id: id.parse().map_err(|_| MISSING)?,
            repository: slug.into(),
            target: row
                .get_document("target")
                .and_then(|d| d.get_str("digest"))
                .map_err(|_| MISSING)?
                .into(),
            first: row
                .get_document("acceptedSolution")
                .and_then(|d| d.get_str("mergeSha"))
                .map_err(|_| MISSING)?
                .into(),
            proof: row.get_str("proof").map_err(|_| MISSING)?.into(),
        })
    }
}

#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct PaperMetadata {
    repository: String,
    commit: String,
    tag: String,
    target_digest: String,
    tex_sha256: String,
    pdf_sha256: String,
    source_sha256: String,
    pdf_url: String,
    source_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    doi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    concept_doi: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    record_origin: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: String,
    repository: String,
    commit: String,
    target_digest: String,
    tex_sha256: String,
    pdf_sha256: String,
    source_sha256: String,
}

#[derive(Clone)]
struct Paper {
    tex: Bytes,
    published: Option<String>,
    run: Option<u64>,
    metadata: PaperMetadata,
    pdf: Bytes,
    source: Bytes,
}

#[derive(PartialEq, Eq)]
struct Asset {
    id: u64,
    size: usize,
    digest: String,
}

// One entry per application. Re-read mutable identities on every request.
// Keep immutable bytes together for the two follow-up downloads.
#[derive(PartialEq, Eq)]
struct Version {
    published: Option<String>,
    run: Option<u64>,
    topic: Topic,
    main: String,
    commit: String,
    assets: [Asset; 3],
}

#[derive(Default)]
pub(super) struct Cache(Mutex<Option<(Version, Paper)>>);

struct Reader<'a> {
    access: &'a ProofAccess<'a>,
    http: &'a reqwest::Client,
    topic: &'a Topic,
}

// verus-boundary ceae4be1a6644fbc2b7b19260f1b928c84704b6f3b99186f84714a4abf52fed7 Encode ring SHA-256 bytes as lowercase hex.
fn hash(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// verus-boundary bb32ebaedfea4fdf8d4cbc44c582f5d22418b9122c38b374e743248b88f595e1 Translate the provider HTTP status or a pinned-file read error to the public API error.
fn provider_error(error: github::Failure) -> ApiError {
    if error.http_status() == Some(StatusCode::NOT_FOUND)
        || error.proof_read_reason() == Some("not_found")
    {
        MISSING
    } else {
        UNAVAILABLE
    }
}

// verus-boundary 60aeef2eb84d0271e077bc0d8ec092d933ae1cd01e292e24c88f7deaf07647e6 Stream the reqwest body through body_fits before appending each chunk.
async fn bounded(response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    let mut response = github::expect_status(response, StatusCode::OK, READ)
        .await
        .map_err(provider_error)?;
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err(MISSING);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        if !policy::body_fits(bytes.len(), chunk.len(), limit) {
            return Err(MISSING);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

// verus-boundary 1ee52f86bb7372af55945bfdc639b4eddeca84eae3db81e87b30a79d8b3cf50b Project the GitHub actor identity into actions_uploader.
fn actions(user: &Value) -> bool {
    policy::actions_uploader(
        user["id"].as_u64().unwrap_or_default(),
        user["login"] == "github-actions[bot]",
        user["type"] == "Bot",
    )
}

// verus-boundary 918454e86c5292c17b1b577e002f99f4a415c892f8c11f42b335077634223c48 Decode a unique uploaded asset using release_asset and the verified digest grammar.
fn asset(rows: &[Value], name: &str, limit: u64) -> Result<Asset> {
    let mut matching = rows.iter().filter(|a| a["name"] == name);
    let row = matching.next().ok_or(MISSING)?;
    let size = row["size"].as_u64().ok_or(MISSING)?;
    let id = row["id"].as_u64().filter(|id| *id > 0).ok_or(MISSING)?;
    if !policy::release_asset(
        matching.next().is_none(),
        actions(&row["uploader"]) && row["state"] == "uploaded",
        size,
        limit,
    ) {
        return Err(MISSING);
    }
    let digest = row["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| proofs::evidence_id(proofs::EvidenceId::Digest, s))
        .ok_or(MISSING)?;
    Ok(Asset {
        id,
        size: size as usize,
        digest: digest.into(),
    })
}

// verus-boundary 099c83796f6d07cc9c75bada262f664be714138bd268d8bedbc1ca03f41eb5f3 Pass the ZIP directory, bounded stored entry and decoded text to paper_source and paper_text.
fn check_source(source: &[u8], tex: &[u8]) -> Result<()> {
    let mut zip = zip::ZipArchive::new(Cursor::new(source)).map_err(|_| MISSING)?;
    // len() counts distinct paths. Also reject duplicate names, inconsistent
    // local headers and entries missing from the central directory.
    zip.validate_header_consistency().map_err(|_| MISSING)?;
    let entries = zip.len();
    let file = zip.by_index(0).map_err(|_| MISSING)?;
    if !policy::paper_source(
        entries,
        file.name_raw() == b"note.tex" && file.name().is_ok_and(|name| name == "note.tex"),
        file.is_file()
            && !file.is_symlink()
            && file
                .unix_mode()
                .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000)),
        file.compression() == zip::CompressionMethod::Stored,
        file.size(),
        tex.len() as u64,
    ) {
        return Err(MISSING);
    }
    let mut note = Vec::new();
    file.take(TEX_LIMIT as u64 + 1)
        .read_to_end(&mut note)
        .map_err(|_| MISSING)?;
    if !policy::paper_text(
        &note,
        tex,
        std::str::from_utf8(tex).is_ok_and(|text| !text.trim().is_empty() && !text.contains('\0')),
    ) {
        return Err(MISSING);
    }
    Ok(())
}

impl Reader<'_> {
    // verus-boundary c4fb7db78d96eaee14e8a47315ba624499e1397459e14b971915281e8f13daaf Build a request for the numeric repository using the scoped installation client.
    fn request(&self, suffix: &str) -> RequestBuilder {
        self.access.request(
            Method::GET,
            &format!("repositories/{}{suffix}", self.topic.id),
        )
    }

    // verus-boundary 42162117aac60f13b93d84ce1cf7392dcc772a280ebe7629fd52ee6e6f281c95 Use the shared GitHub rate-limit and bounded JSON decoder.
    async fn json(&self, suffix: &str) -> Result<Value> {
        let response = github::send_proof_request(self.request(suffix), READ)
            .await
            .map_err(provider_error)?;
        github::decode_for(response, StatusCode::OK, READ, None)
            .await
            .map_err(provider_error)
    }

    // verus-boundary f5ad89fa74c274e63e6ea82fb53946da290362e1902640cad06def5498ef313f Read the raw file by immutable Git revision via the scoped file mailbox.
    async fn note(&self, revision: &str) -> Result<Vec<u8>> {
        self.access
            .pinned_file(self.topic.id, revision, NOTE, async {
                let request = self
                    .access
                    .raw(&format!("repositories/{}/contents/{NOTE}", self.topic.id))
                    .query(&[("ref", revision)]);
                let response = github::send_proof_request(request, READ).await?;
                bounded(response, TEX_LIMIT)
                    .await
                    .map_err(|e| github::Failure::proof_read(e.1))
            })
            .await
            .map_err(provider_error)
    }

    // verus-boundary bcd4a7c6ec662823e81584be4d0a6f45ce2a59b470e0108342bf7ac14c7430ad Follow only asset_redirect with a separate unauthenticated client and verify the bounded bytes with asset_integrity.
    async fn download(&self, asset: &Asset) -> Result<Vec<u8>> {
        let request = self
            .request(&format!("/releases/assets/{}", asset.id))
            .headers(HeaderMap::from_iter([(
                header::ACCEPT,
                header::HeaderValue::from_static("application/octet-stream"),
            )]));
        let mut response = github::send_proof_request(request, READ)
            .await
            .map_err(provider_error)?;
        if response.status() == StatusCode::FOUND {
            let url = response
                .headers()
                .get(header::LOCATION)
                .and_then(|h| url::Url::parse(h.to_str().ok()?).ok())
                .filter(|url| {
                    policy::asset_redirect(
                        url.origin().ascii_serialization()
                            == "https://release-assets.githubusercontent.com",
                        !url.username().is_empty(),
                        url.password().is_some(),
                    )
                })
                .ok_or(MISSING)?;
            // Never forward the installation token to release storage.
            response =
                github::send_proof_request(RequestBuilder::external(self.http.get(url)), READ)
                    .await
                    .map_err(provider_error)?;
        }
        let bytes = bounded(response, asset.size).await?;
        if !policy::asset_integrity(bytes.len(), asset.size, hash(&bytes) == asset.digest) {
            return Err(MISSING);
        }
        Ok(bytes)
    }

    // verus-boundary 6950d0796ca2b31bbf16314f69bc7eab6213aa9f88f03f53ce47dfbf1dc9b7e4 Read GitHub compare and decode its merge base through ancestor_result.
    async fn ancestor(&self, base: &str, head: &str) -> Result<bool> {
        if base == head {
            return Ok(true);
        }
        let compare = self
            .json(&format!("/compare/{base}...{head}?per_page=1"))
            .await?;
        Ok(policy::ancestor_result(
            compare["base_commit"]["sha"] == base,
            compare["merge_base_commit"]["sha"]
                .as_str()
                .is_some_and(proofs::sha),
            compare["merge_base_commit"]["sha"] == base,
        ) == Some(true))
    }

    // verus-boundary 247fbbf6a5b840c4617f5811a7971206171fe9f31da6c57d2d6073484d968b4d Bind GitHub workflow, repository, branch, tag and release responses using paper_run, paper_main and paper_release.
    async fn version(&self, requested: Option<&str>) -> Result<Version> {
        let listing = self
            .json(&format!(
                "/actions/workflows/{WORKFLOW}/runs?branch=main&event=push&per_page=1"
            ))
            .await?;
        let [run] = listing["workflow_runs"]
            .as_array()
            .ok_or(MISSING)?
            .as_slice()
        else {
            return Err(MISSING);
        };
        let commit = run["head_sha"].as_str().ok_or(MISSING)?;
        if !policy::paper_run(
            run["repository"]["id"] == self.topic.id
                && run["head_repository"]["id"] == self.topic.id,
            run["event"] == "push" && run["head_branch"] == "main",
            run["path"] == format!(".github/workflows/{WORKFLOW}"),
            run["status"] == "completed" && run["conclusion"] == "success",
            proofs::sha(commit),
            commit.len(),
            requested.is_none_or(|r| r == commit),
        ) {
            return Err(MISSING);
        }
        let tag = format!("solution-paper-{commit}");
        let tag_path = format!("/git/ref/tags/{tag}");
        let release_path = format!("/releases/tags/{tag}");
        let (repo, branch, reference, release) = tokio::try_join!(
            self.json(""),
            self.json("/branches/main"),
            self.json(&tag_path),
            self.json(&release_path)
        )?;
        let main = branch["commit"]["sha"].as_str().ok_or(MISSING)?;
        if !policy::paper_main(
            repo["id"] == self.topic.id && repo["full_name"] == self.topic.repository,
            repo["private"] == false,
            repo["default_branch"] == "main",
            branch["name"] == "main" && branch["protected"] == true,
            proofs::sha(main),
            main.len(),
        ) {
            return Err(MISSING);
        }
        let rows = release["assets"].as_array().ok_or(MISSING)?;
        if !policy::paper_release(
            reference["ref"] == format!("refs/tags/{tag}")
                && reference["object"]["type"] == "commit"
                && reference["object"]["sha"] == commit,
            release["tag_name"] == tag && release["target_commitish"] == commit,
            release["draft"] == false && release["prerelease"] == false,
            actions(&release["author"]),
            rows.len(),
        ) {
            return Err(MISSING);
        }
        Ok(Version {
            published: release["published_at"].as_str().map(str::to_owned),
            run: run["id"].as_u64(),
            topic: self.topic.clone(),
            main: main.into(),
            commit: commit.into(),
            assets: [
                asset(rows, "manifest.json", 1024)?,
                asset(rows, "paper.pdf", 16 * 1024 * 1024)?,
                asset(rows, "source.zip", TEX_LIMIT as u64 + 1024)?,
            ],
        })
    }

    // verus-boundary 175e54564d41101924564fb72ed114bce59c87f9ca89f52d51de5202678b021f Bind the GitHub merge and first parent via paper_merge and compare immutable file responses across template upgrades.
    async fn merged_note(&self, version: &Version) -> Result<Vec<u8>> {
        let commit = &version.commit;
        let path = format!("/commits/{commit}?per_page=100&page=");
        let first_page = format!("{path}1");
        let (merge, on_main, tex) = tokio::try_join!(
            self.json(&first_page),
            self.ancestor(commit, &version.main),
            self.note(commit)
        )?;
        let [base, head] = merge["parents"].as_array().ok_or(MISSING)?.as_slice() else {
            return Err(MISSING);
        };
        let base = base["sha"]
            .as_str()
            .filter(|sha| proofs::sha(sha))
            .ok_or(MISSING)?;
        let files = merge["files"].as_array().ok_or(MISSING)?;
        let first = *commit == self.topic.first;
        let changed = |file: &Value| {
            file["filename"] == NOTE
                && matches!(file["status"].as_str(), Some("added" | "modified"))
        };
        let mut changed_note = files.iter().any(changed);
        // A first solution can contain 512 helpers, Solution.lean and the note.
        // A supplement must fit on page one with exactly one changed file.
        if first && files.len() == 100 && !changed_note {
            for page in 2..=6 {
                let next = self.json(&format!("{path}{page}")).await?;
                if next["sha"] != *commit || next["parents"] != merge["parents"] {
                    return Err(MISSING);
                }
                let more = next["files"].as_array().ok_or(MISSING)?;
                changed_note = more.iter().any(changed);
                if changed_note || more.len() < 100 {
                    break;
                }
            }
        }
        if !policy::paper_merge(
            merge["sha"] == *commit && head["sha"].as_str().is_some_and(proofs::sha),
            changed_note,
            on_main,
            first,
            head["sha"] == self.topic.proof,
            !first && self.ancestor(&self.topic.first, base).await?,
            files.len(),
        ) {
            return Err(MISSING);
        }
        // A later template upgrade may retain the same TeX. A different or
        // missing main file means the new push has not yet been published.
        if *commit != version.main && self.note(&version.main).await? != tex {
            return Err(MISSING);
        }
        Ok(tex)
    }

    // verus-boundary f9aa7042d1af5aabf384e05efc4f660725bda828b51d98ed7689f7031a158c10 Read cached immutable bytes after version revalidation, or apply paper_manifest and inspect the downloaded ZIP and PDF on the blocking pool.
    async fn load(&self, cache: &Cache, requested: Option<&str>) -> Result<Paper> {
        let version = self.version(requested).await?;
        if let Some((_, paper)) = cache
            .0
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .filter(|(key, _)| key == &version)
        {
            return Ok(paper.clone());
        }
        let [manifest, pdf, source] = &version.assets;
        let (tex, bytes) = tokio::try_join!(self.merged_note(&version), self.download(manifest))?;
        let m: Manifest = serde_json::from_slice(&bytes).map_err(|_| MISSING)?;
        if !policy::paper_manifest(
            // Serde also accepts a positional sequence for a struct. Only a
            // named JSON object identifies the manifest fields on the wire.
            bytes.trim_ascii_start().starts_with(b"{")
                && m.schema == "lean4human.solution-paper.v1",
            m.repository == self.topic.repository,
            m.commit == version.commit,
            m.target_digest == self.topic.target,
            m.tex_sha256 == hash(&tex),
            m.pdf_sha256 == pdf.digest,
            m.source_sha256 == source.digest,
        ) {
            return Err(MISSING);
        }
        let (pdf, source) = tokio::try_join!(self.download(pdf), self.download(source))?;
        let url = format!(
            "/api/v1/problems/{}/solution-paper/{}",
            self.topic.problem, m.commit
        );
        let published = version.published.clone();
        let run = version.run;
        let paper = tokio::task::spawn_blocking(move || {
            check_source(&source, &tex)?;
            crate::papers::files::inspect(&pdf, pdf.len() as i64, &m.pdf_sha256)
                .map_err(|_| MISSING)?;
            Ok::<_, ApiError>(Paper {
                tex: tex.into(),
                published,
                run,
                pdf: pdf.into(),
                source: source.into(),
                metadata: PaperMetadata {
                    tag: format!("solution-paper-{}", m.commit),
                    repository: m.repository,
                    commit: m.commit,
                    target_digest: m.target_digest,
                    tex_sha256: m.tex_sha256,
                    pdf_sha256: m.pdf_sha256,
                    source_sha256: m.source_sha256,
                    pdf_url: format!("{url}/paper.pdf"),
                    source_url: format!("{url}/source.zip"),
                    doi: None,
                    concept_doi: None,
                    record_origin: None,
                },
            })
        })
        .await
        .map_err(|_| UNAVAILABLE)??;
        *cache.0.lock().map_err(|_| UNAVAILABLE)? = Some((version, paper.clone()));
        Ok(paper)
    }
}

// verus-boundary f611d3ef0fa9acddcd079d8501adbed859b596f0c7e2a86dfbdc6f156efcf975 Obtain the scoped read-only proof access and pass the topic to the release reader.
async fn verified(app: &App, problem: &str, requested: Option<&str>) -> Result<(Topic, Paper)> {
    let topic = Topic::read(app, problem).await?;
    let access = app
        .problem_provisioner
        .proof_access(&topic.installation, topic.id)
        .await
        .map_err(provider_error)?;
    let paper = Reader {
        access: &access,
        http: &app.http,
        topic: &topic,
    }
    .load(&app.public_problems.paper_cache, requested)
    .await?;
    Ok((topic, paper))
}

// verus-boundary abf0939b2052e3202d12ffa3c9d4a4f13d55b1927736b5abd003bddc28127505 Bind publication to the accepted proof and its account. Literature roles describe the paper, not access.
pub(crate) async fn current(app: &App, work: &Value, account: &str) -> Result<()> {
    let problem = work["problem"].as_str().ok_or(MISSING)?;
    let mut filter = published_evidence();
    filter.extend(problem_identifier_filter(problem).ok_or(MISSING)?);
    filter.extend(doc! {
        "repository.id":work["repository_id"].as_str().ok_or(MISSING)?,
        "target.digest":work["target_sha256"].as_str().ok_or(MISSING)?,
        "acceptedSolution.mergeSha":work["first_merge"].as_str().ok_or(MISSING)?,
    });
    let row = app.public_problems.evidence_collection(&app.store).await?
        .aggregate([doc! {"$match":filter}, proofs::with_accepted_solution(),
            doc! {"$match":{"acceptedSolutionReceipt.proofSha":work["proof_sha"].as_str().ok_or(MISSING)?}},
            doc! {"$project":{"author":{"$arrayElemAt":["$acceptedSolutionReceipt.author.githubId",0]}}}])
        .collation(catalog_collation()).max_time(MAX_TIME).await?.try_next().await?.ok_or(MISSING)?;
    let author = row.get_str("author").map_err(|_| MISSING)?;
    if !github::valid_id(author) || work["first_github_id"] != author {
        return Err(MISSING);
    }
    {
        if crate::zenodo::release::source_key(work) == account {
            return Ok(());
        }
        let binding = app
            .store
            .durable_collection("githubIdentities")
            .find_one(doc! {"githubId":author})
            .projection(doc! {"issuer":1,"subject":1})
            .await?
            .ok_or(MISSING)?;
        if crate::auth::account_key(
            binding.get_str("issuer").map_err(|_| MISSING)?,
            binding.get_str("subject").map_err(|_| MISSING)?,
        ) != account
        {
            return Err(MISSING);
        }
    }
    Ok(())
}

// verus-boundary dfb0066904c7ded355bc463e7052dfa5ce3084069cd7a3031ca0718f7d894de0 Compare the complete approved provenance and both descriptors to the scoped GitHub Release, then return the verified bytes.
pub(crate) async fn originals(app: &App, work: &Value, account: &str) -> Result<(Bytes, Bytes)> {
    current(app, work, account).await?;
    let problem = work["problem"].as_str().ok_or(MISSING)?;
    let (topic, paper) =
        verified(app, problem, Some(work["commit"].as_str().ok_or(MISSING)?)).await?;
    let m = &paper.metadata;
    let origin = proofs::PaperOrigin {
        problem,
        repository: &m.repository,
        id: topic.id,
        target: &topic.target,
        proof: &topic.proof,
        commit: &m.commit,
        tex: &m.tex_sha256,
    };
    if work["work"] != origin.work().ok_or(MISSING)?
        || work["repository"] != topic.repository
        || !topic.repository.ends_with(&format!("/{problem}"))
        || work["repository_id"].as_str() != Some(topic.id.to_string().as_str())
        || work["target_sha256"] != topic.target
        || work["proof_sha"] != topic.proof
        || work["first_merge"] != topic.first
        || work["tex_sha256"] != m.tex_sha256
        || work["pdf"]["sha256"] != m.pdf_sha256
        || work["pdf"]["bytes"] != paper.pdf.len()
        || work["source"]["sha256"] != m.source_sha256
        || work["source"]["bytes"] != paper.source.len()
    {
        return Err(MISSING);
    }
    Ok((paper.pdf, paper.source))
}

// verus-boundary b1c1820dca552f16736b134a015ba90bc39d0ca08fcfcd84fd855b6a17ac923d Read the same verified release as anonymous downloads and require its unique merged GitHub pull, independent of any website account.
pub(crate) async fn github_paper(
    app: &App,
    problem: &str,
    repo: u64,
    commit: &str,
    run: u64,
) -> Result<(Value, Bytes)> {
    let (topic, paper) = verified(app, problem, Some(commit)).await?;
    if topic.id != repo || paper.run != Some(run) {
        return Err(MISSING);
    }
    let access = app
        .problem_provisioner
        .proof_access(&topic.installation, topic.id)
        .await
        .map_err(provider_error)?;
    let reader = Reader {
        access: &access,
        http: &app.http,
        topic: &topic,
    };
    let associated = reader.json(&format!("/commits/{commit}/pulls")).await?;
    let [pull] = associated.as_array().ok_or(MISSING)?.as_slice() else {
        return Err(MISSING);
    };
    if pull["merge_commit_sha"] != commit
        || !pull["merged_at"].is_string()
        || pull["base"]["repo"]["id"] != repo
        || pull["base"]["ref"] != "main"
        || !pull["head"]["sha"].as_str().is_some_and(proofs::sha)
    {
        return Err(MISSING);
    }
    let author = pull["user"]["id"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or(MISSING)?;
    let number = pull["number"].as_u64().filter(|n| *n > 0).ok_or(MISSING)?;
    let mut filter = published_evidence();
    filter.extend(problem_identifier_filter(problem).ok_or(MISSING)?);
    filter.insert("acceptedSolution.mergeSha", &topic.first);
    let row=app.public_problems.evidence_collection(&app.store).await?.aggregate([
        doc!{"$match":filter},proofs::with_accepted_solution(),
        doc!{"$match":{"acceptedSolutionReceipt.proofSha":&topic.proof}},
        doc!{"$project":{"author":{"$arrayElemAt":["$acceptedSolutionReceipt.author.githubId",0]}}}
    ]).collation(catalog_collation()).max_time(MAX_TIME).await?.try_next().await?.ok_or(MISSING)?;
    let first = row.get_str("author").map_err(|_| MISSING)?;
    if topic.first == commit && (first != author.to_string() || pull["head"]["sha"] != topic.proof)
    {
        return Err(MISSING);
    }
    let m = paper.metadata;
    let origin = proofs::PaperOrigin {
        problem,
        repository: &topic.repository,
        id: repo,
        target: &topic.target,
        proof: &topic.proof,
        commit,
        tex: &m.tex_sha256,
    };
    Ok((
        serde_json::json!({"problem":problem,"repository":topic.repository,"repository_id":repo.to_string(),
      "target_sha256":topic.target,"proof_sha":topic.proof,"first_merge":topic.first,"first_github_id":first,
      "commit":commit,"tex_sha256":m.tex_sha256,"published_on":paper.published.ok_or(MISSING)?,
      "github_pull":number,"github_submitter":author.to_string(),"work":origin.work().ok_or(MISSING)?,
      "pdf":{"sha256":m.pdf_sha256,"bytes":paper.pdf.len()},"source":{"sha256":m.source_sha256,"bytes":paper.source.len()}}),
        paper.tex,
    ))
}

/// Read the currently verified solution paper and its version-bound download URLs.
#[utoipa::path(get,path="/api/v1/problems/{problemId}/solution-paper",operation_id="getSolutionPaper",
    params(("problemId"=String,Path)),responses(
        (status=200,description="Verified paper metadata and download URLs for the latest published merge.",body=PaperMetadata),
        (status=404,description="No verified paper"),(status=503,description="Provider unavailable")))]
// verus-boundary 21114307c09f5473c83977626b3790a1713c7a2ad643de85a92771f5006be966 Serialize verified version metadata with the optional Mathesis DOI looked up by both artifact hashes.
pub(super) async fn metadata(
    State(app): State<App>,
    Path(problem): Path<String>,
) -> Result<Json<PaperMetadata>> {
    let (topic, verified) = verified(&app, &problem, None).await?;
    let mut paper = verified.metadata;
    let origin = proofs::PaperOrigin {
        problem: &topic.problem,
        repository: &paper.repository,
        id: topic.id,
        target: &paper.target_digest,
        proof: &topic.proof,
        commit: &paper.commit,
        tex: &paper.tex_sha256,
    };
    paper.doi = match crate::zenodo::readback(
        &app,
        &origin,
        &topic.first,
        &paper.pdf_sha256,
        &paper.source_sha256,
    )
    .await
    {
        Ok(Some((doi, concept, service))) => {
            paper.concept_doi = concept;
            paper.record_origin = service;
            Some(doi)
        }
        Ok(None)
            if verified
                .tex
                .split(|&b| b == b'\n')
                .any(|line| line.starts_with(crate::zenodo::release::MARKER.as_bytes())) =>
        {
            None
        }
        Ok(None) => {
            proofs::solution_doi(&app.http, origin, &paper.pdf_sha256, &paper.source_sha256).await
        }
        Err(_) => None,
    };
    Ok(Json(paper))
}

/// Download the PDF of the current verified merge.
#[utoipa::path(get,path="/api/v1/problems/{problemId}/solution-paper/{commit}/paper.pdf",operation_id="downloadSolutionPaperPdf",
    params(("problemId"=String,Path),("commit"=String,Path)),responses(
        (status=200,description="The verified paper.pdf from the requested release.",content_type="application/pdf"),
        (status=404,description="No matching paper"),(status=503,description="Provider unavailable")))]
// verus-boundary ed64ca9868dc46b1d78d6f6fc01a14ac382b599cc2af46a71eb0f33e2e99f12e Serve the verified version's original bytes as a PDF attachment.
pub(super) async fn pdf(
    State(app): State<App>,
    Path((problem, commit)): Path<(String, String)>,
) -> Result<Response> {
    let (_, paper) = verified(&app, &problem, Some(&commit)).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"paper.pdf\"",
            ),
        ],
        paper.pdf,
    )
        .into_response())
}

/// Download the original single-file ZIP of the current verified merge.
#[utoipa::path(get,path="/api/v1/problems/{problemId}/solution-paper/{commit}/source.zip",operation_id="downloadSolutionPaperSource",
    params(("problemId"=String,Path),("commit"=String,Path)),responses(
        (status=200,description="The verified source.zip containing one root note.tex.",content_type="application/zip"),
        (status=404,description="No matching paper"),(status=503,description="Provider unavailable")))]
// verus-boundary 350b6970691f36fbb4bcc0ca07f99d7c89796aa641f390c18fc5464365062b38 Serve the verified version's original ZIP attachment.
pub(super) async fn source(
    State(app): State<App>,
    Path((problem, commit)): Path<(String, String)>,
) -> Result<Response> {
    let (_, paper) = verified(&app, &problem, Some(&commit)).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"source.zip\"",
            ),
        ],
        paper.source,
    )
        .into_response())
}

#[cfg(test)]
#[path = "../../tests/solution_paper.rs"]
mod tests;
