use super::*;
use reqwest::{blocking, header, redirect::Policy, Method};
#[cfg(not(test))]
use std::io::Read;
use std::time::Duration;

pub(super) const RDM: &str = "application/vnd.inveniordm.v1+json";
// verus-boundary 10508da831c4259d6fdace40fe1f52acc71a82732bd737a9dc1cc72663c36953 Accept only a single Zenodo file offload to an HTTPS CERN download gateway.
pub(in crate::zenodo) fn download(headers: &header::HeaderMap) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(headers.get(header::LOCATION)?.to_str().ok()?).ok()?;
    (url.scheme() == "https"
        && matches!(
            url.host_str()?,
            "zenodo-download.cern.ch" | "zenodo-download-test.cern.ch"
        )
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

// verus-boundary 66290123f42eb305d0e4bdf831b95f0ff31d7399f56f85fbdb971741a861b974 Build a fresh anonymous request only for a redirected file GET, without inheriting headers or the Zenodo bearer.
pub(super) fn offload(
    method: &str,
    path: &str,
    headers: &header::HeaderMap,
) -> Option<blocking::Request> {
    if method != "GET" || !path.ends_with("/content") {
        return None;
    }
    Some(blocking::Request::new(Method::GET, download(headers)?))
}
pub(super) struct Client {
    http: blocking::Client,
    base: String,
    bearer: header::HeaderValue,
}
impl Client {
    // verus-boundary 28d71c0ab8e48f97a4ab5d887bb0ab4bbc852f2bc8486faf0dbe1f57780a76e0 Construct a sensitive bearer header and blocking HTTPS-only client without proxies, redirects or automatic retries.
    pub(super) fn new(token: &str, origin: &str) -> Result<Self> {
        ensure(
            !token.is_empty()
                && token.len() <= 4096
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b)),
            "invalid OAuth access token",
        )?;
        let mut bearer = header::HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| Error::Invalid("invalid bearer"))?;
        bearer.set_sensitive(true);
        let http = blocking::Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(120))
            .user_agent("Lean4Human-Zenodo/1.0")
            .build()
            .map_err(|_| Error::Dependency("HTTP setup"))?;
        Ok(Self {
            http,
            bearer,
            base: format!("{origin}/api/records"),
        })
    }
    // verus-boundary 59d7a6c556a1088dc1588ce6ed7976ccc03f7d9b2e01fbd0ab2abf67207d1494 Build a fixed-origin RDM request with content-specific media types and no token in the URL.
    pub(super) fn build(&self, method: &str, path: &str, body: &[u8]) -> Result<blocking::Request> {
        // The private caller constructs paths from numeric IDs and fixed file names only.
        ensure(
            path.is_empty()
                || (path.starts_with('/')
                    && !path.contains("..")
                    && path
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/.-".contains(&b))),
            "invalid RDM path",
        )?;
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|_| Error::Invalid("invalid RDM method"))?;
        let accept = if path.ends_with("/content") && method == Method::GET {
            "*/*"
        } else if path.contains("/files") {
            "application/json"
        } else {
            RDM
        };
        let mut req = self
            .http
            .request(method.clone(), format!("{}{path}", self.base))
            .header(header::AUTHORIZATION, self.bearer.clone())
            .header(header::ACCEPT, accept);
        if !body.is_empty() {
            req = req
                .header(
                    header::CONTENT_TYPE,
                    if method == Method::PUT && path.ends_with("/content") {
                        "application/octet-stream"
                    } else {
                        "application/json"
                    },
                )
                .body(body.to_vec());
        }
        req.build()
            .map_err(|_| Error::Invalid("invalid RDM request"))
    }
}
impl Transport for Client {
    #[cfg(test)]
    fn request(&mut self, method: &str, path: &str, body: &[u8], limit: usize) -> Result<Vec<u8>> {
        tests::intercept(self.build(method, path, body)?, limit)
    }
    #[cfg(not(test))]
    // verus-boundary a529a94e54304eb02d6784a3a7c318eeca428bda5ff46d87128a5ae956bf96f6 Execute one blocking RDM request, classify explicit write rejections with rejected and limit response bytes.
    fn request(&mut self, method: &str, path: &str, body: &[u8], limit: usize) -> Result<Vec<u8>> {
        let request = self.build(method, path, body)?;
        let stage = match method {
            "GET" => "archive_read",
            "PUT" if path.ends_with("/content") => "archive_upload",
            "POST" if path.ends_with("/actions/publish") => "archive_publish",
            _ => "archive_write",
        };
        let now = std::time::Instant::now();
        let result = self.http.execute(request);
        super::super::observe_http(stage, now, result.as_ref().map(blocking::Response::status));
        let mut response = result.map_err(|_| Error::Retryable("RDM transport failed"))?;
        if response.status() == reqwest::StatusCode::FOUND && method == "GET" {
            let get = offload(method, path, response.headers())
                .ok_or(Error::Read("unexpected redirect", 302))?;
            let now = std::time::Instant::now();
            let result = self.http.execute(get);
            super::super::observe_http(
                "archive_gateway",
                now,
                result.as_ref().map(blocking::Response::status),
            );
            response = result.map_err(|_| Error::Retryable("file gateway unavailable"))?;
            if response.status() != reqwest::StatusCode::OK {
                return Err(Error::Read("file gateway", response.status().as_u16()));
            }
        }
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(if matches!(status, 401 | 403) {
                Error::Rejected(status)
            } else if method == "GET" {
                Error::Read(
                    if path.ends_with("/content") {
                        "file content"
                    } else {
                        "RDM metadata"
                    },
                    status,
                )
            } else if policy::zenodo_rejected(status) {
                Error::Rejected(status)
            } else {
                Error::Uncertain("RDM write not confirmed")
            });
        }
        let mut out = vec![];
        response
            .take(limit as u64 + 1)
            .read_to_end(&mut out)
            .map_err(|_| Error::Retryable("interrupted RDM response"))?;
        ensure(out.len() <= limit, "oversized RDM response")?;
        Ok(out)
    }
}
