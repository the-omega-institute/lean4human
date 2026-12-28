//! chrono-cd's public object storage. Signed URLs and the proxy key never
//! leave this transport or appear in a database record.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use md5::{Digest, Md5};
use std::future::Future;
use tokio_util::io::ReaderStream;

pub(in crate::papers) struct Storage {
    key: reqwest::header::HeaderValue,
    pub(in crate::papers) base_url: String,
    org: String,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Binding {
    site_org_id: String,
    org_id: String,
    label: String,
    key: String,
}

const ENDPOINT: &str = "https://api.nyxid.ai/api/v1/proxy/s/chrono-cd/api/v1/projects/apps/apps/lean4human/addons/object_storage";
const INVALID_BINDING: &str = "paper_pdf_cdn_config";

struct Object<'a> {
    path: &'a str,
    size: usize,
    checksum: &'a str,
    sha: &'a str,
}

// verus-boundary 6cc90e47d302abf0cad7234badeca21457459b845511d2e6e881a1afe1c1e61e Encode the two fixed Release extensions under the solution namespace after workflow::sha256 validation.
fn solution_path(sha: &str, pdf: bool) -> Result<String> {
    if !sha256(sha) {
        return Err(INVALID);
    }
    let extension = if pdf { "pdf" } else { "zip" };
    Ok(format!("solution-papers/{sha}.{extension}"))
}

// verus-boundary 6019f1f0865f92965d041a9d7389138bd8a00a9b1b59685607a12bce2a88aa97 Map the locally constructed suffix to the exact chrono-cd media type.
fn media_type(path: &str) -> Result<&'static str> {
    match path.rsplit_once('.') {
        Some((_, "pdf")) => Ok("application/pdf"),
        Some((_, "zip")) => Ok("application/zip"),
        _ => Err(INVALID),
    }
}

// verus-boundary 623c44be0844bcdaf4e5333a70aa9193f82799696783489830ee4ccf22c50fc5 Rewind the verified anonymous file, compare its descriptor and stream its bytes with bounded Tokio reads.
async fn solution_body(file: std::fs::File, size: usize) -> Result<reqwest::Body> {
    use tokio::io::AsyncSeekExt;
    const CHUNK: usize = 64 * 1024;
    let mut file = tokio::fs::File::from_std(file);
    if file.metadata().await.map_err(|_| UNAVAILABLE)?.len() != size as u64 {
        return Err(CONFLICT);
    }
    file.rewind().await.map_err(|_| UNAVAILABLE)?;
    file.set_max_buf_size(CHUNK);
    Ok(reqwest::Body::wrap_stream(ReaderStream::with_capacity(
        file, CHUNK,
    )))
}

impl super::Storage {
    // verus-boundary 5adbed9b1b93be5531ece7db84b5c785cd8f4c7152fd84c7d550110520f55059 Join the checked solution key to the configured site-specific public base only.
    pub(crate) fn solution_url(&self, sha: &str, pdf: bool) -> Result<String> {
        let storage = self.cdn.as_ref().ok_or(UNAVAILABLE)?;
        Ok(format!("{}{}", storage.base_url, solution_path(sha, pdf)?))
    }

    // This confirms metadata only. The callback still checks SHA-256 and the PDF or ZIP structure.
    // verus-boundary e000ae79ab5e4ddfa40a2778b447d95ce5878a31ae9041b4424e42cd4279236e Look up this site's exact immutable object and reconcile usage after a lost completion receipt.
    pub(crate) async fn solution_exists(
        &self,
        http: &reqwest::Client,
        sha: &str,
        pdf: bool,
        size: usize,
    ) -> Result<bool> {
        let storage = self.cdn.as_ref().ok_or(UNAVAILABLE)?;
        let path = solution_path(sha, pdf)?;
        storage
            .reconcile(http, &path, size, reqwest::RequestBuilder::send)
            .await
    }

    // verus-boundary 8cdec278ca3313975088b64975936cd610b757ae732bc284ab173c1adec48e32 Forward the prevalidated file and descriptors through the site's create-only signed upload protocol.
    pub(crate) async fn store_solution(
        &self,
        http: &reqwest::Client,
        sha: &str,
        pdf: bool,
        size: usize,
        checksum: &str,
        file: std::fs::File,
    ) -> Result<()> {
        let storage = self.cdn.as_ref().ok_or(UNAVAILABLE)?;
        let path = solution_path(sha, pdf)?;
        let body = solution_body(file, size).await?;
        storage
            .transfer(
                http,
                Object {
                    path: &path,
                    size,
                    checksum,
                    sha,
                },
                Some(body),
                None,
                reqwest::RequestBuilder::send,
            )
            .await
    }
}

