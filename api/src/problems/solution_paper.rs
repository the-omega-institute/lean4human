//! Readers get pinned GitHub links. Only the publication workflow needs
//! manuscript bytes. Both use the latest protected main publication.
use super::{
    catalog_collation, problem_identifier_filter, published_evidence, repository_url, MAX_TIME,
};
use crate::{
    proofs,
    provisioning::{
        github::{self, FailureCode, RequestBuilder},
        repository_owner, ProofAccess,
    },
    repository_policy as policy, zenodo, ApiError, App, Result, MISSING,
};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{header, HeaderMap, Method, StatusCode},
    Json,
};
use futures_util::TryStreamExt;
use mongodb::bson::{self, doc, Document};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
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
    // verus-boundary 19caa4fdd29f1a6221b6d42fd6821e2e5ecdf22c2209ccd36da4ffaf26988a20 Join the current accepted receipt via MongoDB with_accepted_solution and pass its scoped fields to Topic::from_row.
    async fn read(app: &App, problem: &str) -> Result<(Self, Option<Document>)> {
        let mut filter = published_evidence();
        filter.extend(problem_identifier_filter(problem).ok_or(MISSING)?);
        let collection = app.public_problems.evidence_collection(&app.store).await?;
        let row = collection
            .aggregate([
                doc! {"$match":filter},
                proofs::with_accepted_solution(),
                doc! {"$match":{"acceptedSolutionReceipt.0":{"$exists":true}}},
                doc! {"$project":{"repository":1,"target.digest":1,"acceptedSolution.mergeSha":1,"solutionPaper":1,
                "proof":{"$arrayElemAt":["$acceptedSolutionReceipt.proofSha",0]}}},
            ])
            .collation(catalog_collation())
            .max_time(MAX_TIME)
            .await?
            .try_next()
            .await?
            .ok_or(MISSING)?;
        Ok((
            Self::from_row(problem, &row)?,
            row.get_document("solutionPaper").ok().cloned(),
        ))
    }

    // verus-boundary 3e73a7d4a64e5bd0137cac7ac86879068b1e3432e3cf8f379a3f9ec81fb8c018 Decode the repository URL and BSON fields and apply paper_registration to the GitHub coordinates.
    fn from_row(problem: &str, row: &Document) -> Result<Self> {
        let repo = row.get_document("repository").map_err(|_| MISSING)?;
        let base = repository_url(repo.get_str("url").map_err(|_| MISSING)?).ok_or(MISSING)?;
        let slug = base.path().trim_start_matches('/');
        let id = repo.get_str("id").map_err(|_| MISSING)?;
        let installation = repo.get_str("installationId").map_err(|_| MISSING)?;
        if !policy::paper_registration(
            slug.split_once('/').is_some_and(|(owner, name)| {
                owner.eq_ignore_ascii_case(repository_owner()) && name == problem
            }),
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

    // verus-boundary 5b93463e8602187253a6d15a2407308a07b6a70f0c29f9e0497de702fd2b4ccd Map the accepted receipt and pinned release fields to the local journal lookup.
    fn lookup<'a>(&'a self, paper: &'a PaperMetadata) -> zenodo::PaperLookup<'a> {
        zenodo::PaperLookup {
            origin: proofs::PaperOrigin {
                problem: &self.problem,
                repository: &paper.repository,
                id: self.id,
                target: &paper.target_digest,
                proof: &self.proof,
                commit: &paper.commit,
                manifest: &paper.manifest_sha256,
            },
            first: &self.first,
            pdf: &paper.pdf_sha256,
            source: &paper.source_sha256,
        }
    }
}

// One publication per registered problem. Never store a caller-supplied URL.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishedPaper {
    repo: String,
    installation: String,
    repository: String,
    target: String,
    first: String,
    proof: String,
    run: String,
    number: i64,
    attempt: i64,
    commit: String,
    manifest: String,
    pdf: String,
    source: String,
}

