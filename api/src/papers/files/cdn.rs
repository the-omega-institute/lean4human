//! chrono-cd's public object storage. Signed URLs and the proxy key never
//! leave this transport or appear in a database record.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use md5::{Digest, Md5};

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

impl Storage {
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

    // verus-boundary 51621e2b540cd22488c57d346b30eeacbdc19b8d411ff6c0254873d7c3776878 Reads one scoped listing for upload limits using the existing object read permission.
    pub(super) async fn file_limit(&self, http: &reqwest::Client) -> Result<u64> {
        let reply = self
            .call(http, Method::GET, "objects")
            .query(&[("limit", "1"), ("prefix", "papers/")])
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|_| UNAVAILABLE)?;
        listing_limit(reply).await
    }

    // verus-boundary f6fe4c29bfca1e987425fbd8997f7854e58b5471e4d2e3a81d2f8c977d286fbc Reconciles the signed upload with the bound storage URL and reports usage.
    pub(super) async fn write(
        &self,
        http: &reqwest::Client,
        sha: &str,
        bytes: Bytes,
        pending: Option<(&Collection<Document>, Document)>,
        ownership: &Collection<Document>,
    ) -> Result<()> {
        let path = format!("papers/{sha}.pdf");
        let size = bytes.len();
        let checksum = STANDARD.encode(Md5::digest(&bytes));
        let mut created = false;
        if let Some((receipts, mut filter)) = pending {
            let reply=self.call(http,Method::POST,"uploads").json(&json!({"files":[{
                "path":path,"content_type":"application/pdf","size":size,"md5":checksum,"cache_control":"public, max-age=60"
            }]})).send().await.map_err(|_|UNAVAILABLE)?;
            if reply.status() != StatusCode::CONFLICT {
                if reply.status() != StatusCode::OK {
                    return Err(UNAVAILABLE);
                }
                let data = reply.json::<Value>().await.map_err(|_| UNAVAILABLE)?;
                let link = &data["uploads"][0];
                if link["path"] != path || link["method"] != "PUT" {
                    return Err(UNAVAILABLE);
                }
                let url = link["url"]
                    .as_str()
                    .filter(|s| s.starts_with("https://"))
                    .ok_or(UNAVAILABLE)?;
                let mut put = http.put(url).timeout(Duration::from_secs(90));
                for (name, value) in link["headers"].as_object().ok_or(UNAVAILABLE)? {
                    put = put.header(name, value.as_str().ok_or(UNAVAILABLE)?);
                }
                // Keep the receipt pending until a complete request exists. A
                // retry after this compare-and-set can only verify stored bytes.
                let request = put.body(bytes.clone()).build().map_err(|_| UNAVAILABLE)?;
                filter.insert("status", "pending");
                // Record the attempt on the receipt before dispatch. Withdrawal
                // can deactivate this row but must retain the attempt.
                let receipt = filter.get_object_id("_id").map_err(|_| DATA)?;
                let attempt = ObjectId::new();
                let claimed = receipts
                    .update_one(
                        filter,
                        doc! {"$set":{"status":"transferring","createAttempt":attempt}},
                    )
                    .await?;
                if claimed.matched_count != 1 {
                    return Err(MISSING);
                }
                let put = http.execute(request).await.map_err(|_| UNAVAILABLE)?;
                if created_by_put(put.status())? {
                    // Persist ownership before the object list or usage report
                    // can fail. A recovered upload can then be withdrawn.
                    let recorded = ownership
                        .update_one(
                            doc! {"_id":format!("{}{path}",self.base_url)},
                            doc! {"$set":{"owned":true}},
                        )
                        .await?;
                    if recorded.matched_count != 1 {
                        return Err(UNAVAILABLE);
                    }
                    created = true;
                }
                // Only a confirmed create with durable ownership, or a 412
                // proving no creation, can retire this specific attempt.
                let resolved = receipts
                    .update_one(
                        doc! {"_id":receipt,"createAttempt":attempt},
                        doc! {"$unset":{"createAttempt":""}},
                    )
                    .await?;
                if resolved.matched_count != 1 {
                    return Err(UNAVAILABLE);
                }
            }
        }
        // Retrying a transfer never issues a second PUT. Only a matching
        // object can finish a previously interrupted receipt.
        let listing = self
            .call(http, Method::GET, "objects")
            .query(&[("prefix", &path)])
            .send()
            .await
            .map_err(|_| UNAVAILABLE)?;
        if listing.status() != StatusCode::OK {
            return Err(UNAVAILABLE);
        }
        let objects = listing.json::<Value>().await.map_err(|_| UNAVAILABLE)?;
        let url = confirmed_url(&objects, &self.base_url, &path, size, &checksum)?;
        // A catalog object belongs to its existing publisher. Check its actual
        // content before sharing it and never claim ownership after a conflict.
        if !created {
            let mut remote = http
                .get(url)
                .timeout(Duration::from_secs(90))
                .send()
                .await
                .map_err(|_| UNAVAILABLE)?;
            if remote.status() != StatusCode::OK {
                return Err(UNAVAILABLE);
            }
            let mut offset = 0;
            while let Some(chunk) = remote.chunk().await.map_err(|_| UNAVAILABLE)? {
                let end = offset + chunk.len();
                if bytes.get(offset..end) != Some(chunk.as_ref()) {
                    return Err(CONFLICT);
                }
                offset = end;
            }
            if offset != size {
                return Err(CONFLICT);
            }
        }
        let completion = self
            .call(http, Method::POST, "uploads/complete")
            .json(&json!({}))
            .send()
            .await
            .map_err(|_| UNAVAILABLE)?;
        confirm_completion(completion.status())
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

// verus-boundary cb5ea3574fb13a730f3c3c2946796321ef38167900b6b888cd84b96a2c96073b Decodes the effective limit from the scoped listing and rejects disabled storage or a missing field.
async fn listing_limit(mut reply: reqwest::Response) -> Result<u64> {
    #[derive(serde::Deserialize)]
    struct ListedObject {
        path: String,
        #[serde(rename = "size")]
        _size: u64,
        #[serde(rename = "md5")]
        _md5: String,
        #[serde(rename = "content_type")]
        _content_type: String,
        #[serde(rename = "cache_control")]
        _cache_control: String,
        #[serde(rename = "updated_at")]
        _updated_at: String,
        #[serde(rename = "url")]
        _url: String,
        // Require a named object while allowing future listing fields.
        #[serde(flatten)]
        _extra: std::collections::BTreeMap<String, serde::de::IgnoredAny>,
    }
    #[derive(serde::Deserialize)]
    struct Listing {
        max_object_bytes: std::num::NonZeroU64,
        objects: Vec<ListedObject>,
    }
    if reply.status() != StatusCode::OK {
        return Err(UNAVAILABLE);
    }
    // Only a single listing entry was requested. Bound the response before decoding it.
    let mut bytes = Vec::new();
    while let Some(chunk) = reply.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len() + chunk.len() > 64 * 1024 {
            return Err(UNAVAILABLE);
        }
        bytes.extend_from_slice(&chunk);
    }
    // Serde also accepts positional arrays for structs. Only accept named fields.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(UNAVAILABLE);
    }
    let listing: Listing = serde_json::from_slice(&bytes).map_err(|_| UNAVAILABLE)?;
    // Match the transport contract, independently of the smaller local parser bound.
    if listing.objects.len() > 1
        || listing.max_object_bytes.get() > (5_u64 << 30)
        || listing.objects.iter().any(|entry| {
            !entry.path.starts_with("papers/")
                || entry
                    .path
                    .split('/')
                    .any(|part| matches!(part, "" | "." | ".."))
        })
    {
        return Err(UNAVAILABLE);
    }
    Ok(listing.max_object_bytes.get())
}