impl Storage {
    // verus-boundary 9a5b1d08facd6d65ada5e0249a5e4920d31fb0dc8cade0e38e4db806b2a52691 Check the current listing before deciding whether the lost receipt requires a usage recount or a fresh create.
    async fn reconcile<F: Future<Output = reqwest::Result<reqwest::Response>>>(
        &self,
        http: &reqwest::Client,
        path: &str,
        size: usize,
        send: impl Fn(reqwest::RequestBuilder) -> F,
    ) -> Result<bool> {
        let data = self.objects(http, path, &send).await?;
        let Some(item) = listed(&data, path)? else {
            return Ok(false);
        };
        let md5 = item["md5"].as_str().ok_or(CONFLICT)?;
        if STANDARD.decode(md5).map_err(|_| CONFLICT)?.len() != 16 {
            return Err(CONFLICT);
        }
        confirmed_url(&data, &self.base_url, path, size, md5)?;
        self.complete(http, &send).await?;
        Ok(true)
    }

    // verus-boundary dc0af7a489f7d95fa3bab7033fc885da24e42723abb8a106f2c40e48bbf0db43 Parses the secret, checks the site binding via pdf_organization and builds a sensitive header.
    pub(super) fn new(env: &Settings) -> std::result::Result<Self, &'static str> {
        let binding: Binding =
            serde_json::from_str(env.get("PAPER_PDF_CDN_BINDING").ok_or(INVALID_BINDING)?)
                .map_err(|_| INVALID_BINDING)?;
        let site = env
            .get("NYXID_ORG_ID")
            .or_else(|| env.get("L4H_PUBLISHER_ORG_ID"))
            .ok_or(INVALID_BINDING)?;
        let parse = |id: &str| uuid::Uuid::parse_str(id).map_err(|_| INVALID_BINDING);
        let org = parse(&binding.org_id)?;
        if !policy::pdf_organization(
            parse(site)?.as_u128(),
            parse(&binding.site_org_id)?.as_u128(),
            org.as_u128(),
        ) || binding.label.is_empty()
            || !binding
                .label
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || binding.key.trim().is_empty()
        {
            return Err(INVALID_BINDING);
        }
        let mut key =
            reqwest::header::HeaderValue::from_str(&binding.key).map_err(|_| INVALID_BINDING)?;
        key.set_sensitive(true);
        Ok(Self {
            key,
            org: org.to_string(),
            base_url: format!("https://cdn.unidrop.io/{}/lean4human/", binding.label),
        })
    }

    // verus-boundary 49378dfb4532031a1344a01102cfff7f6114389e26d36f77c08c8e7a9b1de7de Builds a scoped request for the fixed chrono-cd storage application.
    fn call(&self, http: &reqwest::Client, method: Method, path: &str) -> reqwest::RequestBuilder {
        http.request(method, format!("{ENDPOINT}/{path}"))
            .query(&[("org_id", &self.org)])
            .header("X-API-Key", self.key.clone())
    }

    // verus-boundary 6a248c32f6293f2642f8200641cf2a75f2e01176c1221536e4073673f2fc7642 Bind the author preview's content and ownership collection to the ordinary CDN protocol.
    pub(super) async fn write(
        &self,
        http: &reqwest::Client,
        sha: &str,
        bytes: Bytes,
        first: bool,
        ownership: &Collection<Document>,
    ) -> Result<()> {
        let path = format!("papers/{sha}.pdf");
        let size = bytes.len();
        let checksum = STANDARD.encode(Md5::digest(&bytes));
        self.transfer(
            http,
            Object {
                path: &path,
                size,
                checksum: &checksum,
                sha,
            },
            first.then(|| bytes.clone().into()),
            Some((ownership, &bytes)),
            reqwest::RequestBuilder::send,
        )
        .await
    }

    // verus-boundary 4a67920f8dbfda9fd4a440a738394e6e3936c89a8605a839c967df3e394fd589 Request the app-scoped object listing by the exact content key.
    async fn objects<F: Future<Output = reqwest::Result<reqwest::Response>>>(
        &self,
        http: &reqwest::Client,
        path: &str,
        send: &impl Fn(reqwest::RequestBuilder) -> F,
    ) -> Result<Value> {
        let reply = send(
            self.call(http, Method::GET, "objects")
                .query(&[("prefix", path)]),
        )
        .await
        .map_err(|_| UNAVAILABLE)?;
        if reply.status() != StatusCode::OK {
            return Err(UNAVAILABLE);
        }
        reply.json::<Value>().await.map_err(|_| UNAVAILABLE)
    }

    // verus-boundary 75537fbc0b583497e4007da191b775e1cfceca797c0adae49b489617bf346a5d Report ordinary uploads using the API's idempotent usage recount.
    async fn complete<F: Future<Output = reqwest::Result<reqwest::Response>>>(
        &self,
        http: &reqwest::Client,
        send: &impl Fn(reqwest::RequestBuilder) -> F,
    ) -> Result<()> {
        let reply = send(
            self.call(http, Method::POST, "uploads/complete")
                .json(&json!({})),
        )
        .await
        .map_err(|_| UNAVAILABLE)?;
        if !reply.status().is_success() {
            return Err(UNAVAILABLE);
        }
        Ok(())
    }

    // verus-boundary 0a12d15bf19e0b2a48c42942dea53863642d63191cbf6693c40ab11b3a1efd63 Execute the signed create and reconcile conflicts with the site-bound object and streamed digest before reporting usage.
    async fn transfer<F: Future<Output = reqwest::Result<reqwest::Response>>>(
        &self,
        http: &reqwest::Client,
        object: Object<'_>,
        body: Option<reqwest::Body>,
        preview: Option<(&Collection<Document>, &[u8])>,
        send: impl Fn(reqwest::RequestBuilder) -> F,
    ) -> Result<()> {
        let Object {
            path,
            size,
            checksum,
            sha,
        } = object;
        let mut created = false;
        if let Some(body) = body {
            let content_type = media_type(path)?;
            let files = json!({"files":[{
                "path":path, "content_type":content_type, "size":size,
                "md5":checksum, "cache_control":"public, max-age=60"
            }]});
            let reply = send(self.call(http, Method::POST, "uploads").json(&files))
                .await
                .map_err(|_| UNAVAILABLE)?;
            if reply.status() != StatusCode::CONFLICT {
                if !reply.status().is_success() {
                    return Err(UNAVAILABLE);
                }
                let data = reply.json::<Value>().await.map_err(|_| UNAVAILABLE)?;
                let link = &data["uploads"][0];
                let headers = &link["headers"];
                if link["path"] != path
                    || link["method"] != "PUT"
                    || headers["Content-Type"] != content_type
                    || headers["Content-MD5"] != checksum
                    || headers["Cache-Control"] != "public, max-age=60"
                    || headers["x-goog-content-length-range"] != format!("0,{size}")
                    || headers["x-goog-if-generation-match"] != "0"
                {
                    return Err(UNAVAILABLE);
                }
                let url = link["url"]
                    .as_str()
                    .and_then(|s| url::Url::parse(s).ok())
                    .filter(|url| {
                        url.scheme() == "https"
                            && url.host_str() == Some("storage.googleapis.com")
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.port().is_none()
                            && url.fragment().is_none()
                            && url
                                .path()
                                .strip_prefix('/')
                                .and_then(|p| p.split_once('/'))
                                .is_some_and(|(bucket, key)| !bucket.is_empty() && key == path)
                    })
                    .ok_or(UNAVAILABLE)?;
                let mut put = http
                    .put(url)
                    .timeout(Duration::from_secs(90))
                    .header("content-length", size);
                for (name, value) in headers.as_object().ok_or(UNAVAILABLE)? {
                    if !matches!(
                        name.as_str(),
                        "Content-Type"
                            | "Content-MD5"
                            | "Cache-Control"
                            | "x-goog-content-length-range"
                            | "x-goog-if-generation-match"
                            | "x-goog-meta-chrono-cd-grant"
                    ) {
                        return Err(UNAVAILABLE);
                    }
                    put = put.header(name, value.as_str().ok_or(UNAVAILABLE)?);
                }
                let put = send(put.body(body)).await.map_err(|_| UNAVAILABLE)?;
                if put.status() != StatusCode::PRECONDITION_FAILED {
                    if !put.status().is_success() {
                        return Err(UNAVAILABLE);
                    }
                    // Persist ownership before the object list or usage report
                    // can fail. A recovered upload can then be withdrawn.
                    if let Some((ownership, _)) = preview {
                        ownership
                            .update_one(
                                doc! {"_id":format!("{}{path}",self.base_url)},
                                doc! {"$set":{"owned":true}},
                            )
                            .await?;
                    }
                    created = true;
                }
            }
        }
        // Retrying a transfer never issues a second PUT. Only a matching
        // object can finish a previously interrupted receipt.
        let objects = self.objects(http, path, &send).await?;
        let url = confirmed_url(&objects, &self.base_url, path, size, checksum)?;
        // A catalog object belongs to its existing publisher. Check its actual
        // content before sharing it and never claim ownership after a conflict.
        if !created || preview.is_none() {
            let mut remote = send(http.get(url).timeout(Duration::from_secs(90)))
                .await
                .map_err(|_| UNAVAILABLE)?;
            let length = remote.content_length();
            if !crate::repository_policy::archive_response(
                remote.status().as_u16(),
                remote
                    .headers()
                    .contains_key(reqwest::header::CONTENT_RANGE),
                length.is_some(),
                length.unwrap_or_default(),
                size as u64,
            ) {
                return Err(CONFLICT);
            }
            let mut offset = 0;
            let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
            while let Some(chunk) = remote.chunk().await.map_err(|_| UNAVAILABLE)? {
                if !crate::repository_policy::body_fits(offset, chunk.len(), size) {
                    return Err(CONFLICT);
                }
                let end = offset + chunk.len();
                if preview.is_some_and(|(_, bytes)| bytes.get(offset..end) != Some(chunk.as_ref()))
                {
                    return Err(CONFLICT);
                }
                digest.update(&chunk);
                offset = end;
            }
            let actual: String = digest
                .finish()
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if !crate::repository_policy::asset_integrity(offset, size, actual == sha) {
                return Err(CONFLICT);
            }
        }
        self.complete(http, &send).await
    }

    // verus-boundary 34d5628290a6a3da2b663fd6366e3ae8af0e436b355d1bd7b0b1dcc64aadf6bf Calls the object deletion API and maps its HTTP status to a retryable result.
    pub(super) async fn delete(&self, http: &reqwest::Client, sha: &str) -> Result<()> {
        let path = format!("papers/{sha}.pdf");
        let reply = self
            .call(http, Method::DELETE, "objects")
            .query(&[("path", path)])
            .send()
            .await
            .map_err(|_| UNAVAILABLE)?;
        match reply.status() {
            StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => Ok(()),
            _ => Err(UNAVAILABLE),
        }
    }
}