impl PublishedPaper {
    // verus-boundary 48c20ee3342b983a8fac1c532d73f22220c2a76fd1ae7fb1ba4f7008b66c846e Check the saved receipt coordinates via paper_binding and format URLs from the registered repository and verified SHA.
    fn metadata(self, topic: &Topic) -> Result<PaperMetadata> {
        if !policy::paper_binding(
            self.repo == topic.id.to_string()
                && self.installation == topic.installation
                && self.repository == topic.repository,
            self.target == topic.target,
            self.first == topic.first && self.proof == topic.proof,
            self.commit.len() == 40 && proofs::sha(&self.commit),
            [&self.manifest, &self.pdf, &self.source]
                .iter()
                .all(|s| proofs::evidence_id(proofs::EvidenceId::Digest, s)),
        ) {
            return Err(MISSING);
        }
        let tag = format!("solution-paper-{}", self.commit);
        let url = format!(
            "https://github.com/{}/releases/download/{tag}",
            topic.repository
        );
        Ok(PaperMetadata {
            repository: topic.repository.clone(),
            commit: self.commit,
            tag,
            target_digest: topic.target.clone(),
            manifest_sha256: self.manifest,
            pdf_sha256: self.pdf,
            source_sha256: self.source,
            pdf_url: format!("{url}/paper.pdf"),
            source_url: format!("{url}/source.zip"),
            doi: None,
            concept_doi: None,
            record_origin: None,
            bibliography: None,
            review_status: None,
        })
    }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[schema(as = SolutionPaperMetadata)]
pub(crate) struct PaperMetadata {
    repository: String,
    commit: String,
    tag: String,
    target_digest: String,
    pub(crate) manifest_sha256: String,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    bibliography: Option<Bibliography>,
    #[serde(skip_serializing_if = "Option::is_none")]
    review_status: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bibliography {
    title: String,
    authors: Vec<PaperAuthor>,
    published_on: String,
    version: i64,
}

#[derive(Serialize, ToSchema)]
#[schema(as = SolutionPaperAuthor)]
pub(crate) struct PaperAuthor {
    name: String,
    kind: AuthorKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    affiliation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    orcid: Option<String>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AuthorKind {
    Personal,
    Organization,
}

impl Bibliography {
    // verus-boundary ab59eb2c83baba96a0f852ebe184f84402836ae06ae59cb110f1f4dd0941202c Map the validated public creator JSON in order to typed bylines and canonicalize optional ORCID identifiers.
    pub(crate) fn from_work(work: &Value) -> Option<Self> {
        let authors = work["authors"]
            .as_array()?
            .iter()
            .zip(work["creators"].as_array()?)
            .map(|(author, creator)| {
                let kind = match creator["person_or_org"]["type"].as_str()? {
                    "personal" => AuthorKind::Personal,
                    "organizational" => AuthorKind::Organization,
                    _ => return None,
                };
                Some(PaperAuthor {
                    name: author["name"].as_str()?.into(),
                    kind,
                    affiliation: author["affiliation"].as_str().map(str::to_owned),
                    orcid: author["orcid"].as_str().and_then(crate::papers::orcid),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            title: work["title"].as_str()?.into(),
            authors,
            published_on: work["published_on"].as_str()?.into(),
            version: work["current_version"].as_i64()?,
        })
    }
}

pub(super) struct CurrentPaper {
    topic: Topic,
    metadata: PaperMetadata,
}

// verus-boundary 9f3c77a043ea8561040695b50a864edb770909e797a441aea760ae6d2a382130 Deserialize a catalog BSON row through the same paper_registration and paper_binding checks as the detail page.
pub(super) fn current_paper(problem: &str, row: &Document) -> Option<CurrentPaper> {
    let topic = Topic::from_row(problem, row).ok()?;
    let saved: PublishedPaper =
        bson::deserialize_from_document(row.get_document("solutionPaper").ok()?.clone()).ok()?;
    let metadata = saved.metadata(&topic).ok()?;
    Some(CurrentPaper { topic, metadata })
}

// verus-boundary 89b907ea11430287fb9a9d06c06d608fd46d47f5353901328347daee58edac7c Project only problem identifiers, verified version DOIs and their registry from the batch MongoDB ledger lookup.
pub(super) async fn verified_dois(
    app: &App,
    papers: &[CurrentPaper],
) -> Result<HashMap<String, super::SolutionPaperSummary>> {
    let lookups = papers
        .iter()
        .map(|paper| paper.topic.lookup(&paper.metadata));
    Ok(zenodo::publications(app, lookups)
        .await?
        .into_iter()
        .map(|(problem, publication)| {
            (
                problem,
                super::SolutionPaperSummary {
                    doi: Some(publication.doi),
                    record_origin: Some(publication.service),
                },
            )
        })
        .collect())
}

#[derive(Clone, Deserialize, Serialize)]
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

// verus-boundary c0e044fec4abe89a8e1731ce6091108590ac3e9166c2cb030fac59ce368042d2 Serialize the publisher's ordered v1 fields and trailing LF, then hash the exact wire bytes for DOI readback.
pub(crate) fn manifest_digest(
    origin: &proofs::PaperOrigin<'_>,
    tex: &str,
    pdf: &str,
    source: &str,
) -> Option<String> {
    let mut bytes = serde_json::to_vec(&Manifest {
        schema: "lean4human.solution-paper.v1".into(),
        repository: origin.repository.into(),
        commit: origin.commit.into(),
        target_digest: origin.target.into(),
        tex_sha256: tex.into(),
        pdf_sha256: pdf.into(),
        source_sha256: source.into(),
    })
    .ok()?;
    bytes.push(b'\n');
    Some(hash(&bytes))
}

#[derive(Clone)]
struct Paper {
    tex: Bytes,
    published: Option<String>,
    metadata: Manifest,
    manifest_sha256: String,
    pdf: Bytes,
    source: Bytes,
}

#[derive(PartialEq, Eq)]
struct Asset {
    id: u64,
    size: usize,
    digest: String,
}

// Only publication can reuse verified bytes, after rechecking mutable identities.
#[derive(PartialEq, Eq)]
pub(crate) struct Version {
    published: Option<String>,
    run: u64,
    number: i64,
    attempt: i64,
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

    // verus-boundary f6053a41bbdfc667f84f4c187e851f553bff12c7d04ee82945f5ad570c5fc82c Read GitHub compare and decode its merge base through ancestor_result.
    async fn ancestor(&self, base: &str, head: &str) -> Result<bool> {
        if base == head {
            return Ok(true);
        }
        let compare = self
            // Only page one carries file patches. We just need the merge base.
            .json(&format!("/compare/{base}...{head}?per_page=1&page=2"))
            .await?;
        Ok(policy::ancestor_result(
            compare["base_commit"]["sha"] == base,
            compare["merge_base_commit"]["sha"]
                .as_str()
                .is_some_and(proofs::sha),
            compare["merge_base_commit"]["sha"] == base,
        ) == Some(true))
    }

    // verus-boundary 3fb693e92a41018ec3f60cf3d33327437fd5be3ff360a5dd138c5084a8ec5aa3 Bind GitHub workflow, repository, branch, tag and release responses using paper_run, paper_main and paper_release.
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
        let manifest = asset(rows, "manifest.json", 1024)?;
        if release["body"] != manifest.digest {
            return Err(MISSING);
        }
        Ok(Version {
            published: release["published_at"].as_str().map(str::to_owned),
            run: run["id"].as_u64().filter(|id| *id > 0).ok_or(MISSING)?,
            number: run["run_number"]
                .as_i64()
                .filter(|n| *n > 0)
                .ok_or(MISSING)?,
            attempt: run["run_attempt"]
                .as_i64()
                .filter(|n| *n > 0)
                .ok_or(MISSING)?,
            topic: self.topic.clone(),
            main: main.into(),
            commit: commit.into(),
            assets: [
                manifest,
                asset(rows, "paper.pdf", 16 * 1024 * 1024)?,
                asset(rows, "source.zip", TEX_LIMIT as u64 + 1024)?,
            ],
        })
    }

    // verus-boundary 5a6cfdb05ab60cbbc748ed51e6bcef66d8f1da1195a318ca8066e4a8a1a96a85 Read only Git tree entries, matching the manuscript by its regular blob ID.
    async fn note_id(&self, revision: &str) -> Result<String> {
        let tree = self
            .json(&format!("/git/trees/{revision}?recursive=1"))
            .await?;
        if tree["truncated"] != false {
            return Err(MISSING);
        }
        let mut rows = tree["tree"]
            .as_array()
            .ok_or(MISSING)?
            .iter()
            .filter(|f| f["path"] == NOTE);
        let row = rows.next().ok_or(MISSING)?;
        if !policy::regular_blob(
            rows.next().is_some(),
            row["type"] == "blob",
            row["mode"] == "100644",
        ) {
            return Err(MISSING);
        }
        Ok(row["sha"]
            .as_str()
            .filter(|s| proofs::sha(s))
            .ok_or(MISSING)?
            .to_owned())
    }

    // verus-boundary 34ca25a396e8a02979ec531784a3759cf772e7dd2e9730f95ad78d01596f51f1 Bind the signed delivery to the latest run, checking Git commit parents and tree IDs with paper_link without requesting file contents.
    async fn links(&self, expected: Option<(&str, u64, i64)>) -> Result<Version> {
        let version = self.version(expected.map(|v| v.0)).await?;
        if expected.is_some_and(|(_, id, attempt)| id != version.run || attempt != version.attempt)
        {
            return Err(MISSING);
        }
        let commit = &version.commit;
        // The Git data endpoint omits patches (which could include the entire TeX).
        let merge = self.json(&format!("/git/commits/{commit}")).await?;
        let [base, head] = merge["parents"].as_array().ok_or(MISSING)?.as_slice() else {
            return Err(MISSING);
        };
        let base = base["sha"]
            .as_str()
            .filter(|sha| proofs::sha(sha))
            .ok_or(MISSING)?;
        let first = *commit == self.topic.first;
        let current_note = if *commit == version.main {
            true
        } else {
            let (published, current) =
                tokio::try_join!(self.note_id(commit), self.note_id(&version.main))?;
            published == current
        };
        if !policy::paper_link(
            merge["sha"] == *commit && head["sha"].as_str().is_some_and(proofs::sha),
            self.ancestor(commit, &version.main).await?,
            current_note,
            first,
            head["sha"] == self.topic.proof,
            !first && self.ancestor(&self.topic.first, base).await?,
        ) {
            return Err(MISSING);
        }
        Ok(version)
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

    // verus-boundary df6f1620a28bc53b75f24c8a1d1d3bc0a9e04c5a56e4cc2c7fc0ed14ae5953b1 Revalidate the current GitHub release for a separate publication request.
    async fn load(&self, cache: &Cache, requested: Option<&str>) -> Result<Paper> {
        let version = self.version(requested).await?;
        self.load_version(cache, version).await
    }

    // verus-boundary d440fdc1cfc2b373c934c5698fc80c8e16c2bd15d0cbd9c62710c4623b9f1711 Read cached immutable bytes after version revalidation, or apply paper_manifest and inspect the downloaded ZIP and PDF on the blocking pool.
    async fn load_version(&self, cache: &Cache, version: Version) -> Result<Paper> {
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
        let manifest_sha256 = manifest.digest.clone();
        let published = version.published.clone();
        let paper = tokio::task::spawn_blocking(move || {
            check_source(&source, &tex)?;
            crate::papers::files::inspect(&pdf, pdf.len() as i64, &m.pdf_sha256)
                .map_err(|_| MISSING)?;
            Ok::<_, ApiError>(Paper {
                tex: tex.into(),
                published,
                pdf: pdf.into(),
                source: source.into(),
                metadata: m,
                manifest_sha256,
            })
        })
        .await
        .map_err(|_| UNAVAILABLE)??;
        *cache.0.lock().map_err(|_| UNAVAILABLE)? = Some((version, paper.clone()));
        Ok(paper)
    }
}

// verus-boundary 41f2fff2769cadbce9893b0a3d4d6ccfe41f7fe2846fdeeab409c231b94dec21 Obtain the scoped read-only proof access and pass the topic to the release reader.
async fn verified(app: &App, problem: &str, requested: Option<&str>) -> Result<(Topic, Paper)> {
    let (topic, _) = Topic::read(app, problem).await?;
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

// verus-boundary 7bc518ce971689db5d1b5e73e9a8a22d669e348af6f5e094968c9fa7c6da7e12 Compare the complete approved provenance and both descriptors to the scoped GitHub Release, then return the verified bytes.
pub(crate) async fn originals(app: &App, work: &Value, account: &str) -> Result<(Bytes, Bytes)> {
    let (pdf, source, _) = review_files(app, work, account).await?;
    Ok((pdf, source))
}

// verus-boundary 45c5495a50b7b0e8cbf3862c6db3bf13b8009b47f5549f490597c441af92c087 Read verified GitHub assets via current, compare their coordinates and return the immutable bytes.
pub(crate) async fn review_files(
    app: &App,
    work: &Value,
    account: &str,
) -> Result<(Bytes, Bytes, Bytes)> {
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
        manifest: &paper.manifest_sha256,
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
    Ok((paper.pdf, paper.source, paper.tex))
}

// verus-boundary ef56dd5200427b5c86ad89222affa30c76c05d090b5b1b2a39fd52cf9cccdc98 Verify the publication files and require their unique merged GitHub pull, independent of any website account.
pub(crate) async fn github_paper(app: &App, version: Version) -> Result<(Value, Bytes)> {
    let topic = version.topic.clone();
    let problem = topic.problem.as_str();
    let repo = topic.id;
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
    let paper = reader
        .load_version(&app.public_problems.paper_cache, version)
        .await?;
    let commit = paper.metadata.commit.as_str();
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
    let m = &paper.metadata;
    let origin = proofs::PaperOrigin {
        problem,
        repository: &topic.repository,
        id: repo,
        target: &topic.target,
        proof: &topic.proof,
        commit,
        manifest: &paper.manifest_sha256,
    };
    Ok((
        serde_json::json!({"problem":problem,"repository":topic.repository,"repository_id":repo.to_string(),
      "target_sha256":topic.target,"proof_sha":topic.proof,"first_merge":topic.first,"first_github_id":first,
      "commit":commit,"tex_sha256":m.tex_sha256,"published_on":paper.published.ok_or(MISSING)?,
      "github_head":pull["head"]["sha"],"github_pull":number,"github_submitter":author.to_string(),"work":origin.work().ok_or(MISSING)?,
      "pdf":{"sha256":m.pdf_sha256,"bytes":paper.pdf.len()},"source":{"sha256":m.source_sha256,"bytes":paper.source.len()}}),
        paper.tex,
    ))
}

// verus-boundary e856a323e5b54bd4442f86661b799ddcf274d5d203f60933671ef2af0029fada Apply the GitHub run and attempt ordering atomically to the matching MongoDB topic. A pending or failed run carries no links.
pub(crate) async fn announce(
    app: &App,
    problem: &str,
    repo: u64,
    number: i64,
    attempt: i64,
) -> Result<()> {
    let filter = doc! {
        "problemId": problem, "stage": "ready", "repository.id": repo.to_string(),
        "$or": [
            {"solutionPaper.number": {"$exists": false}},
            {"solutionPaper.number": {"$lt": number}},
            {"solutionPaper.number": number, "solutionPaper.attempt": {"$lt": attempt}}
        ]
    };
    let pending = doc! {"number": number, "attempt": attempt};
    app.store
        .problems()
        .await?
        .update_one(filter, doc! {"$set": {"solutionPaper": pending}})
        .await?;
    Ok(())
}

// verus-boundary 4636daff0ec64239867d3077b36cc211877275e13f9900adec73fbd904d6688e Bind live GitHub metadata to the accepted solution and use a conditional MongoDB update to prevent stale completions from replacing a newer run.
pub(crate) async fn refresh_links(
    app: &App,
    problem: &str,
    event: Option<(u64, &str, u64, i64)>,
    expected_manifest: Option<&str>,
) -> Result<(PaperMetadata, Version)> {
    let (topic, _) = Topic::read(app, problem).await?;
    if event.is_some_and(|(repo, _, _, _)| repo != topic.id) {
        return Err(MISSING);
    }
    let access = app
        .problem_provisioner
        .proof_access(&topic.installation, topic.id)
        .await
        .map_err(provider_error)?;
    let version = Reader {
        access: &access,
        http: &app.http,
        topic: &topic,
    }
    .links(event.map(|(_, commit, run, attempt)| (commit, run, attempt)))
    .await?;
    let [manifest, pdf, source] = &version.assets;
    if expected_manifest.is_some_and(|expected| expected != manifest.digest) {
        return Err(ApiError(StatusCode::CONFLICT, "solution_paper_changed"));
    }
    let paper = PublishedPaper {
        repo: topic.id.to_string(),
        installation: topic.installation.clone(),
        repository: topic.repository.clone(),
        target: topic.target.clone(),
        first: topic.first.clone(),
        proof: topic.proof.clone(),
        run: version.run.to_string(),
        number: version.number,
        attempt: version.attempt,
        commit: version.commit.clone(),
        manifest: manifest.digest.clone(),
        pdf: pdf.digest.clone(),
        source: source.digest.clone(),
    };
    let saved = bson::serialize_to_document(&paper).map_err(|_| UNAVAILABLE)?;
    let filter = doc! {
        "problemId": problem, "stage": "ready",
        "repository.id": &paper.repo, "repository.installationId": &topic.installation,
        "target.digest": &topic.target, "acceptedSolution.mergeSha": &topic.first,
        "$or": [
            {"solutionPaper.number": {"$exists": false}},
            {"solutionPaper.number": {"$lt": paper.number}},
            {"solutionPaper.number": paper.number, "solutionPaper.attempt": {"$lt": paper.attempt}},
            {"solutionPaper.number": paper.number, "solutionPaper.attempt": paper.attempt, "$or": [
                {"solutionPaper.run": {"$exists": false}},
                {"solutionPaper.run": &paper.run, "solutionPaper.commit": &paper.commit}
            ]}
        ]
    };
    let metadata = paper.metadata(&topic)?;
    let updated = app
        .store
        .problems()
        .await?
        .update_one(filter, doc! {"$set":{"solutionPaper":saved}})
        .await?;
    if updated.matched_count == 0 {
        return Err(ApiError(StatusCode::CONFLICT, "solution_paper_changed"));
    }
    zenodo::review::supersede(app, &metadata.repository, &metadata.commit, version.number).await?;
    Ok((metadata, version))
}

/// Refresh one problem's public links. This does not queue or authorize publication.
#[utoipa::path(post,path="/api/v1/admin/problems/{problemId}/solution-paper/refresh",operation_id="refreshSolutionPaper",
    security(("NyxIDProxy"=[],"NyxIDDelegation"=[])),
    params(("problemId"=String,Path)),responses(
        (status=200,description="Stored the current GitHub release metadata.",body=PaperMetadata),
        (status=400,description="Only agentDisclosure is accepted."),(status=401,description="NyxID delegation required."),
        (status=403,description="Current personal organization administrator required."),
        (status=404,description="No matching paper"),(status=409,description="Newer release or topic change"),
        (status=503,description="Provider unavailable")))]
// verus-boundary b13aff43d4499733b3bdd4102c14d34e72eb8bb4a5799fa559a5ae323b808b59 Require the signed administrator and empty business body before refreshing the named topic.
pub(crate) async fn refresh(
    State(app): State<App>,
    headers: HeaderMap,
    Path(problem): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<PaperMetadata>> {
    crate::auth::solution_paper_administrator(&app, &headers).await?;
    if !body.as_object().is_some_and(|map| map.is_empty()) {
        return Err(ApiError(StatusCode::BAD_REQUEST, "unexpected_refresh_body"));
    }
    let (metadata, _) = refresh_links(&app, &problem, None, None).await?;
    Ok(Json(metadata))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PaperQuery {
    #[serde(default)]
    links_only: bool,
    view: Option<PaperView>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum PaperView {
    Public,
}

/// Return GitHub links and publisher-reported digests without fetching any files.
#[utoipa::path(get,path="/api/v1/problems/{problemId}/solution-paper",operation_id="getSolutionPaper",
    params(("problemId"=String,Path),("linksOnly"=Option<bool>,Query,description="Skip publication lookups when no view is selected."),
        ("view"=Option<String>,Query,description="public reads only locally verified Zenodo metadata. It takes priority over linksOnly. Omit both options for the archive lookup.")),responses(
        (status=200,description="Pinned GitHub assets for the latest published paper merge.",body=PaperMetadata),
        (status=400,description="Invalid publication view or linksOnly flag."),
        (status=404,description="No matching publication"),(status=503,description="Provider unavailable")))]
// verus-boundary c2854351383477a7b964d14f111894e5c60a8948a202015100164d0ea5ff5768 Serve the links, public ledger or archive lookup selected by the Axum query and omit unavailable enrichment.
pub(super) async fn metadata(
    State(app): State<App>,
    Path(problem): Path<String>,
    Query(query): Query<PaperQuery>,
) -> Result<Json<PaperMetadata>> {
    let (topic, saved) = Topic::read(&app, &problem).await?;
    let saved: PublishedPaper =
        bson::deserialize_from_document(saved.ok_or(MISSING)?).map_err(|_| MISSING)?;
    let mut paper = saved.metadata(&topic)?;
    if query.links_only && query.view.is_none() {
        return Ok(Json(paper));
    }
    let lookup = topic.lookup(&paper);
    if let Some(PaperView::Public) = query.view {
        if let Ok(mut records) = zenodo::publications(&app, [lookup]).await {
            if let Some(record) = records.remove(&topic.problem) {
                paper.bibliography = record.bibliography(&app).await;
                paper.doi = Some(record.doi);
                paper.concept_doi = record.concept;
                paper.record_origin = Some(record.service);
            }
        }
        if paper.doi.is_none() {
            paper.review_status = zenodo::review::public_status(
                &app,
                &paper.repository,
                &paper.commit,
                &paper.pdf_sha256,
                &paper.source_sha256,
            )
            .await
            .ok()
            .flatten();
        }
        return Ok(Json(paper));
    }
    let origin = lookup.origin;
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
            if matches!(
                crate::zenodo::release::legacy_lookup(&app, topic.id, &paper.commit).await,
                Ok(true)
            ) =>
        {
            proofs::solution_doi(&app.http, origin, &paper.pdf_sha256, &paper.source_sha256).await
        }
        Ok(None) | Err(_) => None,
    };
    Ok(Json(paper))
}

#[cfg(test)]
#[path = "../../tests/solution_paper.rs"]
mod tests;

/// GitHub itself supplies the comment author, pull and merged head. A withdrawal is terminal.
// verus-boundary 0fff8b17dff45fdf7861b744fc8235245b0c9d4431c4a53392fe953bfc97c854 Read bounded GitHub comments through the installation for the verified topic and merged pull.
pub(crate) async fn instructions(app: &App, w: &Value) -> Result<Vec<Value>> {
    let (topic, _) = Topic::read(app, w["problem"].as_str().ok_or(MISSING)?).await?;
    if w["repository_id"].as_str() != Some(topic.id.to_string().as_str())
        || w["repository"] != topic.repository
    {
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
    let pr = w["github_pull"].as_u64().ok_or(MISSING)?;
    let mut result = Vec::new();
    for page in 1..=10 {
        let comments = reader
            .json(&format!("/issues/{pr}/comments?per_page=100&page={page}"))
            .await?;
        let rows = comments.as_array().ok_or(UNAVAILABLE)?;
        result.extend(
            rows.iter()
                .filter(|r| {
                    r["body"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("/lean4human "))
                })
                .cloned(),
        );
        if rows.len() < 100 {
            return Ok(result);
        }
    }
    Err(UNAVAILABLE)
}

// verus-boundary 35f16980dceb1f560166a493dd38342523f8904c2f3a2448c4ff6002a4a67d5b Bind the verified release to the monotone GitHub workflow number from the topic or the current run.
pub(crate) async fn review_run(app: &App, w: &Value) -> Result<i64> {
    let (topic, stored) = Topic::read(app, w["problem"].as_str().ok_or(MISSING)?).await?;
    if let Some(saved) = stored {
        let paper: PublishedPaper = bson::deserialize_from_document(saved).map_err(|_| MISSING)?;
        if w["commit"] != paper.commit
            || w["repository"] != topic.repository
            || w["pdf"]["sha256"] != paper.pdf
            || w["source"]["sha256"] != paper.source
        {
            return Err(MISSING);
        }
        return Ok(paper.number);
    }
    // The signed release inbox may be behind an account's already verified, current release.
    let access = app
        .problem_provisioner
        .proof_access(&topic.installation, topic.id)
        .await
        .map_err(provider_error)?;
    Ok(Reader {
        access: &access,
        http: &app.http,
        topic: &topic,
    }
    .version(Some(w["commit"].as_str().ok_or(MISSING)?))
    .await?
    .number)
}