// verus-boundary ed330213c729c79a7e96e855ab1890db66a4ccd827dfc0965981fd90856e82d3 Decodes the exact bound URL and checks remote metadata with pdf_object.
fn confirmed_url(data: &Value, base: &str, path: &str, size: usize, md5: &str) -> Result<String> {
    let item = data["objects"]
        .as_array()
        .and_then(|items| items.iter().find(|v| v["path"] == path))
        .ok_or(UNAVAILABLE)?;
    if !policy::pdf_object(
        size as u64,
        item["size"].as_u64().ok_or(CONFLICT)?,
        item["content_type"] == "application/pdf",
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

// verus-boundary d6692c49f68b1dd27f4ffa937d572643ad1544393156d6759da5451ae9c1e7df Classifies the HTTP response before recording storage ownership.
fn created_by_put(status: StatusCode) -> Result<bool> {
    match status {
        StatusCode::PRECONDITION_FAILED => Ok(false),
        StatusCode::OK | StatusCode::CREATED | StatusCode::NO_CONTENT => Ok(true),
        _ => Err(UNAVAILABLE),
    }
}

// verus-boundary 84980382d56a4d6970a51ad29edd8c9dfc6ba402de90dfbd77dab991e2db4720 Checks the completion endpoint's acknowledgement before publishing a receipt.
fn confirm_completion(status: StatusCode) -> Result<()> {
    if status != StatusCode::ACCEPTED {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const SITE: &str = "11111111-1111-4111-8111-111111111111";
    const FILES: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn redirects_cannot_claim_an_object_or_confirm_a_transfer() {
        for status in [301, 302, 303, 307, 308, 401, 500] {
            let code = StatusCode::from_u16(status).unwrap();
            assert!(created_by_put(code).is_err());
            assert!(confirm_completion(code).is_err());
        }
        assert!(!created_by_put(StatusCode::PRECONDITION_FAILED).unwrap());
        assert!(created_by_put(StatusCode::OK).unwrap());
        assert!(created_by_put(StatusCode::ACCEPTED).is_err());
        assert!(confirm_completion(StatusCode::OK).is_err());
        assert!(confirm_completion(StatusCode::ACCEPTED).is_ok());
    }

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

    #[tokio::test]
    async fn upload_limit_tracks_the_effective_grant_and_fails_closed() {
        let reply = |code: u16, raw: String| -> reqwest::Response {
            axum::http::Response::builder()
                .status(code)
                .body(raw)
                .unwrap()
                .into()
        };
        for n in [1_u64, 100_000_000, 217_000_000, 1 << 30, 5 << 30] {
            let data = json!({"objects":[],"max_object_bytes":n}).to_string();
            assert_eq!(listing_limit(reply(200, data)).await.unwrap(), n);
        }
        let entry = json!({"path":"papers/sample.pdf","size":42,"md5":"digest",
            "content_type":"application/pdf","cache_control":"public","updated_at":"2026-01-01T00:00:00Z",
            "url":"https://example.invalid/papers/sample.pdf","extra":true});
        let page = |item: Value| json!({"objects":[item],"max_object_bytes":42}).to_string();
        assert_eq!(
            listing_limit(reply(200, page(entry.clone())))
                .await
                .unwrap(),
            42
        );
        for (key, bad) in [
            ("path", json!("other/sample.pdf")),
            ("path", json!("papers/../other.pdf")),
            ("size", json!("42")),
            ("size", json!(-1)),
            ("url", json!(false)),
            ("md5", json!(null)),
        ] {
            let mut invalid = entry.clone();
            invalid[key] = bad;
            assert!(listing_limit(reply(200, page(invalid))).await.is_err());
        }
        for code in [201, 204, 206, 302, 403, 429, 503] {
            let data = json!({"objects":[],"max_object_bytes":217_000_000}).to_string();
            assert_eq!(
                listing_limit(reply(code, data)).await.unwrap_err().0,
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
        for raw in [
            r#"{"objects":[],"max_object_bytes":0,"max_object_bytes":217000000}"#,
            r#"{"objects":[],"max_object_bytes":217000000,"max_object_bytes":0}"#,
            r#"{"objects":[]}"#,
            r#"{"max_object_bytes":1}"#,
            r#"{"objects":[{},{}],"max_object_bytes":1}"#,
            r#"{"objects":[{}],"max_object_bytes":217000000}"#,
            r#"{"objects":[{"path":"papers/test.pdf"}],"max_object_bytes":217000000}"#,
            r#"{"objects":[false],"max_object_bytes":217000000}"#,
            r#"{"objects":[["papers/test.pdf",1,"","","","",""]],"max_object_bytes":217000000}"#,
            r#"[217000000,[]]"#,
            r#"{"max_object_bytes":217000000,"objects":[null]}"#,
            r#"{"max_object_bytes":217000000,"objects":[[]]}"#,
        ] {
            assert_eq!(
                listing_limit(reply(200, raw.into())).await.unwrap_err().0,
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
        for bad in [
            json!(null),
            json!(0),
            json!(-1),
            json!("1073741824"),
            json!(1.5),
            json!((5_u64 << 30) + 1),
        ] {
            let data = json!({"objects":[],"max_object_bytes":bad}).to_string();
            assert_eq!(
                listing_limit(reply(200, data)).await.unwrap_err().0,
                StatusCode::SERVICE_UNAVAILABLE
            );
        }
        let large =
            json!({"objects":[],"max_object_bytes":42,"data":"x".repeat(65536)}).to_string();
        assert!(listing_limit(reply(200, large)).await.is_err());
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
                assert_eq!(req.url().as_str(), format!("https://api.nyxid.ai/api/v1/proxy/s/chrono-cd/api/v1/projects/apps/apps/lean4human/addons/object_storage/{path}?org_id={FILES}"));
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