// verus-boundary 5897a950183fed38257a2e7eb37b9d3761976efd6b45a23482d3889d09d04f35 Distinguish a well-formed empty list from a missing or malformed upstream response.
fn listed<'a>(data: &'a Value, path: &str) -> Result<Option<&'a Value>> {
    let items = data["objects"].as_array().ok_or(UNAVAILABLE)?;
    if items.iter().any(|item| !item["path"].is_string()) {
        return Err(UNAVAILABLE);
    }
    let mut matched = items.iter().filter(|v| v["path"] == path);
    let item = matched.next();
    if matched.next().is_some() || item.is_some_and(|s| s["unchecked"] == true) {
        return Err(CONFLICT);
    }
    if item.is_none()
        && data["next_page_token"]
            .as_str()
            .is_some_and(|p| !p.is_empty())
    {
        return Err(UNAVAILABLE);
    }
    Ok(item)
}

// verus-boundary 6c73b9e670f049a952fb256ad990eacbdb588bda595f3f2b67a8dcc005eeb7ad Decodes the exact bound URL and checks remote metadata with pdf_object.
fn confirmed_url(data: &Value, base: &str, path: &str, size: usize, md5: &str) -> Result<String> {
    let item = listed(data, path)?.ok_or(UNAVAILABLE)?;
    if !policy::pdf_object(
        size as u64,
        item["size"].as_u64().ok_or(CONFLICT)?,
        item["content_type"] == media_type(path)?,
        item["md5"] == md5,
    ) {
        return Err(CONFLICT);
    }
    item["url"]
        .as_str()
        .filter(|url| *url == format!("{base}{path}"))
        .map(String::from)
        .ok_or(UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SITE: &str = "11111111-1111-4111-8111-111111111111";
    const FILES: &str = "22222222-2222-4222-8222-222222222222";
    const SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const CHECKSUM: &str = "kAFQmDzST7DWlj99KOF/cg==";

    fn settings(site: &str, files: &str) -> Settings {
        Settings::from([
            ("NYXID_ORG_ID".into(), SITE.into()),
            ("PAPER_PDF_STORAGE".into(), "chrono-cd".into()),
            (
                "PAPER_PDF_CDN_BINDING".into(),
                json!({
                    "siteOrgId":site,"orgId":files,"label":"paper-stage","key":"fixture"
                })
                .to_string(),
            ),
        ])
    }

    #[test]
    fn file_requests_use_only_the_bound_storage_organization() {
        let mut env = settings(SITE, FILES);
        let http = reqwest::Client::new();
        for name in ["NYXID_ORG_ID", "L4H_PUBLISHER_ORG_ID"] {
            env.remove("NYXID_ORG_ID");
            env.insert(name.into(), SITE.into());
            let storage = Storage::new(&env).unwrap();
            for (method, path) in [
                (Method::GET, "objects"),
                (Method::POST, "uploads"),
                (Method::POST, "uploads/complete"),
                (Method::DELETE, "objects"),
            ] {
                let req = storage.call(&http, method.clone(), path).build().unwrap();
                assert_eq!(req.method(), method);
                assert_eq!(
                    req.url().as_str(),
                    format!(
                        "https://api.nyxid.ai/api/v1/proxy/s/chrono-cd/api/v1/projects/apps/apps/lean4human/addons/object_storage/{path}?org_id={FILES}"
                    )
                );
                assert!(req.headers().contains_key("X-API-Key"));
            }
        }
    }

    #[test]
    fn mismatched_sites_and_malformed_bindings_cannot_start_uploads() {
        for (site, files) in [
            (FILES, SITE),
            (SITE, SITE),
            (SITE, "invalid"),
            (SITE, ""),
            (SITE, "00000000-0000-0000-0000-000000000000"),
        ] {
            assert!(super::super::Storage::new(&settings(site, files)).is_err());
        }
        for (field, bad) in [("label", "../other"), ("key", ""), ("key", "bad\nheader")] {
            let mut env = settings(SITE, FILES);
            let key = "PAPER_PDF_CDN_BINDING";
            let mut data: Value = serde_json::from_str(&env[key]).unwrap();
            data[field] = json!(bad);
            env.insert(key.into(), data.to_string());
            assert!(Storage::new(&env).is_err());
        }
        let mut env = settings(SITE, FILES);
        env.remove("NYXID_ORG_ID");
        assert!(Storage::new(&env).is_err());
        env.remove("PAPER_PDF_CDN_BINDING");
        assert!(Storage::new(&env).is_err());
        env.remove("PAPER_PDF_STORAGE");
        assert!(!super::super::Storage::new(&env).unwrap().enabled);
    }

    #[test]
    fn request_construction_latency() {
        let storage = Storage::new(&settings(SITE, FILES)).unwrap();
        let http = reqwest::Client::new();
        let mut times = Vec::with_capacity(1000);
        for _ in 0..1000 {
            let start = std::time::Instant::now();
            let req = storage.call(&http, Method::GET, "objects").build().unwrap();
            times.push(start.elapsed());
            assert_eq!(
                req.url().query(),
                Some("org_id=22222222-2222-4222-8222-222222222222")
            );
        }
        times.sort_unstable();
        println!("1000 file requests built, p95 {:?}", times[949]);
        assert!(times[949] < Duration::from_millis(1));
    }
    #[test]
    fn solution_objects_require_the_bound_site_and_a_canonical_digest() {
        let files = super::super::Storage::new(&settings(SITE, FILES)).unwrap();
        for (pdf, ext) in [(true, "pdf"), (false, "zip")] {
            assert_eq!(
                files.solution_url(SHA, pdf).unwrap(),
                format!(
                    "https://cdn.unidrop.io/paper-stage/lean4human/solution-papers/{SHA}.{ext}"
                )
            );
        }
        for sha in [
            format!("../{SHA}"),
            SHA.to_uppercase(),
            SHA[..63].to_owned(),
        ] {
            assert!(files.solution_url(&sha, true).is_err());
        }
        let mut local = settings(SITE, FILES);
        local.insert("PAPER_PDF_STORAGE".into(), "local".into());
        assert!(super::super::Storage::new(&local)
            .unwrap()
            .solution_url(SHA, false)
            .is_err());
    }

    #[tokio::test]
    async fn verified_file_is_rewound_and_read_in_bounded_chunks() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        let block = [7u8; 8192];
        for _ in 0..129 {
            file.write_all(&block).unwrap();
        }
        let size = 129 * block.len();
        assert!(solution_body(file.try_clone().unwrap(), size + 1)
            .await
            .is_err());
        let body = solution_body(file, size).await.unwrap();
        assert!(body.as_bytes().is_none());
        let response: reqwest::Response = axum::http::Response::new(body).into();
        let mut chunks = response.bytes_stream();
        let mut count = 0;
        let mut largest = 0;
        while let Some(chunk) = chunks.try_next().await.unwrap() {
            largest = largest.max(chunk.len());
            count += chunk.len();
            assert!(chunk.iter().all(|&b| b == 7));
        }
        assert_eq!(count, size);
        assert!(largest <= 64 * 1024);
        println!("CDN solution upload bytes={count} largest_chunk={largest}");
    }

    #[tokio::test]
    async fn lost_receipt_only_recounts_current_matching_objects() {
        let storage = Storage::new(&settings(SITE, FILES)).unwrap();
        let http = reqwest::Client::new();
        let path = format!("solution-papers/{SHA}.pdf");
        let object = json!({"path":path,"content_type":"application/pdf","size":3,
            "md5":CHECKSUM,"url":format!("https://cdn.unidrop.io/paper-stage/lean4human/{path}")});
        for (listing, completion, expected) in [
            (json!({"objects":[]}), 0, Some(false)),
            (json!({"objects":[object]}), 202, Some(true)),
            (json!({"objects":[object]}), 504, None),
            (json!({"objects":[object,object]}), 0, None),
            (json!({"objects":[{"path":path,"unchecked":true}]}), 0, None),
            (json!({"objects":[],"next_page_token":"more"}), 0, None),
            (json!({}), 0, None),
        ] {
            let completed = std::cell::Cell::new(false);
            let result = storage
                .reconcile(&http, &path, 3, |builder| {
                    let r = builder.build().unwrap();
                    let (status, body) = if r.url().path().ends_with("/objects") {
                        assert_eq!(r.method(), Method::GET);
                        (200, listing.to_string())
                    } else {
                        assert!(r.url().path().ends_with("/uploads/complete"));
                        assert_eq!(r.method(), Method::POST);
                        assert!(!completed.replace(true));
                        (completion, "{}".to_owned())
                    };
                    std::future::ready(Ok(axum::http::Response::builder()
                        .status(status)
                        .body(body)
                        .unwrap()
                        .into()))
                })
                .await;
            assert_eq!(result.ok(), expected);
            assert_eq!(completed.get(), completion != 0);
        }
    }

    #[tokio::test]
    async fn create_only_upload_recovers_conflicts_and_rejects_damaged_objects() {
        use std::cell::RefCell;
        for (sign, put, remote, ok) in [
            (200, 200, "abc", true),
            (409, 0, "abc", true),
            (200, 412, "abc", true),
            (200, 412, "abd", false),
            (200, 200, "ab", false),
            (409, 0, "abcd", false),
            (200, 504, "", false),
        ] {
            let storage = Storage::new(&settings(SITE, FILES)).unwrap();
            let http = reqwest::Client::new();
            let path = format!("solution-papers/{SHA}.zip");
            let url = format!("https://cdn.unidrop.io/paper-stage/lean4human/{path}");
            let calls = RefCell::new(Vec::new());
            let send = |builder: reqwest::RequestBuilder| {
                let request = builder.build().unwrap();
                let location = request.url();
                let (status, body) = if location.path().ends_with("/uploads") {
                    assert!(request.headers().contains_key("x-api-key"));
                    let input: Value =
                        serde_json::from_slice(request.body().unwrap().as_bytes().unwrap())
                            .unwrap();
                    let f = &input["files"][0];
                    assert_eq!(f["path"], path);
                    assert_eq!(f["content_type"], "application/zip");
                    assert_eq!(f["size"], 3);
                    assert_eq!(f["md5"], CHECKSUM);
                    assert!(f.get("replace").is_none());
                    calls.borrow_mut().push("sign");
                    (sign, json!({"uploads":[{"path":path,"method":"PUT","url":format!("https://storage.googleapis.com/bucket/{path}"),
                        "headers":{"Content-Type":"application/zip","Content-MD5":CHECKSUM,"x-goog-if-generation-match":"0",
                        "Cache-Control":"public, max-age=60","x-goog-content-length-range":"0,3"}}]}).to_string())
                } else if location.host_str() == Some("storage.googleapis.com") {
                    assert_eq!(request.method(), Method::PUT);
                    assert!(!request.headers().contains_key("x-api-key"));
                    assert_eq!(request.headers()["content-length"], "3");
                    assert_eq!(request.headers()["x-goog-if-generation-match"], "0");
                    calls.borrow_mut().push("put");
                    (put, String::new())
                } else if location.path().ends_with("/objects") {
                    assert!(location
                        .query_pairs()
                        .any(|(k, v)| k == "prefix" && v == path));
                    calls.borrow_mut().push("list");
                    (200, json!({"objects":[{"path":path,"size":3,"md5":CHECKSUM,"content_type":"application/zip","url":url}]}).to_string())
                } else if location.as_str() == url {
                    assert!(!request.headers().contains_key("x-api-key"));
                    assert_eq!(request.method(), Method::GET);
                    calls.borrow_mut().push("verify");
                    (200, remote.to_owned())
                } else {
                    assert!(location.path().ends_with("/uploads/complete"));
                    calls.borrow_mut().push("complete");
                    (202, "{}".to_owned())
                };
                std::future::ready(Ok(axum::http::Response::builder()
                    .status(status)
                    .body(body)
                    .unwrap()
                    .into()))
            };
            let result = storage
                .transfer(
                    &http,
                    Object {
                        path: &path,
                        size: 3,
                        checksum: CHECKSUM,
                        sha: SHA,
                    },
                    Some("abc".into()),
                    None,
                    send,
                )
                .await;
            assert_eq!(result.is_ok(), ok);
            let mut expected = vec!["sign"];
            if sign == 200 {
                expected.push("put");
            }
            if put != 504 {
                expected.extend(["list", "verify"]);
            }
            if ok {
                expected.push("complete");
            }
            assert_eq!(calls.into_inner(), expected);
        }
    }

    #[test]
    fn solution_source_zip_requires_matching_object_and_site() {
        let base = "https://cdn.unidrop.io/paper-stage/lean4human/";
        let path =
            "solution-papers/ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.zip";
        let url = format!("{base}{path}");
        let mut data = json!({"objects":[{"path":path,"size":3,"md5":"kAFQmDzST7DWlj99KOF/cg==","content_type":"application/zip","url":url}]});
        let check = |v: &Value| confirmed_url(v, base, path, 3, "kAFQmDzST7DWlj99KOF/cg==");
        assert_eq!(check(&data).unwrap(), url);
        data["objects"][0]["url"] =
            json!(format!("https://cdn.unidrop.io/other/lean4human/{path}"));
        assert!(check(&data).is_err());
        data["objects"][0]["url"] = json!(url);
        data["objects"][0]["content_type"] = json!("application/pdf");
        assert!(check(&data).is_err());
    }
    #[test]
    fn incomplete_or_different_objects_do_not_finish_a_transfer() {
        let path = "papers/test.pdf";
        let base = "https://cdn.unidrop.io/owner/lean4human/";
        let url = format!("{base}{path}");
        let mut data = json!({"objects":[{"path":path,"size":42,"md5":"digest","content_type":"application/pdf","url":url}]});
        assert_eq!(confirmed_url(&data, base, path, 42, "digest").unwrap(), url);
        assert!(confirmed_url(&data, base, path, 42, "other").is_err());
        assert!(confirmed_url(&data, base, path, 41, "digest").is_err());
        assert!(confirmed_url(&data, base, "papers/test", 42, "digest").is_err());
        assert!(confirmed_url(&json!({"objects":[]}), base, path, 42, "digest").is_err());
        data["objects"][0]["url"] =
            json!("https://cdn.unidrop.io/other/lean4human/papers/test.pdf");
        assert!(confirmed_url(&data, base, path, 42, "digest").is_err());
        data["objects"][0]["url"] = json!("https://cdn.unidrop.io.evil.test/papers/test.pdf");
        assert!(confirmed_url(&data, base, path, 42, "digest").is_err());
    }
}
